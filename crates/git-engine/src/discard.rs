use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, Permissions};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{
    ErrorCode, FileMode, Index, IndexEntry, IndexTime, ObjectType, Oid, Reference, Repository,
    Signature,
};
use shared_errors::{DiscardRejection, Error};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardNotSavedReason, DiscardOperation,
    DiscardRestoreOutcome, DiscardRestoreStatus, DiscardSummary,
};

use crate::atomic_write::{publish, publish_if_matches};
use crate::checkout_filters::{command, recovery_path};
use crate::commit::is_intent_to_add;
use crate::git_environment::{GitEnvironmentPolicy, capture_capped_output};
use crate::path_identity::encode;
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::validation::{is_absent, is_canonical_oid_hex};

pub const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";
pub const DISCARD_MAX_REPO_BYTES: u64 = 500 * 1024 * 1024;
pub const DISCARD_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
pub const DISCARD_MAX_PATHS: usize = 5_000;
const DISCARD_RETENTION_DAYS: u32 = 14;
const DISCARD_RETENTION_SECONDS: i64 = DISCARD_RETENTION_DAYS as i64 * 24 * 60 * 60;
const DISCARD_MESSAGE_VERSION: u32 = 1;

const OPERATION: &str = "discard";
const SIGNATURE_NAME: &str = "gitvane";
const SIGNATURE_EMAIL: &str = "gitvane@localhost";

const TREES: [&str; 4] = ["before", "after", "index-before", "index-after"];
const UNMERGED_STAGES: [i32; 3] = [1, 2, 3];
const LINK_MODE: u32 = 0o120_000;
const FILE_MODE: u32 = 0o100_644;
const EXECUTABLE_MODE: u32 = 0o100_755;
const GITLINK_MODE: u32 = 0o160_000;
const EXECUTE_BITS: u32 = 0o111;
const OWNER_EXECUTE_BIT: u32 = 0o100;
const READ_BITS: u32 = 0o444;
const MAIN_WORKTREE: &str = "main";
const GIT_DIRECTORY_NAME: &str = ".git";
const HASH_OUTPUT_BYTES: usize = 4096;

const NO_WORKDIR: &str = "repository has no working directory";
const MALFORMED_METADATA: &str = "discard entry metadata could not be parsed";
const MISSING_TREES: &str = "discard entry is missing one of its trees";

const SAVE_TOO_MANY_PATHS: &str = "too many paths change at once";
const SAVE_TOO_LARGE: &str = "the changed files are too large together";
const FILE_TOO_LARGE: &str = "the file is too large";
const SPECIAL_FILE: &str = "it is neither a file nor a symlink";
const SUBMODULE: &str = "it is a submodule or a nested repository";

type Entry = (Oid, u32);
pub(crate) type Files = BTreeMap<Vec<u8>, Entry>;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiscardMessage {
    version: u32,
    operation: DiscardOperation,
    created_at: i64,
    worktree: String,
    #[serde(default)]
    unsaved_paths: Vec<String>,
}

fn git_error(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn io_error(path: &Path, error: io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: error.to_string() }
}

fn unsavable(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn rejected(reason: DiscardRejection) -> Error {
    Error::Discard { reason }
}

fn corrupt(id: &str, detail: &str) -> Error {
    rejected(DiscardRejection::CorruptEntry { id: id.to_owned(), detail: detail.to_owned() })
}

fn corrupt_git(id: &str, error: git2::Error) -> Error {
    corrupt(id, error.message())
}

fn unix_now() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

fn worktree_identity(repo: &Repository) -> String {
    match repo.path().file_name().filter(|_| repo.is_worktree()) {
        Some(name) => format!("worktrees/{}", encode(name.as_bytes())),
        None => MAIN_WORKTREE.to_owned(),
    }
}

fn discard_ref_name(id: &str) -> String {
    format!("{DISCARD_REF_PREFIX}{id}")
}

fn index_entry(path: Vec<u8>, id: Oid, mode: u32) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path,
    }
}

fn blob_size(repo: &Repository, oid: Oid) -> Result<u64, Error> {
    let (size, _) = repo.odb().and_then(|odb| odb.read_header(oid)).map_err(git_error)?;
    Ok(size as u64)
}

fn workdir(repo: &Repository) -> Result<&Path, Error> {
    repo.workdir().ok_or_else(|| unsavable(NO_WORKDIR))
}

fn occupant(root: &Path, relative: &Path) -> Result<Option<(PathBuf, Metadata)>, Error> {
    let mut found = None;
    let mut current = PathBuf::new();
    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(root.join(&current)) {
            Ok(metadata) if metadata.is_dir() => found = Some((current.clone(), metadata)),
            Ok(metadata) => return Ok(Some((current, metadata))),
            Err(error) if is_absent(&error) => return Ok(None),
            Err(error) => return Err(io_error(&current, error)),
        }
    }
    Ok(found)
}

fn holds_repository(directory: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(directory.join(GIT_DIRECTORY_NAME)) {
        Ok(_) => Ok(true),
        Err(error) if is_absent(&error) => Ok(false),
        Err(error) => Err(io_error(directory, error)),
    }
}

pub(crate) fn standing(repo: &Repository, path: &[u8]) -> Result<BTreeSet<Vec<u8>>, Error> {
    let root = workdir(repo)?;
    let mut files = BTreeSet::new();
    let mut pending: Vec<(PathBuf, bool)> = occupant(root, Path::new(OsStr::from_bytes(path)))?
        .map(|(found, metadata)| (found, metadata.is_dir()))
        .into_iter()
        .collect();
    while let Some((current, is_directory)) = pending.pop() {
        let absolute = root.join(&current);
        if !is_directory || holds_repository(&absolute)? {
            files.insert(current.into_os_string().into_vec());
            continue;
        }
        for child in fs::read_dir(&absolute).map_err(|error| io_error(&current, error))? {
            let child = child.map_err(|error| io_error(&current, error))?;
            let kind = child.file_type().map_err(|error| io_error(&current, error))?;
            pending.push((current.join(child.file_name()), kind.is_dir()));
        }
    }
    Ok(files)
}

pub(crate) struct DiscardRequest {
    pub operation: DiscardOperation,
    pub workdir_paths: BTreeSet<Vec<u8>>,
    pub staged_paths: BTreeSet<Vec<u8>>,
    pub after: Files,
    pub environment: GitEnvironmentPolicy,
    pub confirm_without_backup: bool,
}

struct Refusal {
    reason: DiscardNotSavedReason,
    detail: String,
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self { reason: DiscardNotSavedReason::Failed, detail: error.to_string() }
    }
}

fn too_large() -> Refusal {
    Refusal { reason: DiscardNotSavedReason::TooLarge, detail: SAVE_TOO_LARGE.to_owned() }
}

fn inspect(repo: &Repository, raw: &[u8]) -> Result<Option<(PathBuf, Metadata)>, Error> {
    let root = workdir(repo)?;
    let relative = Path::new(OsStr::from_bytes(raw));
    let Some((_, metadata)) = occupant(root, relative)?.filter(|(found, _)| found == relative)
    else {
        return Ok(None);
    };
    if metadata.is_dir() {
        return match holds_repository(&root.join(relative))? {
            true => Err(unsavable(SUBMODULE)),
            false => Ok(None),
        };
    }
    let target = recovery_path(repo, &encode(raw))?;
    if !metadata.is_file() && !metadata.is_symlink() {
        return Err(unsavable(SPECIAL_FILE));
    }
    if metadata.len() > DISCARD_MAX_FILE_BYTES {
        return Err(unsavable(FILE_TOO_LARGE));
    }
    if metadata.is_file() {
        File::open(&target).map_err(|error| io_error(relative, error))?;
    }
    Ok(Some((target, metadata)))
}

fn read_present(target: &Path, metadata: &Metadata) -> Result<(Vec<u8>, u32), Error> {
    let read = if metadata.is_symlink() {
        fs::read_link(target).map(|link| (link.into_os_string().into_vec(), LINK_MODE))
    } else if !metadata.is_file() {
        return Err(unsavable(SPECIAL_FILE));
    } else if metadata.permissions().mode() & OWNER_EXECUTE_BIT != 0 {
        fs::read(target).map(|content| (content, EXECUTABLE_MODE))
    } else {
        fs::read(target).map(|content| (content, FILE_MODE))
    };
    read.map_err(|error| io_error(target, error))
}

fn collect(
    repo: &Repository,
    request: &DiscardRequest,
    unsaved: &mut BTreeMap<Vec<u8>, String>,
) -> Result<[Files; 4], Refusal> {
    if request.workdir_paths.len() + request.staged_paths.len() > DISCARD_MAX_PATHS {
        return Err(Refusal {
            reason: DiscardNotSavedReason::TooManyPaths,
            detail: SAVE_TOO_MANY_PATHS.to_owned(),
        });
    }
    let mut files: [Files; 4] = Default::default();
    let [before, after, index_before, index_after] = &mut files;
    let mut candidates = Vec::new();
    let mut size = 0u64;
    for raw in &request.workdir_paths {
        match inspect(repo, raw) {
            Ok(found) => {
                size = size.saturating_add(found.iter().map(|(_, metadata)| metadata.len()).sum());
                candidates.push((raw, found));
            }
            Err(error) => {
                unsaved.insert(raw.clone(), error.to_string());
            }
        }
    }
    let index = repo.index().map_err(git_error)?;
    for raw in &request.staged_paths {
        let relative = Path::new(OsStr::from_bytes(raw));
        let staged = index.get_path(relative, 0);
        if staged.as_ref().is_some_and(is_intent_to_add) || is_unmerged(&index, relative) {
            continue;
        }
        let staged = staged.map(|entry| (entry.id, entry.mode));
        let next = request.after.get(raw).copied();
        if staged.iter().chain(&next).any(|(_, mode)| *mode == GITLINK_MODE) {
            unsaved.insert(raw.clone(), SUBMODULE.to_owned());
            continue;
        }
        index_before.extend(staged.map(|entry| (raw.clone(), entry)));
        index_after.extend(next.map(|entry| (raw.clone(), entry)));
    }
    if !unsaved.is_empty() && !request.confirm_without_backup {
        let causes: BTreeSet<&str> = unsaved.values().map(String::as_str).collect();
        return Err(Refusal {
            reason: DiscardNotSavedReason::Failed,
            detail: causes.into_iter().collect::<Vec<_>>().join("; "),
        });
    }
    if size > DISCARD_MAX_REPO_BYTES {
        return Err(too_large());
    }
    for (raw, found) in candidates {
        if let Some((target, metadata)) = found {
            let (content, mode) = read_present(&target, &metadata)?;
            before.insert(raw.clone(), (repo.blob(&content).map_err(git_error)?, mode));
        }
        let next = request.after.get(raw).filter(|(_, mode)| *mode != GITLINK_MODE);
        after.extend(next.map(|entry| (raw.clone(), *entry)));
    }
    drop_unchanged(before, after);
    drop_unchanged(index_before, index_after);
    match blob_sizes(repo, &files)?.values().sum::<u64>() > DISCARD_MAX_REPO_BYTES {
        true => Err(too_large()),
        false => Ok(files),
    }
}

fn is_unmerged(index: &Index, relative: &Path) -> bool {
    UNMERGED_STAGES.iter().any(|stage| index.get_path(relative, *stage).is_some())
}

fn drop_unchanged(before: &mut Files, after: &mut Files) {
    before.retain(|raw, entry| {
        let changed = after.get(raw) != Some(&*entry);
        if !changed {
            after.remove(raw);
        }
        changed
    });
}

fn blob_sizes(repo: &Repository, files: &[Files; 4]) -> Result<BTreeMap<Oid, u64>, Error> {
    let oids: BTreeSet<Oid> = files.iter().flat_map(Files::values).map(|(oid, _)| *oid).collect();
    oids.into_iter().map(|oid| blob_size(repo, oid).map(|size| (oid, size))).collect()
}

fn save(
    repo: &Repository,
    request: &DiscardRequest,
    unsaved: &mut BTreeMap<Vec<u8>, String>,
) -> Result<Option<String>, Refusal> {
    let files = collect(repo, request, unsaved)?;
    if files.iter().all(Files::is_empty) {
        return Ok(None);
    }
    Ok(Some(write_entry(repo, request.operation, &files, encode_paths(unsaved.keys()))?))
}

fn encode_paths<'path>(paths: impl IntoIterator<Item = &'path Vec<u8>>) -> Vec<String> {
    paths.into_iter().map(|path| encode(path)).collect()
}

fn write_entry(
    repo: &Repository,
    operation: DiscardOperation,
    files: &[Files; 4],
    unsaved_paths: Vec<String>,
) -> Result<String, Error> {
    let mut builder = repo.treebuilder(None).map_err(git_error)?;
    for (name, files) in TREES.into_iter().zip(files) {
        let mut index = Index::new_ext(repo.object_format()).map_err(git_error)?;
        for (raw, (oid, mode)) in files {
            index.add(&index_entry(raw.clone(), *oid, *mode)).map_err(git_error)?;
        }
        let tree = index.write_tree_to(repo).map_err(git_error)?;
        builder.insert(name, tree, i32::from(FileMode::Tree)).map_err(git_error)?;
    }
    let tree = builder.write().and_then(|oid| repo.find_tree(oid)).map_err(git_error)?;
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).map_err(git_error)?;
    let message = DiscardMessage {
        version: DISCARD_MESSAGE_VERSION,
        operation,
        created_at: unix_now()?,
        worktree: worktree_identity(repo),
        unsaved_paths,
    };
    let message = serde_json::to_string(&message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let commit =
        repo.commit(None, &signature, &signature, &message, &tree, &[]).map_err(git_error)?;
    let id = commit.to_string();
    match repo.reference(&discard_ref_name(&id), commit, false, "discard entry") {
        Ok(_) => Ok(id),
        Err(error) if error.code() == ErrorCode::Exists => Ok(id),
        Err(error) => Err(git_error(error)),
    }
}

// NGG-4365: the whole entry is saved under a private ref before the action runs.
pub(crate) fn capture_around<T>(
    repo: &Repository,
    request: DiscardRequest,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, DiscardCaptureOutcome), Error> {
    let mut unsaved = BTreeMap::new();
    let (discard_id, not_saved) = match save(repo, &request, &mut unsaved) {
        Ok(id) => (id, None),
        Err(refusal) if request.confirm_without_backup => (None, Some(refusal.reason)),
        Err(Refusal { detail: reason, .. }) => {
            let paths = match unsaved.is_empty() {
                true => encode_paths(request.workdir_paths.union(&request.staged_paths)),
                false => encode_paths(unsaved.keys()),
            };
            return Err(rejected(DiscardRejection::SaveRequired { paths, reason }));
        }
    };
    let value = match (run(), &discard_id) {
        (Err(primary), Some(id)) => {
            return Err(Error::DiscardInterrupted { primary: Box::new(primary), id: id.clone() });
        }
        (result, _) => result?,
    };
    let cleanup_warning = discard_id
        .as_deref()
        .and_then(|id| cleanup(repo, id, request.environment).err())
        .map(|error| error.to_string());
    let unsaved_paths = encode_paths(unsaved.keys());
    Ok((value, DiscardCaptureOutcome { discard_id, unsaved_paths, not_saved, cleanup_warning }))
}

struct DiscardEntry {
    id: String,
    message: DiscardMessage,
    files: [Files; 4],
    blobs: BTreeMap<Oid, u64>,
}

fn entry_id(reference: &Reference<'_>) -> Result<String, Error> {
    let name = reference.name().map_err(git_error)?;
    match name.strip_prefix(DISCARD_REF_PREFIX) {
        Some(id) => Ok(id.to_owned()),
        None => Err(corrupt(name, MALFORMED_METADATA)),
    }
}

fn read_entry(repo: &Repository, reference: &Reference<'_>) -> Result<DiscardEntry, Error> {
    let id = entry_id(reference)?;
    let commit = reference.peel_to_commit().map_err(|error| corrupt_git(&id, error))?;
    let text = commit.message().map_err(|error| corrupt_git(&id, error))?;
    let message: DiscardMessage =
        serde_json::from_str(text).map_err(|_| corrupt(&id, MALFORMED_METADATA))?;
    if commit.parent_count() != 0 || message.version != DISCARD_MESSAGE_VERSION {
        return Err(corrupt(&id, MALFORMED_METADATA));
    }
    let tree = commit.tree().map_err(|error| corrupt_git(&id, error))?;
    let mut files: [Files; 4] = Default::default();
    for (name, files) in TREES.into_iter().zip(&mut files) {
        let subtree = tree.get_name(name).ok_or_else(|| corrupt(&id, MISSING_TREES))?;
        let subtree = repo.find_tree(subtree.id()).map_err(|error| corrupt_git(&id, error))?;
        let mut index = Index::new_ext(repo.object_format()).map_err(git_error)?;
        index.read_tree(&subtree).map_err(|error| corrupt_git(&id, error))?;
        files.extend(index.iter().map(|entry| (entry.path, (entry.id, entry.mode))));
    }
    let blobs = blob_sizes(repo, &files).map_err(|error| corrupt(&id, &error.to_string()))?;
    Ok(DiscardEntry { id, message, files, blobs })
}

fn discard_refs(repo: &Repository) -> Result<Vec<Reference<'_>>, Error> {
    let glob = format!("{DISCARD_REF_PREFIX}*");
    repo.references_glob(&glob)
        .map_err(git_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(git_error)
}

fn find_entry_ref<'repo>(repo: &'repo Repository, id: &str) -> Result<Reference<'repo>, Error> {
    if !is_canonical_oid_hex(id) {
        return Err(rejected(DiscardRejection::InvalidEntryId { id: id.to_owned() }));
    }
    repo.find_reference(&discard_ref_name(id)).map_err(|error| {
        if error.code() == ErrorCode::NotFound {
            rejected(DiscardRejection::EntryNotFound { id: id.to_owned() })
        } else {
            git_error(error)
        }
    })
}

fn ensure_same_worktree(repo: &Repository, entry: &DiscardEntry) -> Result<(), Error> {
    if entry.message.worktree == worktree_identity(repo) {
        Ok(())
    } else {
        Err(rejected(DiscardRejection::ForeignWorktree { id: entry.id.clone() }))
    }
}

pub fn list_discards(repo_path: &str) -> Result<DiscardListing, Error> {
    let repo = open_repository(repo_path)?;
    let identity = worktree_identity(&repo);
    let mut entries = Vec::new();
    let mut unreadable_entries = Vec::new();
    let mut blobs: BTreeMap<Oid, u64> = BTreeMap::new();
    for reference in discard_refs(&repo)? {
        let entry = match read_entry(&repo, &reference) {
            Ok(entry) => entry,
            Err(_) => {
                unreadable_entries.push(entry_id(&reference)?);
                continue;
            }
        };
        blobs.extend(&entry.blobs);
        if entry.message.worktree == identity {
            let paths: BTreeSet<&Vec<u8>> = entry.files.iter().flat_map(Files::keys).collect();
            entries.push(DiscardSummary {
                paths: encode_paths(paths),
                byte_size: entry.blobs.values().sum(),
                id: entry.id,
                operation: entry.message.operation,
                created_at: entry.message.created_at,
            });
        }
    }
    entries.sort_by_key(|summary| Reverse(summary.created_at));
    Ok(DiscardListing {
        entries,
        budget_bytes_used: blobs.values().sum(),
        budget_bytes_max: DISCARD_MAX_REPO_BYTES,
        retention_days: DISCARD_RETENTION_DAYS,
        unreadable_entries,
    })
}

pub fn delete_discard(
    repo_path: &str,
    id: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let reference = find_entry_ref(&repo, id)?;
    let entry = read_entry(&repo, &reference)?;
    ensure_same_worktree(&repo, &entry)?;
    crate::ref_transaction::delete_reference(&repo, &reference, environment)
}

pub(crate) fn delete_all_discards(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<usize, Error> {
    let mut removed = 0usize;
    for reference in discard_refs(repo)? {
        crate::ref_transaction::delete_reference(repo, &reference, environment)?;
        removed += 1;
    }
    Ok(removed)
}

// NGG-4365: oldest evicted first; a blob shared by entries counts once.
fn cleanup(repo: &Repository, kept: &str, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let now = unix_now()?;
    let mut unreadable = Ok(());
    let mut entries = Vec::new();
    for reference in discard_refs(repo)? {
        match read_entry(repo, &reference) {
            Ok(entry) => entries.push((entry.message.created_at.min(now), entry)),
            Err(error) => unreadable = Err(error),
        }
    }
    entries.sort_by_key(|(created_at, entry)| (entry.id != kept, Reverse(*created_at)));
    let mut blobs: BTreeMap<Oid, u64> = BTreeMap::new();
    let mut full = false;
    for (created_at, entry) in entries {
        blobs.extend(&entry.blobs);
        full |= blobs.values().sum::<u64>() > DISCARD_MAX_REPO_BYTES;
        let expired = now.saturating_sub(created_at) > DISCARD_RETENTION_SECONDS;
        if entry.id == kept || !(full || expired) {
            continue;
        }
        match repo.find_reference(&discard_ref_name(&entry.id)) {
            Ok(reference) => {
                crate::ref_transaction::delete_reference(repo, &reference, environment)?;
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_error(error)),
        }
    }
    unreadable
}

pub fn restore_discard(repo_path: &str, id: &str) -> Result<DiscardRestoreOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo)? {
        return Err(rejected(DiscardRejection::OperationInProgress));
    }
    let entry = read_entry(&repo, &find_entry_ref(&repo, id)?)?;
    ensure_same_worktree(&repo, &entry)?;
    let [before, after, index_before, index_after] = &entry.files;
    let unstaged_paths = restore_index(&repo, index_before, index_after)?;
    let mut restored_paths = Vec::new();
    let mut conflicted_paths = Vec::new();
    let removed = after.keys().filter(|raw| !before.contains_key(*raw));
    for raw in removed.chain(before.keys()) {
        match restore_file(&repo, raw, before.get(raw), after.get(raw)) {
            Ok(true) => restored_paths.push(encode(raw)),
            Ok(false) => {}
            Err(_) => conflicted_paths.push(encode(raw)),
        }
    }
    Ok(DiscardRestoreOutcome {
        id: entry.id,
        status: match conflicted_paths.is_empty() {
            true => DiscardRestoreStatus::Applied,
            false => DiscardRestoreStatus::Conflicted,
        },
        restored_paths,
        conflicted_paths,
        unstaged_paths,
        not_restored_paths: entry.message.unsaved_paths,
    })
}

fn restore_file(
    repo: &Repository,
    raw: &[u8],
    before: Option<&Entry>,
    after: Option<&Entry>,
) -> Result<bool, Error> {
    let root = workdir(repo)?;
    let relative = Path::new(OsStr::from_bytes(raw));
    let name = encode(raw);
    let stale = || Error::WorkingFileStale { path: name.clone() };
    let failed = |error| io_error(relative, error);
    let present = match occupant(root, relative)?.filter(|(found, _)| found == relative) {
        Some((_, metadata)) if metadata.is_dir() => return Err(stale()),
        Some((_, metadata)) => Some(read_present(&root.join(relative), &metadata)?),
        None => None,
    };
    let current = match &present {
        Some((content, mode)) => {
            let oid = Oid::hash_object_ext(ObjectType::Blob, content, repo.object_format());
            Some((oid.map_err(git_error)?, *mode))
        }
        None => None,
    };
    if current.as_ref() == before {
        return Ok(false);
    }
    let target = recovery_path(repo, &name)?;
    let expected = match &current {
        Some((oid, mode)) => {
            before.into_iter().chain(after).any(|(saved, saved_mode)| {
                saved == oid && (*saved_mode == LINK_MODE) == (*mode == LINK_MODE)
            }) || (*mode != LINK_MODE && checks_in_as(repo, relative, &target, after)?)
        }
        None => after.is_none(),
    };
    if !expected {
        return Err(stale());
    }
    let Some((oid, mode)) = before else {
        fs::remove_file(&target).map_err(failed)?;
        return remove_empty_parents(root, relative).map(|()| true);
    };
    let blob = repo.find_blob(*oid).map_err(git_error)?;
    match &present {
        Some((content, present_mode)) if ![*present_mode, *mode].contains(&LINK_MODE) => {
            if !publish_if_matches(&target, blob.content(), content).map_err(failed)? {
                return Err(stale());
            }
        }
        _ => {
            if present.is_some() {
                fs::remove_file(&target).map_err(failed)?;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(failed)?;
            }
            if *mode == LINK_MODE {
                symlink(OsStr::from_bytes(blob.content()), &target).map_err(failed)?;
                return Ok(true);
            }
            publish(&target, blob.content(), true).map_err(failed)?;
        }
    }
    let bits = fs::symlink_metadata(&target).map_err(failed)?.permissions().mode();
    let wanted = match *mode == EXECUTABLE_MODE {
        true => bits | ((bits & READ_BITS) >> 2),
        false => bits & !EXECUTE_BITS,
    };
    if wanted != bits {
        fs::set_permissions(&target, Permissions::from_mode(wanted)).map_err(failed)?;
    }
    Ok(true)
}

fn checks_in_as(
    repo: &Repository,
    relative: &Path,
    target: &Path,
    after: Option<&Entry>,
) -> Result<bool, Error> {
    let Some((oid, _)) = after.filter(|(_, mode)| *mode != LINK_MODE) else {
        return Ok(false);
    };
    let mut attributes_path = OsString::from("--path=");
    attributes_path.push(relative);
    let mut hash = command(repo, GitEnvironmentPolicy::ScrubInherited)?;
    hash.arg("hash-object").arg(attributes_path).arg("--").arg(target);
    let output =
        capture_capped_output(&mut hash, OPERATION, Some(HASH_OUTPUT_BYTES), HASH_OUTPUT_BYTES)?;
    Ok(output.stdout.trim_ascii() == oid.to_string().as_bytes())
}

fn remove_empty_parents(root: &Path, relative: &Path) -> Result<(), Error> {
    for parent in relative.ancestors().skip(1).filter(|parent| !parent.as_os_str().is_empty()) {
        match fs::remove_dir(root.join(parent)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => return Ok(()),
            Err(error) => return Err(io_error(parent, error)),
        }
    }
    Ok(())
}

fn restore_index(repo: &Repository, before: &Files, after: &Files) -> Result<Vec<String>, Error> {
    let mut unstaged = Vec::new();
    let paths: BTreeSet<&Vec<u8>> = before.keys().chain(after.keys()).collect();
    if paths.is_empty() {
        return Ok(unstaged);
    }
    let mut index = repo.index().map_err(git_error)?;
    index.read(true).map_err(git_error)?;
    for raw in paths {
        let relative = Path::new(OsStr::from_bytes(raw));
        let current = index.get_path(relative, 0).map(|entry| (entry.id, entry.mode));
        if is_unmerged(&index, relative) {
            unstaged.push(encode(raw));
        } else if current.as_ref() == before.get(raw) {
            continue;
        } else if current.as_ref() != after.get(raw) {
            unstaged.push(encode(raw));
        } else if let Some((oid, mode)) = before.get(raw) {
            index.add(&index_entry(raw.clone(), *oid, *mode)).map_err(git_error)?;
        } else {
            index.remove_path(relative).map_err(git_error)?;
        }
    }
    index.write().map_err(git_error)?;
    Ok(unstaged)
}

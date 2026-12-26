use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use git2::{
    Delta, Diff, DiffFile, DiffOptions, ErrorCode, FileMode, Index, IndexEntry, IndexTime,
    ObjectType, Oid, Reference, Repository, RepositoryState, Signature, Tree,
};
use rustix::fs::Access;
use rustix::io::Errno;
use shared_errors::{DiscardRejection, Error};
use shared_types::{
    DiscardCaptureOutcome, DiscardConflict, DiscardListing, DiscardNotSavedReason,
    DiscardOperation, DiscardRestoreOutcome, DiscardRestoreStatus, DiscardSummary,
};

use crate::checkout_filters::recovery_path;
use crate::commit::is_intent_to_add;
use crate::external_filter::{
    commit_index, comparing_edits, filtered_statuses, with_clean_filters,
};
use crate::git_environment::GitEnvironmentPolicy;
use crate::merge_cleanup::is_hidden;
use crate::path_identity::encode;
use crate::ref_ledger::DISCARD_REF_PREFIX;
use crate::repository::{git_err, open_repository};
use crate::reset::diff_paths;
use crate::sequence_state::{pending_sequence, repository_operation_in_progress};
use crate::tree_switch::INDEX_STAGES;
use crate::validation::is_absent;
use crate::worktree_file::{Durability, Standing, replace};

pub(crate) const DISCARD_MAX_REPO_BYTES: u64 = 500 * 1024 * 1024;
pub(crate) const DISCARD_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
pub(crate) const DISCARD_MAX_PATHS: usize = 5_000;
const DISCARD_RETENTION_DAYS: u32 = 14;
const DISCARD_RETENTION_SECONDS: i64 = DISCARD_RETENTION_DAYS as i64 * 24 * 60 * 60;
const CLEANUP_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const CLEANUP_STAMP: &str = "last-cleanup";
const DISCARD_MESSAGE_VERSION: u32 = 1;
const REMOVED_WORKTREE_IN_OPERATION: &str =
    "a merge, rebase or similar operation is still in progress in this worktree";

const DISCARD_FAMILY: &str = "discards";
const SYMLINKS_KEY: &str = "core.symlinks";
const OPERATION: &str = "discard";
const SIGNATURE_NAME: &str = "gitvane";
const SIGNATURE_EMAIL: &str = "gitvane@localhost";

const TREES: [&str; 4] = ["before", "after", "index-before", "index-after"];
const UNMERGED_STAGES: [i32; 3] = [1, 2, 3];
pub(crate) const LINK_MODE: u32 = 0o120_000;
const FILE_MODE: u32 = 0o100_644;
const EXECUTABLE_MODE: u32 = 0o100_755;
pub(crate) const GITLINK_MODE: u32 = 0o160_000;
const OWNER_EXECUTE_BIT: u32 = 0o100;
const GIT_DIRECTORY_NAME: &str = ".git";

const MALFORMED_METADATA: &str = "discard entry metadata could not be parsed";
const MISSING_TREES: &str = "discard entry is missing one of its trees";

const SAVE_TOO_MANY_PATHS: &str = "too many paths change at once";
const SAVE_TOO_LARGE: &str = "the changed files are too large together";
const FILE_TOO_LARGE: &str = "the file is too large";
const SPECIAL_FILE: &str = "it is neither a file nor a symlink";
const NESTED_REPOSITORY: &str = "it is a nested repository that would be replaced";
const ESCAPING_LINK: &str = "it is a symlink that leaves the worktree";
const CHANGED_SINCE: &str = "it changed after the discard";

type Entry = (Oid, u32);
pub(crate) type Files = BTreeMap<Vec<u8>, Entry>;
type States = BTreeMap<Vec<u8>, Option<Entry>>;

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
    crate::ref_ledger::io_error(OPERATION, path, error)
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
    crate::ref_ledger::unix_now()
}

fn worktree_identity(repo: &Repository) -> String {
    crate::ref_ledger::worktree_identity(repo)
}

fn discard_ref_name(id: &str) -> String {
    format!("{DISCARD_REF_PREFIX}{id}")
}

fn marker_path(repo: &Repository, id: &str) -> PathBuf {
    crate::ref_ledger::marker_path(repo, DISCARD_FAMILY, id)
}

fn mark(repo: &Repository, id: &str) -> Result<(), Error> {
    crate::ref_ledger::mark(OPERATION, repo, DISCARD_FAMILY, id)
}

fn sync_with_parents(repo: &Repository, paths: &[&Path]) -> Result<(), Error> {
    crate::ref_ledger::sync_with_parents(OPERATION, repo, paths)
}

fn sync_objects(repo: &Repository, commit: Oid, tree: &Tree<'_>) -> Result<(), Error> {
    crate::ref_ledger::sync_objects(OPERATION, repo, commit, tree)
}

fn remove_entry(
    repo: &Repository,
    reference: &Reference<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let id = entry_id(reference)?;
    crate::ref_transaction::delete_reference_no_hook(repo, reference, environment)?;
    crate::ref_ledger::remove_marker(OPERATION, repo, DISCARD_FAMILY, &id)
}

pub(crate) fn index_entry(path: Vec<u8>, id: Oid, mode: u32) -> IndexEntry {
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
    repo.workdir().ok_or_else(|| unsavable(shared_errors::BARE_REPOSITORY_SENTENCE))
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

pub(crate) fn holds_repository(directory: &Path) -> Result<bool, Error> {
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

pub(crate) fn replaced_by_folded_name(
    repo: &Repository,
    diff: &Diff<'_>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let index = repo.index().map_err(git_error)?;
    let renamed = tracked_files_removed(repo, &index, diff)?;
    let mut replaced = BTreeSet::new();
    let mut listings = Listings::new();
    for added in diff.deltas().map(|delta| delta.new_file()).filter(DiffFile::exists) {
        let Some(path) = added.path_bytes() else {
            continue;
        };
        for file in standing(repo, path)? {
            let relative = Path::new(OsStr::from_bytes(&file));
            if !INDEX_STAGES.iter().any(|&stage| index.get_path(relative, stage).is_some())
                && !(path.is_ascii() && is_listed_exactly(repo, relative, &mut listings)?)
                && !renamed.contains(&file_identity(repo, relative)?)
                && !(file == path && is_unchanged(repo, relative, added.id())?)
            {
                replaced.insert(file);
            }
        }
    }
    Ok(replaced)
}

fn tracked_files_removed(
    repo: &Repository,
    index: &Index,
    diff: &Diff<'_>,
) -> Result<BTreeSet<(u64, u64)>, Error> {
    let root = workdir(repo)?;
    let mut removed = BTreeSet::new();
    let gone = |status| matches!(status, Delta::Deleted | Delta::Conflicted);
    for delta in diff.deltas().filter(|delta| gone(delta.status())) {
        let Some(path) = delta.old_file().path_bytes() else {
            continue;
        };
        let relative = Path::new(OsStr::from_bytes(path));
        let is_tracked = INDEX_STAGES
            .iter()
            .any(|&stage| index.get_path(relative, stage).is_some_and(|entry| entry.path == path));
        let stands = occupant(root, relative)?
            .is_some_and(|(found, metadata)| found == relative && !metadata.is_dir());
        if is_tracked && stands {
            removed.insert(file_identity(repo, relative)?);
        }
    }
    Ok(removed)
}

type Listings = BTreeMap<PathBuf, BTreeSet<OsString>>;

fn is_listed_exactly(
    repo: &Repository,
    relative: &Path,
    listings: &mut Listings,
) -> Result<bool, Error> {
    let mut directory = workdir(repo)?.to_path_buf();
    for component in relative.components() {
        let names = match listings.entry(directory.clone()) {
            btree_map::Entry::Occupied(known) => known.into_mut(),
            btree_map::Entry::Vacant(unread) => unread.insert(
                fs::read_dir(&directory)
                    .and_then(|entries| {
                        entries.map(|entry| entry.map(|entry| entry.file_name())).collect()
                    })
                    .map_err(|error| io_error(relative, error))?,
            ),
        };
        if !names.contains(component.as_os_str()) {
            return Ok(false);
        }
        directory.push(component);
    }
    Ok(true)
}

fn file_identity(repo: &Repository, relative: &Path) -> Result<(u64, u64), Error> {
    let metadata = fs::symlink_metadata(workdir(repo)?.join(relative))
        .map_err(|error| io_error(relative, error))?;
    Ok((metadata.dev(), metadata.ino()))
}

fn is_unchanged(repo: &Repository, relative: &Path, oid: Oid) -> Result<bool, Error> {
    let metadata = fs::symlink_metadata(workdir(repo)?.join(relative))
        .map_err(|error| io_error(relative, error))?;
    Ok(metadata.is_file() && has_content(repo, relative, oid)?)
}

pub(crate) fn marked_changes(repo: &Repository, index: &Index) -> Result<BTreeSet<Vec<u8>>, Error> {
    let marked = index.iter().filter(|entry| is_hidden(entry) && entry.mode != GITLINK_MODE);
    changed_from(repo, marked.collect())
}

pub(crate) fn changed_from(
    repo: &Repository,
    expected: Vec<IndexEntry>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let root = workdir(repo)?;
    let mut compared = Index::new_ext(repo.object_format()).map_err(git_error)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).update_index(false);
    for entry in expected {
        let relative = Path::new(OsStr::from_bytes(&entry.path));
        if occupant(root, relative)?.is_some_and(|(found, _)| found == relative) {
            options.pathspec(entry.path.as_slice()).map_err(git_error)?;
            compared.add(&index_entry(entry.path, entry.id, entry.mode)).map_err(git_error)?;
        }
    }
    if compared.is_empty() {
        return Ok(BTreeSet::new());
    }
    comparing_edits(repo, GitEnvironmentPolicy::ScrubInherited, || {
        repo.diff_index_to_workdir(Some(&compared), Some(&mut options))
            .map(|diff| diff_paths(&diff))
            .map_err(git_error)
    })
}

pub(crate) struct DiscardRequest {
    pub operation: DiscardOperation,
    pub workdir_paths: BTreeSet<Vec<u8>>,
    pub staged_paths: BTreeSet<Vec<u8>>,
    pub after: Files,
    pub environment: GitEnvironmentPolicy,
    pub confirm_without_backup: bool,
    pub confirmed_unsaved_paths: Vec<String>,
}

struct Refusal {
    reason: DiscardNotSavedReason,
    detail: String,
    all_lost: bool,
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self { reason: DiscardNotSavedReason::Failed, detail: error.to_string(), all_lost: true }
    }
}

fn too_large() -> Refusal {
    Refusal {
        reason: DiscardNotSavedReason::TooLarge,
        detail: SAVE_TOO_LARGE.to_owned(),
        all_lost: true,
    }
}

fn is_replaced(relative: &Path, after: &Files) -> bool {
    relative
        .ancestors()
        .filter_map(|path| after.get(path.as_os_str().as_bytes()))
        .any(|(_, mode)| *mode != GITLINK_MODE)
}

fn leaves_worktree(relative: &Path, link: &Path) -> bool {
    let mut depth = relative.ancestors().skip(2).count();
    let mut descended = false;
    for component in link.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(_) => descended = true,
            Component::ParentDir if depth > 0 && !descended => depth -= 1,
            _ => return true,
        }
    }
    false
}

fn inspect(repo: &Repository, raw: &[u8], after: &Files) -> Result<u64, Error> {
    let root = workdir(repo)?;
    let relative = Path::new(OsStr::from_bytes(raw));
    let failed = |error| io_error(relative, error);
    let Some((_, metadata)) = occupant(root, relative)?.filter(|(found, _)| found == relative)
    else {
        return Ok(0);
    };
    if metadata.is_dir() {
        return match is_replaced(relative, after) && holds_repository(&root.join(relative))? {
            true => Err(unsavable(NESTED_REPOSITORY)),
            false => Ok(0),
        };
    }
    let target = recovery_path(repo, &encode(raw))?;
    if metadata.is_symlink() {
        if leaves_worktree(relative, &fs::read_link(&target).map_err(failed)?) {
            return Err(unsavable(ESCAPING_LINK));
        }
    } else if !metadata.is_file() {
        return Err(unsavable(SPECIAL_FILE));
    } else if metadata.len() > DISCARD_MAX_FILE_BYTES {
        return Err(unsavable(FILE_TOO_LARGE));
    } else {
        File::open(&target).map_err(failed)?;
    }
    Ok(metadata.len())
}

pub(crate) fn unsavable_count(
    repo: &Repository,
    paths: &BTreeSet<Vec<u8>>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<usize, Error> {
    if paths.len() > DISCARD_MAX_PATHS {
        return Ok(paths.len());
    }
    let index = repo.index().map_err(git_error)?;
    let after: Files = paths
        .iter()
        .filter_map(|raw| {
            let entry = index.get_path(Path::new(OsStr::from_bytes(raw)), 0)?;
            Some((raw.clone(), (entry.id, entry.mode)))
        })
        .collect();
    let mut candidates = Vec::new();
    let mut size = 0u64;
    for raw in paths {
        checkpoint()?;
        if let Ok(bytes) = inspect(repo, raw, &after) {
            size = size.saturating_add(bytes);
            candidates.push(raw);
        }
    }
    let unsavable = paths.len() - candidates.len();
    if exceeds_repo_limit(size) {
        return Ok(paths.len());
    }
    let mut blobs = BTreeMap::new();
    for raw in candidates {
        checkpoint()?;
        let found = present(repo, raw, DISCARD_MAX_FILE_BYTES)?;
        let next = after.get(raw).filter(|(_, mode)| *mode != GITLINK_MODE);
        if found.as_ref().map(|(_, entry)| entry) == next {
            continue;
        }
        if let Some((content, (oid, _))) = found {
            blobs.insert(oid, content.len() as u64);
        }
        if let Some((oid, _)) = next {
            blobs.insert(*oid, blob_size(repo, *oid)?);
        }
    }
    Ok(if exceeds_repo_limit(blobs.values().sum()) { paths.len() } else { unsavable })
}

fn exceeds_repo_limit(bytes: u64) -> bool {
    bytes > DISCARD_MAX_REPO_BYTES
}

fn present(repo: &Repository, raw: &[u8], limit: u64) -> Result<Option<(Vec<u8>, Entry)>, Error> {
    let root = workdir(repo)?;
    let relative = Path::new(OsStr::from_bytes(raw));
    let failed = |error| io_error(relative, error);
    let Some((_, metadata)) = occupant(root, relative)?
        .filter(|(found, metadata)| found == relative && !metadata.is_dir())
    else {
        return Ok(None);
    };
    let target = root.join(relative);
    let mut content = Vec::new();
    let mode = if metadata.is_symlink() {
        content = fs::read_link(&target).map_err(failed)?.into_os_string().into_vec();
        LINK_MODE
    } else if !metadata.is_file() {
        return Err(unsavable(SPECIAL_FILE));
    } else {
        File::open(&target)
            .and_then(|file| file.take(limit.saturating_add(1)).read_to_end(&mut content))
            .map_err(failed)?;
        match metadata.permissions().mode() & OWNER_EXECUTE_BIT != 0 {
            true => EXECUTABLE_MODE,
            false => FILE_MODE,
        }
    };
    if content.len() as u64 > limit {
        return Err(unsavable(FILE_TOO_LARGE));
    }
    let oid = Oid::hash_object_ext(ObjectType::Blob, &content, repo.object_format())
        .map_err(git_error)?;
    Ok(Some((content, (oid, mode))))
}

fn collect(
    repo: &Repository,
    request: &DiscardRequest,
    unsaved: &mut BTreeMap<Vec<u8>, String>,
) -> Result<([Files; 4], States), Refusal> {
    if request.workdir_paths.len() + request.staged_paths.len() > DISCARD_MAX_PATHS {
        return Err(Refusal {
            reason: DiscardNotSavedReason::TooManyPaths,
            detail: SAVE_TOO_MANY_PATHS.to_owned(),
            all_lost: true,
        });
    }
    let mut files: [Files; 4] = Default::default();
    let [before, after, index_before, index_after] = &mut files;
    let mut candidates = Vec::new();
    let mut size = 0u64;
    for raw in &request.workdir_paths {
        match inspect(repo, raw, &request.after) {
            Ok(bytes) => {
                size = size.saturating_add(bytes);
                candidates.push(raw);
            }
            Err(error) => {
                unsaved.insert(raw.clone(), error.to_string());
            }
        }
    }
    if exceeds_repo_limit(size) {
        return Err(too_large());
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
        index_before.extend(staged.map(|entry| (raw.clone(), entry)));
        index_after.extend(next.map(|entry| (raw.clone(), entry)));
    }
    if !unsaved.is_empty() && !request.confirm_without_backup {
        return Err(Refusal {
            reason: DiscardNotSavedReason::Failed,
            detail: causes_detail(unsaved),
            all_lost: false,
        });
    }
    let mut states = States::new();
    for raw in candidates {
        let found = present(repo, raw, DISCARD_MAX_FILE_BYTES)?;
        if let Some((content, entry)) = &found {
            repo.blob(content).map_err(git_error)?;
            before.insert(raw.clone(), *entry);
        }
        states.insert(raw.clone(), found.map(|(_, entry)| entry));
        let next = request.after.get(raw).filter(|(_, mode)| *mode != GITLINK_MODE);
        after.extend(next.map(|entry| (raw.clone(), *entry)));
    }
    drop_unchanged(before, after);
    drop_unchanged(index_before, index_after);
    match exceeds_repo_limit(blob_sizes(repo, &files)?.values().sum()) {
        true => Err(too_large()),
        false => Ok((files, states)),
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
    let oids: BTreeSet<Oid> = files
        .iter()
        .flat_map(Files::values)
        .filter(|(_, mode)| *mode != GITLINK_MODE)
        .map(|(oid, _)| *oid)
        .collect();
    oids.into_iter().map(|oid| blob_size(repo, oid).map(|size| (oid, size))).collect()
}

fn save(
    repo: &Repository,
    request: &DiscardRequest,
    unsaved: &mut BTreeMap<Vec<u8>, String>,
    destination: &Repository,
) -> Result<(Option<String>, States), Refusal> {
    let (files, states) = collect(repo, request, unsaved)?;
    if files.iter().all(Files::is_empty) {
        return Ok((None, states));
    }
    let id = write_entry(
        repo,
        request.operation,
        &files,
        encode_paths(unsaved.keys()),
        worktree_identity(destination),
    )?;
    Ok((Some(id), states))
}

fn require_unchanged(repo: &Repository, states: &States) -> Result<(), Error> {
    for (raw, state) in states {
        if present(repo, raw, DISCARD_MAX_FILE_BYTES)?.map(|(_, entry)| entry) != *state {
            return Err(Error::WorkingFileStale { path: encode(raw) });
        }
    }
    Ok(())
}

fn encode_paths<'path>(paths: impl IntoIterator<Item = &'path Vec<u8>>) -> Vec<String> {
    paths.into_iter().map(|path| encode(path)).collect()
}

fn write_entry(
    repo: &Repository,
    operation: DiscardOperation,
    files: &[Files; 4],
    unsaved_paths: Vec<String>,
    worktree: String,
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
        worktree,
        unsaved_paths,
    };
    let message = serde_json::to_string(&message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let commit =
        repo.commit(None, &signature, &signature, &message, &tree, &[]).map_err(git_error)?;
    sync_objects(repo, commit, &tree)?;
    let id = commit.to_string();
    mark(repo, &id)?;
    let name = discard_ref_name(&id);
    match repo.reference(&name, commit, false, "discard entry") {
        Err(error) if error.code() != ErrorCode::Exists => return Err(git_error(error)),
        _ => {}
    }
    let marker = marker_path(repo, &id);
    let ref_path = repo.commondir().join(&name);
    sync_with_parents(repo, &[&marker, &ref_path])?;
    Ok(id)
}

fn causes_detail(unsaved: &BTreeMap<Vec<u8>, String>) -> String {
    let causes: BTreeSet<&str> = unsaved.values().map(String::as_str).collect();
    causes.into_iter().collect::<Vec<_>>().join("; ")
}

fn lost_paths(
    request: &DiscardRequest,
    unsaved: &BTreeMap<Vec<u8>, String>,
    all_lost: bool,
) -> Vec<String> {
    match all_lost {
        true => encode_paths(request.workdir_paths.union(&request.staged_paths)),
        false => encode_paths(unsaved.keys()),
    }
}

fn confirmed_mismatch(request: &DiscardRequest, lost: &[String]) -> bool {
    if lost.is_empty() {
        return false;
    }
    let confirmed: BTreeSet<&str> =
        request.confirmed_unsaved_paths.iter().map(String::as_str).collect();
    let actual: BTreeSet<&str> = lost.iter().map(String::as_str).collect();
    !confirmed.is_empty() && confirmed != actual
}

// NGG-4365: the whole entry is saved under a private ref before the action runs.
pub(crate) fn capture_around<T>(
    repo: &Repository,
    request: DiscardRequest,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, DiscardCaptureOutcome), Error> {
    let _lease = crate::checkout_reservations::lock_common(repo.commondir())?;
    let mut unsaved = BTreeMap::new();
    let outcome = save(repo, &request, &mut unsaved, repo);
    if request.confirm_without_backup {
        let all_lost = matches!(&outcome, Err(refusal) if refusal.all_lost);
        let lost = lost_paths(&request, &unsaved, all_lost);
        if confirmed_mismatch(&request, &lost) {
            let reason = match &outcome {
                Err(refusal) => refusal.detail.clone(),
                Ok(_) => causes_detail(&unsaved),
            };
            return Err(rejected(DiscardRejection::SaveRequired { paths: lost, reason }));
        }
    }
    let (discard_id, states, not_saved) = match outcome {
        Ok((id, states)) => (id, states, None),
        Err(refusal) if request.confirm_without_backup => {
            (None, States::new(), Some(refusal.reason))
        }
        Err(Refusal { detail: reason, all_lost, .. }) => {
            let paths = lost_paths(&request, &unsaved, all_lost);
            return Err(rejected(DiscardRejection::SaveRequired { paths, reason }));
        }
    };
    let result = require_unchanged(repo, &states).and_then(|()| run());
    let value = match (result, &discard_id) {
        (Err(primary), Some(id)) => {
            return Err(Error::DiscardInterrupted { primary: Box::new(primary), id: id.clone() });
        }
        (result, _) => result?,
    };
    let mut evicted = 0;
    let cleanup_warning = discard_id
        .as_deref()
        .and_then(|id| cleanup(repo, Some(id), request.environment, &mut evicted).err())
        .map(|error| error.to_string());
    let unsaved_paths = encode_paths(unsaved.keys());
    Ok((
        value,
        DiscardCaptureOutcome { discard_id, unsaved_paths, not_saved, cleanup_warning, evicted },
    ))
}

fn own_bisect_in_progress(source: &Repository) -> Result<bool, Error> {
    Ok(source.state() == RepositoryState::Bisect
        && crate::bisect::is_own_bisect_worktree(source, OPERATION)?)
}

pub(crate) fn capture_removed_worktree(
    source: &Repository,
    destination: &Repository,
    confirmation: Option<&[String]>,
) -> Result<(), Error> {
    let index = source.index().map_err(git_error)?;
    let in_operation = index.has_conflicts()
        || (source.state() != RepositoryState::Clean && !own_bisect_in_progress(source)?)
        || pending_sequence(source)?.is_some();
    let head_tree = match source.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(git_error)?),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_error(error)),
    };
    let mut baseline = Index::new_ext(source.object_format()).map_err(git_error)?;
    if let Some(tree) = &head_tree {
        baseline.read_tree(tree).map_err(git_error)?;
    }
    let after: Files = baseline.iter().map(|entry| (entry.path, (entry.id, entry.mode))).collect();
    let staged_paths = diff_paths(
        &source.diff_tree_to_index(head_tree.as_ref(), Some(&index), None).map_err(git_error)?,
    );
    let mut workdir_paths = staged_paths.clone();
    workdir_paths.extend(marked_changes(source, &index)?);
    let mut options = git2::StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).update_index(false);
    for entry in filtered_statuses(source, OPERATION, &mut options)?.iter() {
        workdir_paths.insert(entry.path_bytes().to_vec());
    }
    for path in workdir_paths.clone() {
        for file in standing(source, &path)? {
            let relative = Path::new(OsStr::from_bytes(&file));
            if staged_paths.contains(&file)
                || !source.status_should_ignore(relative).map_err(git_error)?
            {
                workdir_paths.insert(file);
            }
        }
    }
    if in_operation && workdir_paths.is_empty() {
        return Ok(());
    }
    let request = DiscardRequest {
        operation: DiscardOperation::Paths,
        workdir_paths,
        staged_paths,
        after,
        environment: GitEnvironmentPolicy::ScrubInherited,
        confirm_without_backup: confirmation.is_some(),
        confirmed_unsaved_paths: confirmation.map_or_else(Vec::new, <[String]>::to_vec),
    };
    let mut unsaved = BTreeMap::new();
    let collected = if in_operation {
        Err(Refusal {
            reason: DiscardNotSavedReason::Failed,
            detail: REMOVED_WORKTREE_IN_OPERATION.to_owned(),
            all_lost: true,
        })
    } else {
        save(source, &request, &mut unsaved, destination)
    };
    let all_lost = matches!(&collected, Err(refusal) if refusal.all_lost);
    let lost = lost_paths(&request, &unsaved, all_lost);
    if confirmed_mismatch(&request, &lost) {
        let reason = match &collected {
            Err(refusal) => refusal.detail.clone(),
            Ok(_) => causes_detail(&unsaved),
        };
        return Err(rejected(DiscardRejection::SaveRequired { paths: lost, reason }));
    }
    let (discard_id, states) = match collected {
        Ok(collected) => collected,
        Err(_) if request.confirm_without_backup => return Ok(()),
        Err(refusal) => {
            return Err(rejected(DiscardRejection::SaveRequired {
                paths: lost,
                reason: refusal.detail,
            }));
        }
    };
    if let Some(id) = discard_id
        && let Err(error) = cleanup(source, Some(&id), request.environment, &mut 0)
    {
        tracing::warn!(%error, "discard cleanup failed");
    }
    require_unchanged(source, &states)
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
    if !crate::ref_ledger::marker_exists(OPERATION, repo, DISCARD_FAMILY, &id)? {
        return Err(rejected(DiscardRejection::ForeignClone { id }));
    }
    let commit = reference.peel_to_commit().map_err(|error| corrupt_git(&id, error))?;
    let text = commit.message().map_err(|error| corrupt_git(&id, error))?;
    let message: DiscardMessage =
        serde_json::from_str(text).map_err(|_| corrupt(&id, MALFORMED_METADATA))?;
    if commit.id().to_string() != id
        || commit.parent_count() != 0
        || message.version != DISCARD_MESSAGE_VERSION
    {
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
    crate::ref_ledger::refs_glob(OPERATION, repo, DISCARD_REF_PREFIX)
}

fn find_entry_ref<'repo>(repo: &'repo Repository, id: &str) -> Result<Reference<'repo>, Error> {
    repo.find_reference(&discard_ref_name(id)).map_err(|error| match error.code() {
        ErrorCode::NotFound => rejected(DiscardRejection::EntryNotFound { id: id.to_owned() }),
        ErrorCode::InvalidSpec => rejected(DiscardRejection::InvalidEntryId { id: id.to_owned() }),
        _ => git_error(error),
    })
}

fn ensure_same_worktree(repo: &Repository, entry: &DiscardEntry) -> Result<(), Error> {
    if entry.message.worktree == worktree_identity(repo) {
        Ok(())
    } else {
        Err(rejected(DiscardRejection::ForeignWorktree { id: entry.id.clone() }))
    }
}

pub(crate) fn is_kept(repo: &Repository, id: &str) -> Result<bool, Error> {
    match repo.find_reference(&discard_ref_name(id)) {
        Ok(_) => Ok(true),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_error(error)),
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
    remove_entry(&repo, &find_entry_ref(&repo, id)?, environment)
}

pub(crate) fn delete_all_discards(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<usize, Error> {
    let mut removed = 0usize;
    for reference in discard_refs(repo)? {
        remove_entry(repo, &reference, environment)?;
        removed += 1;
    }
    Ok(removed)
}

fn cleanup_due(path: &Path, now: SystemTime) -> Result<bool, Error> {
    let last = match fs::symlink_metadata(path).and_then(|stamp| stamp.modified()) {
        Ok(last) => last,
        Err(error) if is_absent(&error) => return Ok(true),
        Err(error) => return Err(io_error(path, error)),
    };
    Ok(last > now || last + CLEANUP_INTERVAL <= now)
}

fn is_writable(directory: &Path) -> Result<bool, Error> {
    match rustix::fs::access(directory, Access::WRITE_OK) {
        Ok(()) => Ok(true),
        Err(Errno::ACCESS | Errno::PERM | Errno::ROFS) => Ok(false),
        Err(error) => Err(io_error(directory, error.into())),
    }
}

pub fn expire_discards(repo_path: &str, environment: GitEnvironmentPolicy) -> Result<usize, Error> {
    let repo = open_repository(repo_path)?;
    if repo.is_bare() || discard_refs(&repo)?.is_empty() || !is_writable(repo.commondir())? {
        return Ok(0);
    }
    let stamp = marker_path(&repo, CLEANUP_STAMP);
    if !cleanup_due(&stamp, SystemTime::now())? {
        return Ok(0);
    }
    let Some(_lease) = crate::checkout_reservations::try_lock_common(repo.commondir())? else {
        return Ok(0);
    };
    if !cleanup_due(&stamp, SystemTime::now())? {
        return Ok(0);
    }
    crate::ref_ledger::remove_marker(OPERATION, &repo, DISCARD_FAMILY, CLEANUP_STAMP)?;
    mark(&repo, CLEANUP_STAMP)?;
    cleanup(&repo, None, environment, &mut 0)
}

// NGG-4365: oldest evicted first; a blob shared by entries counts once.
fn cleanup(
    repo: &Repository,
    kept: Option<&str>,
    environment: GitEnvironmentPolicy,
    evicted: &mut usize,
) -> Result<usize, Error> {
    let now = unix_now()?;
    let mut removed = 0;
    let mut unreadable = Ok(());
    let mut entries = Vec::new();
    let glob = format!("{DISCARD_REF_PREFIX}*");
    for reference in repo.references_glob(&glob).map_err(git_error)? {
        let reference = reference.map_err(git_error)?;
        match read_entry(repo, &reference) {
            Ok(entry) => entries.push((entry.message.created_at.min(now), entry)),
            Err(Error::Discard { reason: DiscardRejection::ForeignClone { .. } }) => {}
            Err(error) => unreadable = Err(error),
        }
    }
    crate::ref_ledger::recency_order(
        &mut entries,
        |entry: &DiscardEntry| entry.id.as_str(),
        &kept.into_iter().map(str::to_owned).collect(),
    );
    let mut blobs: BTreeMap<Oid, u64> = BTreeMap::new();
    let mut full = false;
    for (created_at, entry) in entries {
        blobs.extend(&entry.blobs);
        full |= blobs.values().sum::<u64>() > DISCARD_MAX_REPO_BYTES;
        let expired = now.saturating_sub(created_at) > DISCARD_RETENTION_SECONDS;
        if Some(entry.id.as_str()) == kept || !(full || expired) {
            continue;
        }
        match repo.find_reference(&discard_ref_name(&entry.id)) {
            Ok(reference) => {
                remove_entry(repo, &reference, environment)?;
                *evicted += usize::from(!expired);
                removed += 1;
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_error(error)),
        }
    }
    unreadable?;
    Ok(removed)
}

pub fn restore_discard(repo_path: &str, id: &str) -> Result<DiscardRestoreOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let _lease = crate::checkout_reservations::lock_common(repo.commondir())?;
    if repository_operation_in_progress(&repo)? {
        return Err(rejected(DiscardRejection::OperationInProgress));
    }
    let entry = read_entry(&repo, &find_entry_ref(&repo, id)?)?;
    ensure_same_worktree(&repo, &entry)?;
    let [before, after, index_before, index_after] = &entry.files;
    let mut planned = Vec::new();
    let mut conflicted_paths = Vec::new();
    let removed = after.keys().filter(|raw| !before.contains_key(*raw));
    for raw in removed.chain(before.keys()) {
        match state_to_replace(&repo, raw, before.get(raw), after.get(raw)) {
            Ok(Some(state)) => planned.push((raw, state)),
            Ok(None) => {}
            Err(error) => conflicted_paths.push(conflict(raw, &error)),
        }
    }
    let unstaged_paths = restore_index(&repo, index_before, index_after)?;
    let mut restored_paths = Vec::new();
    for (raw, state) in planned {
        match restore_file(&repo, raw, before.get(raw), state) {
            Ok(()) => restored_paths.push(encode(raw)),
            Err(error) => conflicted_paths.push(conflict(raw, &error)),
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

fn conflict(raw: &[u8], error: &Error) -> DiscardConflict {
    let reason = match error.validation_reason() {
        Some(reason) => reason.to_owned(),
        None => error.to_string(),
    };
    DiscardConflict { path: encode(raw), reason }
}

fn state_to_replace(
    repo: &Repository,
    raw: &[u8],
    before: Option<&Entry>,
    after: Option<&Entry>,
) -> Result<Option<Option<Entry>>, Error> {
    let relative = Path::new(OsStr::from_bytes(raw));
    let state = present(repo, raw, u64::MAX)?.map(|(_, entry)| entry);
    if state.as_ref() == before {
        return Ok(None);
    }
    let expected = match &state {
        Some((oid, mode)) => {
            let links = has_symlinks(repo)?;
            before.into_iter().chain(after).any(|(saved, saved_mode)| {
                saved == oid && (!links || (*saved_mode == LINK_MODE) == (*mode == LINK_MODE))
            }) || (*mode != LINK_MODE && checks_in_as(repo, relative, after)?)
        }
        None => after.is_none(),
    };
    if !expected {
        return Err(unsavable(CHANGED_SINCE));
    }
    if let Some((oid, _)) = before.filter(|(_, mode)| *mode == LINK_MODE) {
        let blob = repo.find_blob(*oid).map_err(git_error)?;
        if leaves_worktree(relative, Path::new(OsStr::from_bytes(blob.content()))) {
            return Err(unsavable(ESCAPING_LINK));
        }
    }
    Ok(Some(state))
}

pub(crate) fn has_symlinks(repo: &Repository) -> Result<bool, Error> {
    match repo.config().and_then(|config| config.get_bool(SYMLINKS_KEY)) {
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        configured => configured.map_err(git_error),
    }
}

fn restore_file(
    repo: &Repository,
    raw: &[u8],
    before: Option<&Entry>,
    state: Option<Entry>,
) -> Result<(), Error> {
    let relative = Path::new(OsStr::from_bytes(raw));
    let failed = |error| io_error(relative, error);
    let target = recovery_path(repo, &encode(raw))?;
    let present = present(repo, raw, u64::MAX)?;
    if present.as_ref().map(|(_, entry)| *entry) != state {
        return Err(unsavable(CHANGED_SINCE));
    }
    let Some((oid, mode)) = before else {
        fs::remove_file(&target).map_err(failed)?;
        return remove_empty_parents(workdir(repo)?, relative);
    };
    let blob = repo.find_blob(*oid).map_err(git_error)?;
    let standing = match &present {
        None => Standing::Nothing,
        Some((content, (_, present_mode))) if ![*present_mode, *mode].contains(&LINK_MODE) => {
            Standing::Holding(content)
        }
        Some(_) => Standing::Anything,
    };
    let replaced = replace(&target, blob.content(), *mode, standing, Durability::Synced);
    match replaced.map_err(failed)? {
        true => Ok(()),
        false => Err(unsavable(CHANGED_SINCE)),
    }
}

fn checks_in_as(repo: &Repository, relative: &Path, after: Option<&Entry>) -> Result<bool, Error> {
    let Some((oid, _)) = after.filter(|(_, mode)| *mode != LINK_MODE) else {
        return Ok(false);
    };
    has_content(repo, relative, *oid)
}

pub(crate) fn has_content(repo: &Repository, relative: &Path, oid: Oid) -> Result<bool, Error> {
    let content = match fs::read(workdir(repo)?.join(relative)) {
        Ok(content) => content,
        Err(error) if is_absent(&error) || error.kind() == io::ErrorKind::IsADirectory => {
            return Ok(false);
        }
        Err(error) => return Err(io_error(relative, error)),
    };
    with_clean_filters(repo, GitEnvironmentPolicy::ScrubInherited, || {
        repo.filter_to_odb(relative, &content)
            .and_then(|stored| {
                Oid::hash_object_ext(ObjectType::Blob, &stored, repo.object_format())
            })
            .map(|stored| stored == oid)
            .map_err(git_error)
    })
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
    let (mut index, lock) = crate::open_change::IndexLock::take(repo, OPERATION)?;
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
    commit_index(repo, GitEnvironmentPolicy::ScrubInherited, lock)?;
    Ok(unstaged)
}

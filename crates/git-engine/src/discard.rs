use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::build::CheckoutBuilder;
use git2::{
    ErrorCode, FileMode, Index, IndexEntry, IndexTime, Oid, Reference, Repository, Signature, Tree,
};
use shared_errors::{DiscardRejection, Error};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardNotSavedReason, DiscardOperation,
    DiscardRestoreOutcome, DiscardRestoreStatus, DiscardSummary,
};

use crate::conflicts::conflict_paths;
use crate::git_environment::GitEnvironmentPolicy;
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::validation::{
    is_absent, is_canonical_oid_hex, validated_index_entry_path, validated_path,
};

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

const BEFORE: &str = "before";
const AFTER: &str = "after";
const INDEX_BEFORE: &str = "index-before";
const INDEX_AFTER: &str = "index-after";

pub(crate) const GITLINK_MODE: u32 = 0o160_000;

const NO_WORKDIR: &str = "repository has no working directory";
const MALFORMED_METADATA: &str = "discard entry metadata could not be parsed";
const MISSING_TREES: &str = "discard entry is missing its before tree";

const SAVE_TOO_MANY_PATHS: &str = "too many paths changed to save a backup first";
const SAVE_TOO_LARGE: &str = "the change is too large to save a backup first";
const SAVE_FAILED: &str = "the backup could not be written";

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

fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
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
    crate::path_identity::encode(repo.path().as_os_str().as_bytes())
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

fn encode_paths(paths: &BTreeSet<Vec<u8>>) -> Vec<String> {
    paths.iter().map(|path| crate::path_identity::encode(path)).collect()
}

fn workdir_snapshot_tree(repo_path: &str, paths: &[Vec<u8>]) -> Result<(Oid, Vec<Vec<u8>>), Error> {
    let scratch = open_repository(repo_path)?;
    let workdir = scratch
        .workdir()
        .ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?
        .to_path_buf();
    let mut index = scratch.index().map_err(git_error)?;
    index.clear().map_err(git_error)?;
    let mut unsaved = Vec::new();
    let mut candidates: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for raw in paths {
        let encoded = crate::path_identity::encode(raw);
        let relative = match validated_index_entry_path(&scratch, &encoded)
            .and_then(|_| validated_path(&encoded))
        {
            Ok(relative) => relative,
            Err(_) => {
                unsaved.push(raw.clone());
                continue;
            }
        };
        let absolute = workdir.join(&relative);
        let metadata = match std::fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => continue,
            Err(_) => {
                unsaved.push(raw.clone());
                continue;
            }
        };
        let savable = metadata.is_file() || metadata.file_type().is_symlink();
        if !savable || metadata.len() > DISCARD_MAX_FILE_BYTES {
            unsaved.push(raw.clone());
            continue;
        }
        candidates.push((relative, raw.clone()));
    }
    for (relative, raw) in &candidates {
        if index.add_path(relative).is_err() {
            unsaved.push(raw.clone());
        }
    }
    let oid = index.write_tree_to(&scratch).map_err(git_error)?;
    Ok((oid, unsaved))
}

fn index_snapshot_tree(
    repo: &Repository,
    live_index: &Index,
    paths: &[Vec<u8>],
) -> Result<(Oid, Vec<Vec<u8>>), Error> {
    let mut scratch = Index::new().map_err(git_error)?;
    let mut unsaved = Vec::new();
    for raw in paths {
        let relative = Path::new(OsStr::from_bytes(raw));
        let Some(entry) = live_index.get_path(relative, 0) else { continue };
        if entry.mode == GITLINK_MODE {
            unsaved.push(raw.clone());
            continue;
        }
        let fits = blob_size(repo, entry.id).is_ok_and(|size| size <= DISCARD_MAX_FILE_BYTES);
        if !fits || scratch.add(&entry).is_err() {
            unsaved.push(raw.clone());
        }
    }
    let oid = scratch.write_tree_to(repo).map_err(git_error)?;
    Ok((oid, unsaved))
}

fn blob_size(repo: &Repository, oid: Oid) -> Result<u64, Error> {
    let (size, _) = repo.odb().and_then(|odb| odb.read_header(oid)).map_err(git_error)?;
    Ok(size as u64)
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    workdir: Oid,
    index: Option<Oid>,
}

fn capture_snapshot(
    repo_path: &str,
    repo: &Repository,
    workdir_paths: &[Vec<u8>],
    staged_paths: &[Vec<u8>],
    unsaved: &mut BTreeSet<Vec<u8>>,
) -> Result<Snapshot, Error> {
    let (workdir, large) = workdir_snapshot_tree(repo_path, workdir_paths)?;
    unsaved.extend(large);
    let index = staged_snapshot(repo, staged_paths, unsaved)?;
    Ok(Snapshot { workdir, index })
}

fn without_unsaved(paths: &[Vec<u8>], unsaved: &BTreeSet<Vec<u8>>) -> Vec<Vec<u8>> {
    paths.iter().filter(|path| !unsaved.contains(*path)).cloned().collect()
}

fn save_rejected_reason(reason: DiscardNotSavedReason) -> &'static str {
    match reason {
        DiscardNotSavedReason::TooManyPaths => SAVE_TOO_MANY_PATHS,
        DiscardNotSavedReason::TooLarge => SAVE_TOO_LARGE,
        DiscardNotSavedReason::Failed => SAVE_FAILED,
    }
}

pub(crate) fn cannot_save<T>(
    reason: DiscardNotSavedReason,
    unsaved_paths: Vec<String>,
    confirm_without_backup: bool,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, DiscardCaptureOutcome), Error> {
    if !confirm_without_backup {
        return Err(rejected(DiscardRejection::SaveRequired {
            reason: save_rejected_reason(reason).to_owned(),
        }));
    }
    let value = run()?;
    Ok((
        value,
        DiscardCaptureOutcome { unsaved_paths, not_saved: Some(reason), ..Default::default() },
    ))
}

fn before_fits(repo: &Repository, before: &Snapshot) -> Result<bool, Error> {
    let workdir = repo.find_tree(before.workdir).map_err(git_error)?;
    let index = match before.index {
        Some(oid) => Some(repo.find_tree(oid).map_err(git_error)?),
        None => None,
    };
    let trees = [Some(&workdir), index.as_ref()];
    Ok(unique_blob_bytes(repo, trees.into_iter().flatten())? <= DISCARD_MAX_REPO_BYTES)
}

pub(crate) struct DiscardRequest {
    pub operation: DiscardOperation,
    pub workdir_paths: Vec<Vec<u8>>,
    pub staged_paths: Vec<Vec<u8>>,
    pub environment: GitEnvironmentPolicy,
    pub confirm_without_backup: bool,
}

struct SavedEntry {
    id: String,
    operation: DiscardOperation,
    created_at: i64,
    before: Snapshot,
    unsaved_paths: Vec<String>,
}

fn save_before(
    repo_path: &str,
    repo: &Repository,
    request: &DiscardRequest,
    unsaved: &mut BTreeSet<Vec<u8>>,
) -> Result<SavedEntry, DiscardNotSavedReason> {
    let failed = |_: Error| DiscardNotSavedReason::Failed;
    let before =
        capture_snapshot(repo_path, repo, &request.workdir_paths, &request.staged_paths, unsaved)
            .map_err(failed)?;
    if !before_fits(repo, &before).map_err(failed)? {
        return Err(DiscardNotSavedReason::TooLarge);
    }
    let mut entry = SavedEntry {
        id: String::new(),
        operation: request.operation,
        created_at: unix_now().map_err(failed)?,
        before,
        unsaved_paths: encode_paths(unsaved),
    };
    let commit = commit_entry(repo, &entry, None).map_err(failed)?;
    entry.id = commit.to_string();
    publish_entry(repo, &entry.id, commit).map_err(failed)?;
    Ok(entry)
}

// NGG-4365: "before" is saved under a private ref before the action runs.
pub(crate) fn capture_around<T>(
    repo_path: &str,
    repo: &Repository,
    request: DiscardRequest,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, DiscardCaptureOutcome), Error> {
    let total = request.workdir_paths.len() + request.staged_paths.len();
    if total == 0 {
        return Ok((run()?, DiscardCaptureOutcome::default()));
    }
    let confirmed = request.confirm_without_backup;
    if total > DISCARD_MAX_PATHS {
        return cannot_save(DiscardNotSavedReason::TooManyPaths, Vec::new(), confirmed, run);
    }
    let mut unsaved = BTreeSet::new();
    let entry = match save_before(repo_path, repo, &request, &mut unsaved) {
        Ok(entry) => entry,
        Err(reason) => return cannot_save(reason, encode_paths(&unsaved), confirmed, run),
    };
    let value = run()?;
    let workdir_paths = without_unsaved(&request.workdir_paths, &unsaved);
    let staged_paths = without_unsaved(&request.staged_paths, &unsaved);
    let after =
        capture_snapshot(repo_path, repo, &workdir_paths, &staged_paths, &mut BTreeSet::new());
    Ok((value, finish_entry(repo, entry, after, request.environment)))
}

fn staged_snapshot(
    repo: &Repository,
    staged_paths: &[Vec<u8>],
    unsaved: &mut BTreeSet<Vec<u8>>,
) -> Result<Option<Oid>, Error> {
    if staged_paths.is_empty() {
        return Ok(None);
    }
    let live_index = repo.index().map_err(git_error)?;
    let (oid, more_unsaved) = index_snapshot_tree(repo, &live_index, staged_paths)?;
    unsaved.extend(more_unsaved);
    Ok(Some(oid))
}

fn unique_blob_bytes<'tree, 'repo: 'tree>(
    repo: &Repository,
    trees: impl Iterator<Item = &'tree Tree<'repo>>,
) -> Result<u64, Error> {
    let mut oids = BTreeSet::new();
    for tree in trees {
        oids.extend(tree_blobs(tree)?.into_iter().map(|(_, oid)| oid));
    }
    let mut bytes = 0u64;
    for oid in oids {
        bytes = bytes.saturating_add(blob_size(repo, oid)?);
    }
    Ok(bytes)
}

fn build_entry_tree(
    repo: &Repository,
    before: &Snapshot,
    after: Option<&Snapshot>,
) -> Result<Oid, Error> {
    let mut builder = repo.treebuilder(None).map_err(git_error)?;
    let tree_mode = i32::from(FileMode::Tree);
    builder.insert(BEFORE, before.workdir, tree_mode).map_err(git_error)?;
    if let Some(oid) = before.index {
        builder.insert(INDEX_BEFORE, oid, tree_mode).map_err(git_error)?;
    }
    if let Some(after) = after {
        builder.insert(AFTER, after.workdir, tree_mode).map_err(git_error)?;
        if let Some(oid) = after.index {
            builder.insert(INDEX_AFTER, oid, tree_mode).map_err(git_error)?;
        }
    }
    builder.write().map_err(git_error)
}

fn commit_entry(
    repo: &Repository,
    entry: &SavedEntry,
    after: Option<&Snapshot>,
) -> Result<Oid, Error> {
    let tree_oid = build_entry_tree(repo, &entry.before, after)?;
    let tree = repo.find_tree(tree_oid).map_err(git_error)?;
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).map_err(git_error)?;
    let message = DiscardMessage {
        version: DISCARD_MESSAGE_VERSION,
        operation: entry.operation,
        created_at: entry.created_at,
        worktree: worktree_identity(repo),
        unsaved_paths: entry.unsaved_paths.clone(),
    };
    let message = serde_json::to_string(&message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    repo.commit(None, &signature, &signature, &message, &tree, &[]).map_err(git_error)
}

fn publish_entry(repo: &Repository, id: &str, commit: Oid) -> Result<(), Error> {
    repo.reference(&discard_ref_name(id), commit, true, "discard entry")
        .map(|_| ())
        .map_err(git_error)
}

fn remove_entry(
    repo: &Repository,
    id: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let reference = find_entry_ref(repo, id)?;
    crate::ref_transaction::delete_reference(repo, &reference, environment)
}

fn warning(result: Result<(), Error>) -> Option<String> {
    result.err().map(|error| error.to_string())
}

fn finish_entry(
    repo: &Repository,
    entry: SavedEntry,
    after: Result<Snapshot, Error>,
    environment: GitEnvironmentPolicy,
) -> DiscardCaptureOutcome {
    let completed = match after {
        Ok(after) if after == entry.before => {
            return DiscardCaptureOutcome {
                cleanup_warning: warning(remove_entry(repo, &entry.id, environment)),
                unsaved_paths: entry.unsaved_paths,
                ..Default::default()
            };
        }
        Ok(after) => commit_entry(repo, &entry, Some(&after))
            .and_then(|commit| publish_entry(repo, &entry.id, commit)),
        Err(error) => Err(error),
    };
    DiscardCaptureOutcome {
        discard_id: Some(entry.id),
        unsaved_paths: entry.unsaved_paths,
        not_saved: None,
        cleanup_warning: warning(completed.and_then(|_| cleanup_expired(repo, environment))),
    }
}

struct DiscardEntry<'repo> {
    id: String,
    message: DiscardMessage,
    before_workdir: Tree<'repo>,
    after_workdir: Option<Tree<'repo>>,
    before_index: Option<Tree<'repo>>,
    after_index: Option<Tree<'repo>>,
}

fn named_subtree<'repo>(
    repo: &'repo Repository,
    tree: &Tree<'_>,
    name: &str,
    id: &str,
) -> Result<Option<Tree<'repo>>, Error> {
    match tree.get_name(name) {
        Some(entry) => {
            Ok(Some(repo.find_tree(entry.id()).map_err(|error| corrupt_git(id, error))?))
        }
        None => Ok(None),
    }
}

fn required_subtree<'repo>(
    repo: &'repo Repository,
    tree: &Tree<'_>,
    name: &str,
    id: &str,
) -> Result<Tree<'repo>, Error> {
    named_subtree(repo, tree, name, id)?.ok_or_else(|| corrupt(id, MISSING_TREES))
}

fn entry_id(reference: &Reference<'_>) -> Result<String, Error> {
    let name = reference.name().map_err(git_error)?;
    match name.strip_prefix(DISCARD_REF_PREFIX) {
        Some(id) => Ok(id.to_owned()),
        None => Err(corrupt(name, MALFORMED_METADATA)),
    }
}

fn read_entry<'repo>(
    repo: &'repo Repository,
    reference: &Reference<'repo>,
) -> Result<DiscardEntry<'repo>, Error> {
    let id = entry_id(reference)?;
    let commit = reference.peel_to_commit().map_err(|error| corrupt_git(&id, error))?;
    if commit.parent_count() != 0 {
        return Err(corrupt(&id, MALFORMED_METADATA));
    }
    let message_text = commit.message().map_err(|_| corrupt(&id, MALFORMED_METADATA))?;
    let message: DiscardMessage =
        serde_json::from_str(message_text).map_err(|_| corrupt(&id, MALFORMED_METADATA))?;
    if message.version != DISCARD_MESSAGE_VERSION {
        return Err(corrupt(&id, MALFORMED_METADATA));
    }
    let tree = commit.tree().map_err(|error| corrupt_git(&id, error))?;
    let before_workdir = required_subtree(repo, &tree, BEFORE, &id)?;
    let after_workdir = named_subtree(repo, &tree, AFTER, &id)?;
    let before_index = named_subtree(repo, &tree, INDEX_BEFORE, &id)?;
    let after_index = named_subtree(repo, &tree, INDEX_AFTER, &id)?;
    Ok(DiscardEntry { id, message, before_workdir, after_workdir, before_index, after_index })
}

fn tree_blobs(tree: &Tree<'_>) -> Result<Vec<(Vec<u8>, Oid)>, Error> {
    let mut entries = Vec::new();
    tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
        if entry.kind() == Some(git2::ObjectType::Blob) {
            let mut path = root.as_bytes().to_vec();
            path.extend_from_slice(entry.name_bytes());
            entries.push((path, entry.id()));
        }
        0
    })
    .map_err(git_error)?;
    Ok(entries)
}

fn blob_paths<'tree, 'repo: 'tree>(
    trees: impl Iterator<Item = &'tree Tree<'repo>>,
) -> Result<Vec<Vec<u8>>, Error> {
    let mut paths = BTreeSet::new();
    for tree in trees {
        paths.extend(tree_blobs(tree)?.into_iter().map(|(path, _)| path));
    }
    Ok(paths.into_iter().collect())
}

fn entry_trees<'entry, 'repo>(
    entry: &'entry DiscardEntry<'repo>,
) -> [Option<&'entry Tree<'repo>>; 4] {
    [
        Some(&entry.before_workdir),
        entry.after_workdir.as_ref(),
        entry.before_index.as_ref(),
        entry.after_index.as_ref(),
    ]
}

fn entry_blob_oids(entry: &DiscardEntry<'_>) -> Result<BTreeSet<Oid>, Error> {
    let mut oids = BTreeSet::new();
    for tree in entry_trees(entry).into_iter().flatten() {
        oids.extend(tree_blobs(tree)?.into_iter().map(|(_, oid)| oid));
    }
    Ok(oids)
}

fn entry_paths_and_bytes(
    repo: &Repository,
    entry: &DiscardEntry<'_>,
) -> Result<(Vec<String>, u64), Error> {
    let trees = entry_trees(entry);
    let mut paths = BTreeSet::new();
    for tree in trees.into_iter().flatten() {
        paths.extend(
            tree_blobs(tree)?.into_iter().map(|(path, _)| crate::path_identity::encode(&path)),
        );
    }
    let bytes = unique_blob_bytes(repo, trees.into_iter().flatten())?;
    Ok((paths.into_iter().collect(), bytes))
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

fn ensure_same_worktree(repo: &Repository, entry: &DiscardEntry<'_>) -> Result<(), Error> {
    if entry.message.worktree == worktree_identity(repo) {
        Ok(())
    } else {
        Err(rejected(DiscardRejection::ForeignWorktree { id: entry.id.clone() }))
    }
}

pub fn list_discards(repo_path: &str) -> Result<DiscardListing, Error> {
    let repo = open_repository(repo_path)?;
    let identity = worktree_identity(&repo);
    let mut summaries = Vec::new();
    let mut unreadable = Vec::new();
    let mut used = 0u64;
    for reference in discard_refs(&repo)? {
        let Ok(entry) = read_entry(&repo, &reference) else {
            unreadable.push(entry_id(&reference)?);
            continue;
        };
        let Ok((paths, bytes)) = entry_paths_and_bytes(&repo, &entry) else {
            unreadable.push(entry_id(&reference)?);
            continue;
        };
        used = used.saturating_add(bytes);
        if entry.message.worktree == identity {
            summaries.push(DiscardSummary {
                id: entry.id.clone(),
                operation: entry.message.operation,
                created_at: entry.message.created_at,
                paths,
                byte_size: bytes,
            });
        }
    }
    summaries.sort_by_key(|summary| std::cmp::Reverse(summary.created_at));
    Ok(DiscardListing {
        entries: summaries,
        budget_bytes_used: used,
        budget_bytes_max: DISCARD_MAX_REPO_BYTES,
        retention_days: DISCARD_RETENTION_DAYS,
        unreadable_entries: unreadable,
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

fn cleanup_expired(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let now = unix_now()?;
    let mut entries: Vec<(Reference<'_>, i64, BTreeSet<Oid>)> = Vec::new();
    for reference in discard_refs(repo)? {
        let Ok(entry) = read_entry(repo, &reference) else { continue };
        let Ok(oids) = entry_blob_oids(&entry) else { continue };
        entries.push((reference, entry.message.created_at.min(now), oids));
    }
    for reference in expired_entries(repo, entries, now)? {
        let name = reference.name().map_err(git_error)?.to_owned();
        match repo.find_reference(&name) {
            Ok(_) => crate::ref_transaction::delete_reference(repo, &reference, environment)?,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_error(error)),
        }
    }
    Ok(())
}

// NGG-4365: oldest evicted first; a blob shared by entries counts once.
fn expired_entries<'repo>(
    repo: &Repository,
    entries: Vec<(Reference<'repo>, i64, BTreeSet<Oid>)>,
    now: i64,
) -> Result<Vec<Reference<'repo>>, Error> {
    let mut entries = entries;
    entries.sort_by_key(|(_, created_at, _)| *created_at);
    let mut expired = Vec::new();
    let mut survivors: Vec<(Reference<'repo>, BTreeSet<Oid>)> = Vec::new();
    for (handle, created_at, oids) in entries {
        if now.saturating_sub(created_at) > DISCARD_RETENTION_SECONDS {
            expired.push(handle);
        } else {
            survivors.push((handle, oids));
        }
    }
    let mut owners: BTreeMap<Oid, usize> = BTreeMap::new();
    for (_, oids) in &survivors {
        for oid in oids {
            *owners.entry(*oid).or_insert(0) += 1;
        }
    }
    let mut used = 0u64;
    for oid in owners.keys() {
        used = used.saturating_add(blob_size(repo, *oid)?);
    }
    for (handle, oids) in survivors {
        if used <= DISCARD_MAX_REPO_BYTES {
            break;
        }
        for oid in &oids {
            if let Some(count) = owners.get_mut(oid) {
                *count -= 1;
                if *count == 0 {
                    used = used.saturating_sub(blob_size(repo, *oid)?);
                    owners.remove(oid);
                }
            }
        }
        expired.push(handle);
    }
    Ok(expired)
}

fn tree_entry_value(tree: &Tree<'_>, relative: &Path) -> Option<(Oid, u32)> {
    tree.get_path(relative).ok().map(|entry| (entry.id(), entry.filemode() as u32))
}

fn checkout_paths(
    repo: &Repository,
    workdir_root: &Path,
    writes: &[(PathBuf, Option<(Oid, u32)>)],
) -> Result<(), Error> {
    let mut content = Vec::new();
    for (relative, value) in writes {
        match value {
            Some((oid, mode)) => {
                content.push(index_entry(relative.as_os_str().as_bytes().to_vec(), *oid, *mode));
            }
            None => match std::fs::remove_file(workdir_root.join(relative)) {
                Ok(()) => {}
                Err(error) if is_absent(&error) => {}
                Err(error) => return Err(io_error(error)),
            },
        }
    }
    if content.is_empty() {
        return Ok(());
    }
    let mut scratch_index = Index::new().map_err(git_error)?;
    for entry in &content {
        scratch_index.add(entry).map_err(git_error)?;
    }
    let mut checkout = CheckoutBuilder::new();
    checkout.force().update_index(false).disable_pathspec_match(true);
    for entry in &content {
        checkout.path(entry.path.as_slice()).map_err(git_error)?;
    }
    repo.checkout_index(Some(&mut scratch_index), Some(&mut checkout)).map_err(git_error)
}

fn conflicted_outcome(id: &str, conflicted: Vec<String>) -> DiscardRestoreOutcome {
    DiscardRestoreOutcome {
        id: id.to_owned(),
        status: DiscardRestoreStatus::Conflicted,
        restored_paths: Vec::new(),
        conflicted_paths: conflicted,
        unstaged_paths: Vec::new(),
        not_restored_paths: Vec::new(),
    }
}

pub fn restore_discard(repo_path: &str, id: &str) -> Result<DiscardRestoreOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo)? {
        return Err(rejected(DiscardRejection::OperationInProgress));
    }
    let reference = find_entry_ref(&repo, id)?;
    let entry = read_entry(&repo, &reference)?;
    ensure_same_worktree(&repo, &entry)?;

    let unsaved_at_capture: BTreeSet<Vec<u8>> = entry
        .message
        .unsaved_paths
        .iter()
        .map(|path| crate::path_identity::decode(path))
        .collect::<Result<_, _>>()?;

    let mut workdir_trees: Vec<&Tree<'_>> = vec![&entry.before_workdir];
    workdir_trees.extend(entry.after_workdir.as_ref());
    let all_workdir_paths = blob_paths(workdir_trees.into_iter())?;
    let staged_trees = [entry.before_index.as_ref(), entry.after_index.as_ref()];
    let all_staged_paths = blob_paths(staged_trees.into_iter().flatten())?;
    for raw in all_workdir_paths.iter().chain(all_staged_paths.iter()) {
        validated_index_entry_path(&repo, &crate::path_identity::encode(raw))?;
    }

    let mut not_restored: BTreeSet<String> =
        unsaved_at_capture.iter().map(|raw| crate::path_identity::encode(raw)).collect();
    let workdir_paths = without_unsaved(&all_workdir_paths, &unsaved_at_capture);
    let staged_paths = without_unsaved(&all_staged_paths, &unsaved_at_capture);

    let (present_oid, present_unreadable) = workdir_snapshot_tree(repo_path, &workdir_paths)?;
    let present_unreadable: BTreeSet<Vec<u8>> = present_unreadable.into_iter().collect();
    for raw in &present_unreadable {
        not_restored.insert(crate::path_identity::encode(raw));
    }
    let eligible_workdir_paths = without_unsaved(&workdir_paths, &present_unreadable);
    let present_tree = repo.find_tree(present_oid).map_err(git_error)?;

    let Some(after_workdir) = entry.after_workdir.as_ref() else {
        let mut conflicted: Vec<String> = Vec::new();
        for raw in &eligible_workdir_paths {
            let relative = validated_path(&crate::path_identity::encode(raw))?;
            if tree_entry_value(&present_tree, &relative)
                != tree_entry_value(&entry.before_workdir, &relative)
            {
                conflicted.push(crate::path_identity::encode(raw));
            }
        }
        if !conflicted.is_empty() {
            return Ok(conflicted_outcome(id, conflicted));
        }
        let unstaged = restore_staged_entries(&repo, &entry, &staged_paths)?;
        return Ok(DiscardRestoreOutcome {
            id: id.to_owned(),
            status: DiscardRestoreStatus::Applied,
            restored_paths: Vec::new(),
            conflicted_paths: Vec::new(),
            unstaged_paths: unstaged,
            not_restored_paths: not_restored.into_iter().collect(),
        });
    };

    let merged = repo
        .merge_trees(after_workdir, &present_tree, &entry.before_workdir, None)
        .map_err(git_error)?;
    if merged.has_conflicts() {
        let conflicted: Vec<String> = conflict_paths(OPERATION, &merged)?
            .into_iter()
            .filter(|path| !not_restored.contains(path))
            .collect();
        if !conflicted.is_empty() {
            return Ok(conflicted_outcome(id, conflicted));
        }
    }

    let mut write_paths: Vec<Vec<u8>> = Vec::new();
    let mut writes: Vec<(PathBuf, Option<(Oid, u32)>)> = Vec::new();
    for raw in &eligible_workdir_paths {
        let relative = validated_path(&crate::path_identity::encode(raw))?;
        let merged_value = merged.get_path(&relative, 0).map(|entry| (entry.id, entry.mode));
        let present_value = tree_entry_value(&present_tree, &relative);
        if merged_value != present_value {
            write_paths.push(raw.clone());
            writes.push((relative, merged_value));
        }
    }

    let (recheck_oid, recheck_unreadable) = workdir_snapshot_tree(repo_path, &write_paths)?;
    if !recheck_unreadable.is_empty() {
        let raced: Vec<String> =
            recheck_unreadable.iter().map(|path| crate::path_identity::encode(path)).collect();
        return Ok(conflicted_outcome(id, raced));
    }
    let recheck_tree = repo.find_tree(recheck_oid).map_err(git_error)?;
    let mut raced = BTreeSet::new();
    for raw in &write_paths {
        let relative = validated_path(&crate::path_identity::encode(raw))?;
        if tree_entry_value(&present_tree, &relative) != tree_entry_value(&recheck_tree, &relative)
        {
            raced.insert(crate::path_identity::encode(raw));
        }
    }
    if !raced.is_empty() {
        return Ok(conflicted_outcome(id, raced.into_iter().collect()));
    }

    let workdir_root =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;
    checkout_paths(&repo, workdir_root, &writes)?;

    let unstaged = restore_staged_entries(&repo, &entry, &staged_paths)?;

    Ok(DiscardRestoreOutcome {
        id: id.to_owned(),
        status: DiscardRestoreStatus::Applied,
        restored_paths: write_paths.iter().map(|path| crate::path_identity::encode(path)).collect(),
        conflicted_paths: Vec::new(),
        unstaged_paths: unstaged,
        not_restored_paths: not_restored.into_iter().collect(),
    })
}

fn restore_staged_entries(
    repo: &Repository,
    entry: &DiscardEntry<'_>,
    staged_paths: &[Vec<u8>],
) -> Result<Vec<String>, Error> {
    let Some(before_index) = &entry.before_index else {
        return Ok(Vec::new());
    };
    let Some(after_index) = &entry.after_index else {
        return Ok(staged_paths.iter().map(|raw| crate::path_identity::encode(raw)).collect());
    };
    let mut unstaged = Vec::new();
    let mut live_index = repo.index().map_err(git_error)?;
    live_index.read(true).map_err(git_error)?;
    for raw in staged_paths {
        let relative = validated_path(&crate::path_identity::encode(raw))?;
        let current = live_index.get_path(&relative, 0).map(|entry| (entry.id, entry.mode));
        if current != tree_entry_value(after_index, &relative) {
            unstaged.push(crate::path_identity::encode(raw));
            continue;
        }
        match tree_entry_value(before_index, &relative) {
            Some((oid, mode)) => {
                live_index.add(&index_entry(raw.clone(), oid, mode)).map_err(git_error)?;
            }
            None => match live_index.remove_path(&relative) {
                Ok(()) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_error(error)),
            },
        }
    }
    live_index.write().map_err(git_error)?;
    Ok(unstaged)
}

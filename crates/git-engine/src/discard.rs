use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use git2::build::CheckoutBuilder;
use git2::{ErrorCode, Index, IndexEntry, IndexTime, Oid, Reference, Repository, Signature, Tree};
use shared_errors::{DiscardRejection, Error};
use shared_types::{
    DiscardCaptureOutcome, DiscardListing, DiscardOperation, DiscardRestoreOutcome,
    DiscardRestoreStatus, DiscardSummary,
};

use crate::git_environment::GitEnvironmentPolicy;
use crate::ref_ledger;
use crate::repository::{git_err, open_repository};

pub const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";
pub const DISCARD_MAX_REPO_BYTES: u64 = 500 * 1024 * 1024;
pub const DISCARD_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const DISCARD_RETENTION_SECONDS: i64 = 14 * 24 * 60 * 60;
const DISCARD_RETENTION_DAYS: u32 = 14;
const MAX_DISCARD_ENTRIES: usize = 2_000;

const OPERATION: &str = "discard";
const SIGNATURE_NAME: &str = "gitvane";
const SIGNATURE_EMAIL: &str = "gitvane@localhost";
const BASE_MESSAGE: &str = "base";
const INDEX_MESSAGE: &str = "index";
const UNTRACKED_MESSAGE: &str = "untracked";
const DISCARD_FORMAT_LINE: &str = "discard-format: 1";
const OPERATION_PREFIX: &str = "operation: ";
const WORKTREE_PREFIX: &str = "worktree: ";

pub(crate) const GITLINK_MODE: u32 = 0o160_000;
const SYMLINK_MODE: u32 = 0o120_000;
const EXECUTABLE_MODE: u32 = 0o100_755;
const REGULAR_MODE: u32 = 0o100_644;

const NO_WORKDIR: &str = "repository has no working directory";
const NOT_UTF8_WORKTREE: &str = "repository git directory path is not valid UTF-8";
const MALFORMED_METADATA: &str = "discard entry metadata could not be parsed";
const MISSING_PARENTS: &str = "discard entry is missing its base or index parent";

pub(crate) struct PathContent {
    pub path: Vec<u8>,
    pub content: Option<(Oid, u32)>,
}

pub(crate) enum DiskContent {
    Missing,
    Oversized,
    Present(Oid, u32),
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
    rejected(DiscardRejection::CorruptEntry { id: id.to_owned(), detail: error.to_string() })
}

#[cfg(unix)]
pub(crate) fn disk_mode(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    if metadata.file_type().is_symlink() {
        return SYMLINK_MODE;
    }
    if metadata.permissions().mode() & 0o111 != 0 { EXECUTABLE_MODE } else { REGULAR_MODE }
}

#[cfg(not(unix))]
pub(crate) fn disk_mode(_metadata: &std::fs::Metadata) -> u32 {
    REGULAR_MODE
}

pub(crate) fn disk_content(repo: &Repository, absolute: &Path) -> Result<DiskContent, Error> {
    let metadata = match std::fs::symlink_metadata(absolute) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(DiskContent::Missing);
        }
        Err(error) => return Err(io_error(error)),
    };
    if !metadata.is_file() && !metadata.file_type().is_symlink() {
        return Ok(DiskContent::Missing);
    }
    if metadata.len() > DISCARD_MAX_FILE_BYTES {
        return Ok(DiskContent::Oversized);
    }
    let mode = disk_mode(&metadata);
    let oid = repo.blob_path(absolute).map_err(git_error)?;
    Ok(DiskContent::Present(oid, mode))
}

pub(crate) fn index_content(repo: &Repository, entry: &IndexEntry) -> Result<DiskContent, Error> {
    if entry.mode == GITLINK_MODE {
        return Ok(DiskContent::Missing);
    }
    let (size, _) = repo.odb().and_then(|odb| odb.read_header(entry.id)).map_err(git_error)?;
    if size as u64 > DISCARD_MAX_FILE_BYTES {
        return Ok(DiskContent::Oversized);
    }
    Ok(DiskContent::Present(entry.id, entry.mode))
}

fn unix_now() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

fn worktree_identity(repo: &Repository) -> Result<String, Error> {
    repo.path()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: NOT_UTF8_WORKTREE.to_owned() })
}

fn operation_token(operation: DiscardOperation) -> &'static str {
    match operation {
        DiscardOperation::Paths => "paths",
        DiscardOperation::Hunk => "hunk",
        DiscardOperation::ResetHard => "reset-hard",
    }
}

fn parse_operation(token: &str) -> Option<DiscardOperation> {
    match token {
        "paths" => Some(DiscardOperation::Paths),
        "hunk" => Some(DiscardOperation::Hunk),
        "reset-hard" => Some(DiscardOperation::ResetHard),
        _ => None,
    }
}

fn parse_message(message: &str) -> Option<(DiscardOperation, String)> {
    let mut lines = message.lines();
    if lines.next()? != DISCARD_FORMAT_LINE {
        return None;
    }
    let operation = parse_operation(lines.next()?.strip_prefix(OPERATION_PREFIX)?)?;
    let worktree = lines.next()?.strip_prefix(WORKTREE_PREFIX)?.to_owned();
    if lines.next().is_some() {
        return None;
    }
    Some((operation, worktree))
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

fn apply_overrides(index: &mut Index, overrides: &[PathContent]) -> Result<(), Error> {
    for change in overrides {
        match change.content {
            Some((oid, mode)) => {
                index.add(&index_entry(change.path.clone(), oid, mode)).map_err(git_error)?;
            }
            None => match index.remove_path(Path::new(OsStr::from_bytes(&change.path))) {
                Ok(()) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_error(error)),
            },
        }
    }
    Ok(())
}

fn overlay_tree(
    repo: &Repository,
    base: &Tree<'_>,
    overrides: &[PathContent],
) -> Result<Oid, Error> {
    if overrides.is_empty() {
        return Ok(base.id());
    }
    let mut scratch = Index::new().map_err(git_error)?;
    scratch.read_tree(base).map_err(git_error)?;
    apply_overrides(&mut scratch, overrides)?;
    scratch.write_tree_to(repo).map_err(git_error)
}

fn sparse_tree(repo: &Repository, overrides: &[PathContent]) -> Result<Option<Oid>, Error> {
    if overrides.is_empty() {
        return Ok(None);
    }
    let mut scratch = Index::new().map_err(git_error)?;
    apply_overrides(&mut scratch, overrides)?;
    Ok(Some(scratch.write_tree_to(repo).map_err(git_error)?))
}

// see NGG-4365: builds the tree a single-file discard (a hunk or line
// discard) is about to leave behind, so capture_discard can treat it the
// same as every other operation: an ancestor tree plus per-path overrides.
pub(crate) fn overlay_live_index_tree(
    repo: &Repository,
    overrides: &[PathContent],
) -> Result<Oid, Error> {
    let mut live = repo.index().map_err(git_error)?;
    let base_oid = live.write_tree_to(repo).map_err(git_error)?;
    let base_tree = repo.find_tree(base_oid).map_err(git_error)?;
    overlay_tree(repo, &base_tree, overrides)
}

struct TreeChange {
    path: String,
    old: Option<(Oid, u32)>,
    new: Option<(Oid, u32)>,
}

fn tree_diff_changes(
    repo: &Repository,
    old: &Tree<'_>,
    new: &Tree<'_>,
) -> Result<Vec<TreeChange>, Error> {
    let diff = repo.diff_tree_to_tree(Some(old), Some(new), None).map_err(git_error)?;
    let mut changes = Vec::new();
    for delta in diff.deltas() {
        let raw =
            delta.new_file().path_bytes().or_else(|| delta.old_file().path_bytes()).ok_or_else(
                || Error::Git {
                    operation: OPERATION,
                    detail: "diff delta missing a path".to_owned(),
                },
            )?;
        let path = crate::path_identity::encode(raw);
        let old_side = delta
            .old_file()
            .exists()
            .then(|| (delta.old_file().id(), delta.old_file().mode() as u32));
        let new_side = delta
            .new_file()
            .exists()
            .then(|| (delta.new_file().id(), delta.new_file().mode() as u32));
        changes.push(TreeChange { path, old: old_side, new: new_side });
    }
    Ok(changes)
}

struct TreeBlob {
    path: String,
    oid: Oid,
    mode: u32,
}

fn tree_entries(tree: &Tree<'_>) -> Result<Vec<TreeBlob>, Error> {
    let mut entries = Vec::new();
    tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
        if entry.kind() == Some(git2::ObjectType::Blob) {
            let mut path = root.as_bytes().to_vec();
            path.extend_from_slice(entry.name_bytes());
            entries.push(TreeBlob {
                path: crate::path_identity::encode(&path),
                oid: entry.id(),
                mode: entry.filemode() as u32,
            });
        }
        0
    })
    .map_err(git_error)?;
    Ok(entries)
}

fn blob_size(repo: &Repository, side: Option<(Oid, u32)>) -> Result<u64, Error> {
    match side {
        Some((oid, mode)) if mode != GITLINK_MODE => {
            let (size, _) = repo.odb().and_then(|odb| odb.read_header(oid)).map_err(git_error)?;
            Ok(size as u64)
        }
        _ => Ok(0),
    }
}

// see NGG-4365: captures the pre-operation content the caller is about to
// discard as a stash-shaped commit (HEAD/base, index, worktree, optional
// untracked parent) under a private ref, before the caller mutates anything.
pub(crate) fn capture_discard(
    repo: &Repository,
    operation: DiscardOperation,
    ancestor_tree: Oid,
    staged: Vec<PathContent>,
    workdir: Vec<PathContent>,
    untracked: Vec<PathContent>,
    unsaved: Vec<String>,
    environment: GitEnvironmentPolicy,
) -> Result<DiscardCaptureOutcome, Error> {
    if staged.is_empty() && workdir.is_empty() && untracked.is_empty() {
        return Ok(DiscardCaptureOutcome { discard_id: None, unsaved_paths: unsaved });
    }
    let ancestor_tree = repo.find_tree(ancestor_tree).map_err(git_error)?;
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).map_err(git_error)?;

    let index_tree_oid = overlay_tree(repo, &ancestor_tree, &staged)?;
    let worktree_tree_oid = overlay_tree(repo, &ancestor_tree, &workdir)?;
    let untracked_tree_oid = sparse_tree(repo, &untracked)?;

    let base_commit_oid = repo
        .commit(None, &signature, &signature, BASE_MESSAGE, &ancestor_tree, &[])
        .map_err(git_error)?;
    let base_commit = repo.find_commit(base_commit_oid).map_err(git_error)?;

    let index_tree = repo.find_tree(index_tree_oid).map_err(git_error)?;
    let index_commit_oid = repo
        .commit(None, &signature, &signature, INDEX_MESSAGE, &index_tree, &[&base_commit])
        .map_err(git_error)?;
    let index_commit = repo.find_commit(index_commit_oid).map_err(git_error)?;

    let mut parents = vec![&base_commit, &index_commit];
    let untracked_commit_holder;
    if let Some(untracked_oid) = untracked_tree_oid {
        let untracked_tree = repo.find_tree(untracked_oid).map_err(git_error)?;
        let oid = repo
            .commit(None, &signature, &signature, UNTRACKED_MESSAGE, &untracked_tree, &[])
            .map_err(git_error)?;
        untracked_commit_holder = repo.find_commit(oid).map_err(git_error)?;
        parents.push(&untracked_commit_holder);
    }

    let worktree_tree = repo.find_tree(worktree_tree_oid).map_err(git_error)?;
    let worktree = worktree_identity(repo)?;
    let message = format!(
        "{DISCARD_FORMAT_LINE}\n{OPERATION_PREFIX}{}\n{WORKTREE_PREFIX}{worktree}\n",
        operation_token(operation)
    );

    cleanup_expired(repo, environment)?;

    let id = ref_ledger::next_sequence(repo, DISCARD_REF_PREFIX)?.to_string();
    let ref_name = format!("{DISCARD_REF_PREFIX}{id}");
    let commit_oid = repo
        .commit(None, &signature, &signature, &message, &worktree_tree, &parents)
        .map_err(git_error)?;
    publish(repo, &ref_name, commit_oid, environment)?;

    Ok(DiscardCaptureOutcome { discard_id: Some(id), unsaved_paths: unsaved })
}

fn publish(
    repo: &Repository,
    ref_name: &str,
    commit_oid: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut transaction = crate::ref_transaction::transaction(repo, environment, OPERATION)?;
    transaction.lock_ref(ref_name)?;
    match repo.find_reference(ref_name) {
        Ok(_) => {
            return Err(rejected(DiscardRejection::RefCollision { ref_name: ref_name.to_owned() }));
        }
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(git_error(error)),
    }
    transaction.set_target(ref_name, commit_oid, None, "discard entry")?;
    transaction.finish()
}

// see NGG-4365 (D3 last point): a step refused after a successful capture
// must remove the entry it just published again.
pub(crate) fn abandon(
    repo: &Repository,
    id: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let reference = find_entry_ref(repo, id)?;
    crate::ref_transaction::delete_reference(repo, &reference, environment)
}

// see NGG-4365 (D3 last point): the destructive step a successful capture
// was guarding was itself refused; both errors are reported, never dropped.
pub(crate) fn abandon_on_failure(
    repo: &Repository,
    id: &str,
    environment: GitEnvironmentPolicy,
    error: Error,
) -> Error {
    match abandon(repo, id, environment) {
        Ok(()) => error,
        Err(cleanup) => Error::Git {
            operation: OPERATION,
            detail: format!("{error}; discard cleanup failed: {cleanup}"),
        },
    }
}

fn cleanup_expired(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let now = unix_now()?;
    let mut aged: Vec<(Reference<'_>, i64, u64)> = Vec::new();
    for entry in ref_ledger::all_entries(repo, DISCARD_REF_PREFIX, MAX_DISCARD_ENTRIES)? {
        if let Ok(parsed) = read_entry(repo, &entry.reference, &entry.id) {
            let (_, bytes) = entry_paths_and_bytes(repo, &parsed)?;
            aged.push((entry.reference, parsed.created_at, bytes));
        }
    }
    let (expired, _kept) =
        ref_ledger::partition_expired(aged, now, DISCARD_RETENTION_SECONDS, DISCARD_MAX_REPO_BYTES);
    for reference in expired {
        crate::ref_transaction::delete_reference(repo, &reference, environment)?;
    }
    Ok(())
}

struct DiscardEntry<'repo> {
    id: String,
    operation: DiscardOperation,
    worktree: String,
    base_tree: Tree<'repo>,
    index_tree: Tree<'repo>,
    worktree_tree: Tree<'repo>,
    untracked_tree: Option<Tree<'repo>>,
    created_at: i64,
}

fn read_entry<'repo>(
    repo: &'repo Repository,
    reference: &Reference<'repo>,
    id: &str,
) -> Result<DiscardEntry<'repo>, Error> {
    let commit = reference.peel_to_commit().map_err(|error| corrupt_git(id, error))?;
    let message = commit.message().map_err(|error| corrupt_git(id, error))?;
    let (operation, worktree) =
        parse_message(message).ok_or_else(|| corrupt(id, MALFORMED_METADATA))?;
    if commit.parent_count() < 2 {
        return Err(corrupt(id, MISSING_PARENTS));
    }
    let base_commit = commit.parent(0).map_err(|error| corrupt_git(id, error))?;
    let index_commit = commit.parent(1).map_err(|error| corrupt_git(id, error))?;
    let untracked_tree = if commit.parent_count() > 2 {
        let untracked_commit = commit.parent(2).map_err(|error| corrupt_git(id, error))?;
        Some(untracked_commit.tree().map_err(|error| corrupt_git(id, error))?)
    } else {
        None
    };
    Ok(DiscardEntry {
        id: id.to_owned(),
        operation,
        worktree,
        base_tree: base_commit.tree().map_err(|error| corrupt_git(id, error))?,
        index_tree: index_commit.tree().map_err(|error| corrupt_git(id, error))?,
        worktree_tree: commit.tree().map_err(|error| corrupt_git(id, error))?,
        untracked_tree,
        created_at: commit.committer().when().seconds(),
    })
}

fn entry_paths_and_bytes(
    repo: &Repository,
    entry: &DiscardEntry<'_>,
) -> Result<(Vec<String>, u64), Error> {
    let mut paths = BTreeSet::new();
    let mut bytes = 0u64;
    for change in tree_diff_changes(repo, &entry.base_tree, &entry.index_tree)? {
        bytes = bytes.saturating_add(blob_size(repo, change.new)?);
        paths.insert(change.path);
    }
    for change in tree_diff_changes(repo, &entry.base_tree, &entry.worktree_tree)? {
        bytes = bytes.saturating_add(blob_size(repo, change.new)?);
        paths.insert(change.path);
    }
    if let Some(untracked_tree) = &entry.untracked_tree {
        for blob in tree_entries(untracked_tree)? {
            bytes = bytes.saturating_add(blob_size(repo, Some((blob.oid, blob.mode)))?);
            paths.insert(blob.path);
        }
    }
    Ok((paths.into_iter().collect(), bytes))
}

fn find_entry_ref<'repo>(repo: &'repo Repository, id: &str) -> Result<Reference<'repo>, Error> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(rejected(DiscardRejection::InvalidEntryId { id: id.to_owned() }));
    }
    let ref_name = format!("{DISCARD_REF_PREFIX}{id}");
    repo.find_reference(&ref_name).map_err(|error| {
        if error.code() == ErrorCode::NotFound {
            rejected(DiscardRejection::EntryNotFound { id: id.to_owned() })
        } else {
            git_error(error)
        }
    })
}

fn ensure_same_worktree(repo: &Repository, entry: &DiscardEntry<'_>) -> Result<(), Error> {
    if entry.worktree == worktree_identity(repo)? {
        Ok(())
    } else {
        Err(rejected(DiscardRejection::ForeignWorktree { id: entry.id.clone() }))
    }
}

// see NGG-4365 (D6): a pure read, scoped to the calling worktree; it never
// deletes, ages out or writes anything, so listing can never race with a
// save. The byte budget is repository-wide, so it counts every readable
// entry regardless of which worktree created it.
pub fn list_discards(repo_path: &str) -> Result<DiscardListing, Error> {
    let repo = open_repository(repo_path)?;
    let identity = worktree_identity(&repo)?;
    let mut summaries = Vec::new();
    let mut unreadable = Vec::new();
    let mut used = 0u64;
    for entry in ref_ledger::all_entries(&repo, DISCARD_REF_PREFIX, MAX_DISCARD_ENTRIES)? {
        match read_entry(&repo, &entry.reference, &entry.id) {
            Ok(parsed) => {
                let (paths, bytes) = entry_paths_and_bytes(&repo, &parsed)?;
                used = used.saturating_add(bytes);
                if parsed.worktree == identity {
                    summaries.push(DiscardSummary {
                        id: parsed.id,
                        operation: parsed.operation,
                        created_at: parsed.created_at,
                        paths,
                        byte_size: bytes,
                    });
                }
            }
            Err(_) => unreadable.push(entry.id),
        }
    }
    summaries.sort_by(|left, right| right.created_at.cmp(&left.created_at));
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
    let entry = read_entry(&repo, &reference, id)?;
    ensure_same_worktree(&repo, &entry)?;
    crate::ref_transaction::delete_reference(&repo, &reference, environment)
}

// see NGG-4365: finalizing a history purge must remove every saved discard
// first, readable or not, so a purged snapshot can never survive inside one.
pub(crate) fn delete_all_discards(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<usize, Error> {
    let mut removed = 0usize;
    for entry in ref_ledger::all_entries(repo, DISCARD_REF_PREFIX, MAX_DISCARD_ENTRIES)? {
        crate::ref_transaction::delete_reference(repo, &entry.reference, environment)?;
        removed += 1;
    }
    Ok(removed)
}

fn current_disk_identity(repo: &Repository, absolute: &Path) -> Result<Option<(Oid, u32)>, Error> {
    match disk_content(repo, absolute)? {
        DiskContent::Present(oid, mode) => Ok(Some((oid, mode))),
        DiskContent::Missing | DiskContent::Oversized => Ok(None),
    }
}

fn checkout_restored(
    repo: &Repository,
    workdir_root: &Path,
    writes: &[(String, Option<(Oid, u32)>)],
) -> Result<(), Error> {
    let mut content = Vec::new();
    for (path, change) in writes {
        match change {
            Some((oid, mode)) => {
                content.push(PathContent {
                    path: crate::path_identity::decode(path)?,
                    content: Some((*oid, *mode)),
                });
            }
            None => {
                let relative = crate::validation::validated_path(path)?;
                match std::fs::remove_file(workdir_root.join(&relative)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_error(error)),
                }
            }
        }
    }
    let Some(tree_oid) = sparse_tree(repo, &content)? else { return Ok(()) };
    let tree = repo.find_tree(tree_oid).map_err(git_error)?;
    let mut scratch_index = Index::new().map_err(git_error)?;
    scratch_index.read_tree(&tree).map_err(git_error)?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().update_index(false).disable_pathspec_match(true);
    for entry in &content {
        checkout.path(entry.path.as_slice()).map_err(git_error)?;
    }
    repo.checkout_index(Some(&mut scratch_index), Some(&mut checkout)).map_err(git_error)
}

// see NGG-4365 (D5/D7): every path is checked against what the repo should
// still look like if nothing touched it since the discard; a mismatch is a
// conflict, never a silent overwrite, and the safe subset is still applied
// and reported alongside whatever conflicted.
pub fn restore_discard(repo_path: &str, id: &str) -> Result<DiscardRestoreOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let reference = find_entry_ref(&repo, id)?;
    let entry = read_entry(&repo, &reference, id)?;
    ensure_same_worktree(&repo, &entry)?;

    let staged_changes = tree_diff_changes(&repo, &entry.base_tree, &entry.index_tree)?;
    let workdir_changes = tree_diff_changes(&repo, &entry.base_tree, &entry.worktree_tree)?;
    let untracked_entries = match &entry.untracked_tree {
        Some(tree) => tree_entries(tree)?,
        None => Vec::new(),
    };

    let workdir_root =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;

    let mut restored = BTreeSet::new();
    let mut conflicted = BTreeSet::new();

    let mut live_index = repo.index().map_err(git_error)?;
    let mut index_dirty = false;
    for change in &staged_changes {
        let relative = crate::validation::validated_path(&change.path)?;
        let current = live_index.get_path(&relative, 0).map(|entry| (entry.id, entry.mode));
        if current != change.old {
            conflicted.insert(change.path.clone());
            continue;
        }
        match change.new {
            Some((oid, mode)) => {
                let path_bytes = relative.as_os_str().as_bytes().to_vec();
                live_index.add(&index_entry(path_bytes, oid, mode)).map_err(git_error)?;
            }
            None => match live_index.remove_path(&relative) {
                Ok(()) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_error(error)),
            },
        }
        index_dirty = true;
        restored.insert(change.path.clone());
    }
    if index_dirty {
        live_index.write().map_err(git_error)?;
    }

    let mut disk_writes: Vec<(String, Option<(Oid, u32)>)> = Vec::new();
    for change in &workdir_changes {
        let relative = crate::validation::validated_path(&change.path)?;
        let absolute = workdir_root.join(&relative);
        let current = current_disk_identity(&repo, &absolute)?;
        if current != change.old {
            conflicted.insert(change.path.clone());
            continue;
        }
        disk_writes.push((change.path.clone(), change.new));
        restored.insert(change.path.clone());
    }
    for blob in &untracked_entries {
        let relative = crate::validation::validated_path(&blob.path)?;
        let absolute = workdir_root.join(&relative);
        if std::fs::symlink_metadata(&absolute).is_ok() {
            conflicted.insert(blob.path.clone());
            continue;
        }
        disk_writes.push((blob.path.clone(), Some((blob.oid, blob.mode))));
        restored.insert(blob.path.clone());
    }

    checkout_restored(&repo, workdir_root, &disk_writes)?;

    let status = if conflicted.is_empty() {
        DiscardRestoreStatus::Applied
    } else {
        DiscardRestoreStatus::Conflicted
    };
    Ok(DiscardRestoreOutcome {
        id: id.to_owned(),
        status,
        restored_paths: restored.into_iter().collect(),
        conflicted_paths: conflicted.into_iter().collect(),
    })
}

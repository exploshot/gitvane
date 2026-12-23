use std::collections::BTreeSet;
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
    DiscardCaptureOutcome, DiscardListing, DiscardOperation, DiscardRestoreOutcome,
    DiscardRestoreStatus, DiscardSummary,
};

use crate::conflicts::conflict_paths;
use crate::git_environment::GitEnvironmentPolicy;
use crate::repository::{git_err, open_repository};
use crate::validation::{
    is_absent, is_canonical_oid_hex, validated_index_entry_path, validated_path,
};

pub const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";
pub const DISCARD_MAX_REPO_BYTES: u64 = 500 * 1024 * 1024;
pub const DISCARD_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
pub(crate) const DISCARD_MAX_PATHS: usize = 5_000;
const DISCARD_RETENTION_SECONDS: i64 = 14 * 24 * 60 * 60;
const DISCARD_RETENTION_DAYS: u32 = 14;
const MAX_DISCARD_ENTRIES: usize = 2_000;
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
const MISSING_TREES: &str = "discard entry is missing its before or after tree";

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

fn workdir_snapshot_tree(repo_path: &str, paths: &[Vec<u8>]) -> Result<(Oid, Vec<String>), Error> {
    let scratch = open_repository(repo_path)?;
    let workdir = scratch
        .workdir()
        .ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?
        .to_path_buf();
    let mut index = scratch.index().map_err(git_error)?;
    index.clear().map_err(git_error)?;
    let mut unsaved = Vec::new();
    for raw in paths {
        let encoded = crate::path_identity::encode(raw);
        validated_index_entry_path(&scratch, &encoded)?;
        let relative = validated_path(&encoded)?;
        let absolute = workdir.join(&relative);
        let metadata = match std::fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => continue,
            Err(error) => return Err(io_error(error)),
        };
        if !metadata.is_file() && !metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.len() > DISCARD_MAX_FILE_BYTES {
            unsaved.push(encoded);
            continue;
        }
        index.add_path(&relative).map_err(git_error)?;
    }
    let oid = index.write_tree_to(&scratch).map_err(git_error)?;
    Ok((oid, unsaved))
}

fn index_snapshot_tree(
    repo: &Repository,
    live_index: &Index,
    paths: &[Vec<u8>],
) -> Result<(Oid, Vec<String>), Error> {
    let mut scratch = Index::new().map_err(git_error)?;
    let mut unsaved = Vec::new();
    for raw in paths {
        let relative = Path::new(OsStr::from_bytes(raw));
        let Some(entry) = live_index.get_path(relative, 0) else { continue };
        if entry.mode == GITLINK_MODE {
            continue;
        }
        if blob_size(repo, entry.id)? > DISCARD_MAX_FILE_BYTES {
            unsaved.push(crate::path_identity::encode(raw));
            continue;
        }
        scratch.add(&entry).map_err(git_error)?;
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

pub(crate) fn capture_around<T>(
    repo_path: &str,
    repo: &Repository,
    operation: DiscardOperation,
    workdir_paths: Vec<Vec<u8>>,
    staged_paths: Vec<Vec<u8>>,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, DiscardCaptureOutcome), Error> {
    let total = workdir_paths.len() + staged_paths.len();
    if total == 0 || total > DISCARD_MAX_PATHS {
        let value = run()?;
        return Ok((value, DiscardCaptureOutcome::default()));
    }

    let mut unsaved = BTreeSet::new();
    let mut snapshot = || -> Result<Snapshot, Error> {
        let (workdir, large) = workdir_snapshot_tree(repo_path, &workdir_paths)?;
        unsaved.extend(large);
        let index = staged_snapshot(repo, &staged_paths, &mut unsaved)?;
        Ok(Snapshot { workdir, index })
    };
    let before = snapshot()?;

    let outcome = run();

    let after = snapshot()?;
    let unsaved_paths = unsaved.into_iter().collect();
    let capture = if before == after {
        DiscardCaptureOutcome { discard_id: None, unsaved_paths, cleanup_warning: None }
    } else {
        publish_entry(repo, operation, &before, &after, unsaved_paths, environment)?
    };
    outcome.map(|value| (value, capture))
}

fn staged_snapshot(
    repo: &Repository,
    staged_paths: &[Vec<u8>],
    unsaved: &mut BTreeSet<String>,
) -> Result<Option<Oid>, Error> {
    if staged_paths.is_empty() {
        return Ok(None);
    }
    let live_index = repo.index().map_err(git_error)?;
    let (oid, more_unsaved) = index_snapshot_tree(repo, &live_index, staged_paths)?;
    unsaved.extend(more_unsaved);
    Ok(Some(oid))
}

fn publish_entry(
    repo: &Repository,
    operation: DiscardOperation,
    before: &Snapshot,
    after: &Snapshot,
    unsaved_paths: Vec<String>,
    environment: GitEnvironmentPolicy,
) -> Result<DiscardCaptureOutcome, Error> {
    let mut builder = repo.treebuilder(None).map_err(git_error)?;
    let tree_mode = i32::from(FileMode::Tree);
    builder.insert(BEFORE, before.workdir, tree_mode).map_err(git_error)?;
    builder.insert(AFTER, after.workdir, tree_mode).map_err(git_error)?;
    if let Some(oid) = before.index {
        builder.insert(INDEX_BEFORE, oid, tree_mode).map_err(git_error)?;
    }
    if let Some(oid) = after.index {
        builder.insert(INDEX_AFTER, oid, tree_mode).map_err(git_error)?;
    }
    let tree_oid = builder.write().map_err(git_error)?;
    let tree = repo.find_tree(tree_oid).map_err(git_error)?;
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).map_err(git_error)?;
    let message = DiscardMessage {
        version: DISCARD_MESSAGE_VERSION,
        operation,
        created_at: unix_now()?,
        worktree: worktree_identity(repo),
        unsaved_paths: unsaved_paths.clone(),
    };
    let message = serde_json::to_string(&message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let commit_oid =
        repo.commit(None, &signature, &signature, &message, &tree, &[]).map_err(git_error)?;
    let ref_name = format!("{DISCARD_REF_PREFIX}{commit_oid}");
    repo.reference(&ref_name, commit_oid, true, "discard entry").map_err(git_error)?;
    let cleanup_warning = cleanup_expired(repo, environment);
    Ok(DiscardCaptureOutcome {
        discard_id: Some(commit_oid.to_string()),
        unsaved_paths,
        cleanup_warning,
    })
}

struct DiscardEntry<'repo> {
    commit_id: Oid,
    message: DiscardMessage,
    before_workdir: Tree<'repo>,
    after_workdir: Tree<'repo>,
    before_index: Option<Tree<'repo>>,
    after_index: Option<Tree<'repo>>,
}

fn subtree<'repo>(
    repo: &'repo Repository,
    tree: &Tree<'_>,
    name: &str,
    id: &str,
) -> Result<Tree<'repo>, Error> {
    let entry = tree.get_name(name).ok_or_else(|| corrupt(id, MISSING_TREES))?;
    repo.find_tree(entry.id()).map_err(|error| corrupt_git(id, error))
}

fn optional_subtree<'repo>(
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
    let claimed_id = entry_id(reference)?;
    let commit = reference.peel_to_commit().map_err(|error| corrupt_git(&claimed_id, error))?;
    if commit.id().to_string() != claimed_id || commit.parent_count() != 0 {
        return Err(corrupt(&claimed_id, MALFORMED_METADATA));
    }
    let message_text = commit.message().map_err(|_| corrupt(&claimed_id, MALFORMED_METADATA))?;
    let message: DiscardMessage =
        serde_json::from_str(message_text).map_err(|_| corrupt(&claimed_id, MALFORMED_METADATA))?;
    if message.version != DISCARD_MESSAGE_VERSION {
        return Err(corrupt(&claimed_id, MALFORMED_METADATA));
    }
    let tree = commit.tree().map_err(|error| corrupt_git(&claimed_id, error))?;
    let before_workdir = subtree(repo, &tree, BEFORE, &claimed_id)?;
    let after_workdir = subtree(repo, &tree, AFTER, &claimed_id)?;
    let before_index = optional_subtree(repo, &tree, INDEX_BEFORE, &claimed_id)?;
    let after_index = optional_subtree(repo, &tree, INDEX_AFTER, &claimed_id)?;
    Ok(DiscardEntry {
        commit_id: commit.id(),
        message,
        before_workdir,
        after_workdir,
        before_index,
        after_index,
    })
}

fn read_entry_with_stats<'repo>(
    repo: &'repo Repository,
    reference: &Reference<'repo>,
) -> Result<(DiscardEntry<'repo>, Vec<String>, u64), Error> {
    let entry = read_entry(repo, reference)?;
    let (paths, bytes) = entry_paths_and_bytes(repo, &entry)?;
    Ok((entry, paths, bytes))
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

fn entry_paths_and_bytes(
    repo: &Repository,
    entry: &DiscardEntry<'_>,
) -> Result<(Vec<String>, u64), Error> {
    let mut paths = BTreeSet::new();
    let mut bytes = 0u64;
    let trees = [
        Some(&entry.before_workdir),
        Some(&entry.after_workdir),
        entry.before_index.as_ref(),
        entry.after_index.as_ref(),
    ];
    for tree in trees.into_iter().flatten() {
        for (path, oid) in tree_blobs(tree)? {
            bytes = bytes.saturating_add(blob_size(repo, oid)?);
            paths.insert(crate::path_identity::encode(&path));
        }
    }
    Ok((paths.into_iter().collect(), bytes))
}

fn all_discard_refs(repo: &Repository) -> Result<Vec<Reference<'_>>, Error> {
    let glob = format!("{DISCARD_REF_PREFIX}*");
    let mut refs = Vec::new();
    for reference in repo.references_glob(&glob).map_err(git_error)? {
        refs.push(reference.map_err(git_error)?);
        if refs.len() >= MAX_DISCARD_ENTRIES {
            break;
        }
    }
    Ok(refs)
}

fn find_entry_ref<'repo>(repo: &'repo Repository, id: &str) -> Result<Reference<'repo>, Error> {
    if !is_canonical_oid_hex(id) {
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
    if entry.message.worktree == worktree_identity(repo) {
        Ok(())
    } else {
        Err(rejected(DiscardRejection::ForeignWorktree { id: entry.commit_id.to_string() }))
    }
}

pub fn list_discards(repo_path: &str) -> Result<DiscardListing, Error> {
    let repo = open_repository(repo_path)?;
    let identity = worktree_identity(&repo);
    let mut summaries = Vec::new();
    let mut unreadable = Vec::new();
    let mut used = 0u64;
    for reference in all_discard_refs(&repo)? {
        match read_entry_with_stats(&repo, &reference) {
            Ok((entry, paths, bytes)) => {
                used = used.saturating_add(bytes);
                if entry.message.worktree == identity {
                    summaries.push(DiscardSummary {
                        id: entry.commit_id.to_string(),
                        operation: entry.message.operation,
                        created_at: entry.message.created_at,
                        paths,
                        byte_size: bytes,
                    });
                }
            }
            Err(_) => {
                unreadable.push(entry_id(&reference)?);
            }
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
    for reference in all_discard_refs(repo)? {
        crate::ref_transaction::delete_reference(repo, &reference, environment)?;
        removed += 1;
    }
    Ok(removed)
}

fn cleanup_expired(repo: &Repository, environment: GitEnvironmentPolicy) -> Option<String> {
    match cleanup_expired_inner(repo, environment) {
        Ok(()) => None,
        Err(error) => Some(error.to_string()),
    }
}

fn cleanup_expired_inner(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let now = unix_now()?;
    let mut aged: Vec<(Reference<'_>, i64, u64)> = Vec::new();
    for reference in all_discard_refs(repo)? {
        if let Ok((entry, _, bytes)) = read_entry_with_stats(repo, &reference) {
            aged.push((reference, entry.message.created_at.min(now), bytes));
        }
    }
    for reference in expired_entries(aged, now) {
        let name = reference.name().map_err(git_error)?.to_owned();
        if repo.find_reference(&name).is_err() {
            continue;
        }
        crate::ref_transaction::delete_reference(repo, &reference, environment)?;
    }
    Ok(())
}

fn expired_entries<T>(mut entries: Vec<(T, i64, u64)>, now: i64) -> Vec<T> {
    entries.sort_by_key(|(_, created_at, _)| *created_at);
    let mut expired = Vec::new();
    let mut survivors = Vec::new();
    for (handle, created_at, size_bytes) in entries {
        if now.saturating_sub(created_at) > DISCARD_RETENTION_SECONDS {
            expired.push(handle);
        } else {
            survivors.push((handle, size_bytes));
        }
    }
    let mut used: u64 = survivors.iter().map(|(_, size_bytes)| *size_bytes).sum();
    for (handle, size_bytes) in survivors {
        if used > DISCARD_MAX_REPO_BYTES {
            used = used.saturating_sub(size_bytes);
            expired.push(handle);
        }
    }
    expired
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
    let mut scratch = Index::new().map_err(git_error)?;
    for entry in &content {
        scratch.add(entry).map_err(git_error)?;
    }
    let tree_oid = scratch.write_tree_to(repo).map_err(git_error)?;
    let tree = repo.find_tree(tree_oid).map_err(git_error)?;
    let mut scratch_index = Index::new().map_err(git_error)?;
    scratch_index.read_tree(&tree).map_err(git_error)?;
    let mut checkout = CheckoutBuilder::new();
    checkout.force().update_index(false).disable_pathspec_match(true);
    for entry in &content {
        checkout.path(entry.path.as_slice()).map_err(git_error)?;
    }
    repo.checkout_index(Some(&mut scratch_index), Some(&mut checkout)).map_err(git_error)
}

pub fn restore_discard(repo_path: &str, id: &str) -> Result<DiscardRestoreOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let reference = find_entry_ref(&repo, id)?;
    let entry = read_entry(&repo, &reference)?;
    ensure_same_worktree(&repo, &entry)?;

    let workdir_paths = blob_paths([&entry.before_workdir, &entry.after_workdir].into_iter())?;
    let staged_paths = blob_paths([&entry.before_index, &entry.after_index].into_iter().flatten())?;

    for raw in workdir_paths.iter().chain(staged_paths.iter()) {
        validated_index_entry_path(&repo, &crate::path_identity::encode(raw))?;
    }

    let (present_oid, _) = workdir_snapshot_tree(repo_path, &workdir_paths)?;
    let present_tree = repo.find_tree(present_oid).map_err(git_error)?;

    let merged = repo
        .merge_trees(&entry.after_workdir, &present_tree, &entry.before_workdir, None)
        .map_err(git_error)?;

    if merged.has_conflicts() {
        let conflicted = conflict_paths(OPERATION, &merged)?;
        return Ok(DiscardRestoreOutcome {
            id: id.to_owned(),
            status: DiscardRestoreStatus::Conflicted,
            restored_paths: Vec::new(),
            conflicted_paths: conflicted,
            unstaged_paths: Vec::new(),
        });
    }

    let mut write_paths: Vec<Vec<u8>> = Vec::new();
    let mut writes: Vec<(PathBuf, Option<(Oid, u32)>)> = Vec::new();
    for raw in &workdir_paths {
        let relative = validated_path(&crate::path_identity::encode(raw))?;
        let merged_value = merged.get_path(&relative, 0).map(|entry| (entry.id, entry.mode));
        let present_value = tree_entry_value(&present_tree, &relative);
        if merged_value != present_value {
            write_paths.push(raw.clone());
            writes.push((relative, merged_value));
        }
    }

    let (recheck_oid, _) = workdir_snapshot_tree(repo_path, &write_paths)?;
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
        return Ok(DiscardRestoreOutcome {
            id: id.to_owned(),
            status: DiscardRestoreStatus::Conflicted,
            restored_paths: Vec::new(),
            conflicted_paths: raced.into_iter().collect(),
            unstaged_paths: Vec::new(),
        });
    }

    let workdir_root =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;
    checkout_paths(&repo, workdir_root, &writes)?;

    let mut unstaged = Vec::new();
    if let (Some(after_index), Some(before_index)) = (&entry.after_index, &entry.before_index) {
        let mut live_index = repo.index().map_err(git_error)?;
        let mut index_dirty = false;
        for raw in &staged_paths {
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
            index_dirty = true;
        }
        if index_dirty {
            live_index.write().map_err(git_error)?;
        }
    }

    Ok(DiscardRestoreOutcome {
        id: id.to_owned(),
        status: DiscardRestoreStatus::Applied,
        restored_paths: write_paths.iter().map(|path| crate::path_identity::encode(path)).collect(),
        conflicted_paths: Vec::new(),
        unstaged_paths: unstaged,
    })
}

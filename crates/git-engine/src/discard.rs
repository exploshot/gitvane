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
pub(crate) const DISCARD_MAX_PATHS: usize = 5_000;
const DISCARD_RETENTION_DAYS: u32 = 14;
const DISCARD_RETENTION_SECONDS: i64 = DISCARD_RETENTION_DAYS as i64 * 24 * 60 * 60;
const MAX_DISCARD_READ_ENTRIES: usize = 2_000;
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

fn workdir_snapshot_tree(repo_path: &str, paths: &[Vec<u8>]) -> Result<(Oid, Vec<Vec<u8>>), Error> {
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
            unsaved.push(raw.clone());
            continue;
        }
        if metadata.len() > DISCARD_MAX_FILE_BYTES {
            unsaved.push(raw.clone());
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
        if blob_size(repo, entry.id)? > DISCARD_MAX_FILE_BYTES {
            unsaved.push(raw.clone());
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
    if total == 0 {
        let value = run()?;
        return Ok((value, DiscardCaptureOutcome::default()));
    }
    if total > DISCARD_MAX_PATHS {
        let value = run()?;
        let outcome = DiscardCaptureOutcome {
            not_saved: Some(DiscardNotSavedReason::TooManyPaths),
            ..Default::default()
        };
        return Ok((value, outcome));
    }

    let mut unsaved: BTreeSet<Vec<u8>> = BTreeSet::new();
    let before =
        capture_snapshot(repo_path, repo, &workdir_paths, &staged_paths, &mut unsaved).ok();

    let outcome = run();

    let Some(before) = before else {
        let value = outcome?;
        let encoded = unsaved.iter().map(|path| crate::path_identity::encode(path)).collect();
        let result = DiscardCaptureOutcome {
            unsaved_paths: encoded,
            not_saved: Some(DiscardNotSavedReason::Failed),
            ..Default::default()
        };
        return Ok((value, result));
    };

    let after_workdir = without_unsaved(&workdir_paths, &unsaved);
    let after_staged = without_unsaved(&staged_paths, &unsaved);
    let after = match capture_snapshot(repo_path, repo, &after_workdir, &after_staged, &mut unsaved)
    {
        Ok(snapshot) => snapshot,
        Err(_) => {
            let value = outcome?;
            let encoded = unsaved.iter().map(|path| crate::path_identity::encode(path)).collect();
            let result = DiscardCaptureOutcome {
                unsaved_paths: encoded,
                not_saved: Some(DiscardNotSavedReason::Failed),
                ..Default::default()
            };
            return Ok((value, result));
        }
    };

    let unsaved_paths: Vec<String> =
        unsaved.iter().map(|path| crate::path_identity::encode(path)).collect();
    let capture = if before == after {
        DiscardCaptureOutcome { unsaved_paths, ..Default::default() }
    } else {
        publish_entry(repo, operation, &before, &after, unsaved_paths, environment)
    };
    outcome.map(|value| (value, capture))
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

fn differing_blob_bytes(
    before: Option<&Tree<'_>>,
    after: Option<&Tree<'_>>,
    out: &mut BTreeSet<Oid>,
) -> Result<(), Error> {
    let Some(before) = before else { return Ok(()) };
    let after_map: BTreeMap<Vec<u8>, Oid> = match after {
        Some(tree) => tree_blobs(tree)?.into_iter().collect(),
        None => BTreeMap::new(),
    };
    for (path, oid) in tree_blobs(before)? {
        if after_map.get(&path) != Some(&oid) {
            out.insert(oid);
        }
    }
    Ok(())
}

fn differing_content_bytes(
    repo: &Repository,
    before: &Snapshot,
    after: &Snapshot,
) -> Result<u64, Error> {
    let before_workdir = repo.find_tree(before.workdir).map_err(git_error)?;
    let after_workdir = repo.find_tree(after.workdir).map_err(git_error)?;
    let mut oids = BTreeSet::new();
    differing_blob_bytes(Some(&before_workdir), Some(&after_workdir), &mut oids)?;
    if let Some(before_index) = before.index {
        let before_index = repo.find_tree(before_index).map_err(git_error)?;
        let after_index = match after.index {
            Some(oid) => Some(repo.find_tree(oid).map_err(git_error)?),
            None => None,
        };
        differing_blob_bytes(Some(&before_index), after_index.as_ref(), &mut oids)?;
    }
    let mut total = 0u64;
    for oid in oids {
        total = total.saturating_add(blob_size(repo, oid)?);
    }
    Ok(total)
}

fn publish_entry(
    repo: &Repository,
    operation: DiscardOperation,
    before: &Snapshot,
    after: &Snapshot,
    unsaved_paths: Vec<String>,
    environment: GitEnvironmentPolicy,
) -> DiscardCaptureOutcome {
    match publish_entry_inner(repo, operation, before, after, &unsaved_paths, environment) {
        Ok(capture) => capture,
        Err(_) => DiscardCaptureOutcome {
            unsaved_paths,
            not_saved: Some(DiscardNotSavedReason::Failed),
            ..Default::default()
        },
    }
}

fn publish_entry_inner(
    repo: &Repository,
    operation: DiscardOperation,
    before: &Snapshot,
    after: &Snapshot,
    unsaved_paths: &[String],
    environment: GitEnvironmentPolicy,
) -> Result<DiscardCaptureOutcome, Error> {
    if differing_content_bytes(repo, before, after)? > DISCARD_MAX_REPO_BYTES {
        let cleanup_warning = cleanup_expired(repo, environment, None);
        return Ok(DiscardCaptureOutcome {
            unsaved_paths: unsaved_paths.to_vec(),
            not_saved: Some(DiscardNotSavedReason::TooLarge),
            cleanup_warning,
            ..Default::default()
        });
    }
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
        unsaved_paths: unsaved_paths.to_vec(),
    };
    let message = serde_json::to_string(&message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let commit_oid =
        repo.commit(None, &signature, &signature, &message, &tree, &[]).map_err(git_error)?;
    let ref_name = format!("{DISCARD_REF_PREFIX}{commit_oid}");
    repo.reference(&ref_name, commit_oid, true, "discard entry").map_err(git_error)?;
    let cleanup_warning = cleanup_expired(repo, environment, Some(commit_oid));
    Ok(DiscardCaptureOutcome {
        discard_id: Some(commit_oid.to_string()),
        unsaved_paths: unsaved_paths.to_vec(),
        not_saved: None,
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

fn named_subtree<'repo>(
    repo: &'repo Repository,
    tree: &Tree<'_>,
    name: &str,
    id: &str,
    required: bool,
) -> Result<Option<Tree<'repo>>, Error> {
    match tree.get_name(name) {
        Some(entry) => {
            Ok(Some(repo.find_tree(entry.id()).map_err(|error| corrupt_git(id, error))?))
        }
        None if required => Err(corrupt(id, MISSING_TREES)),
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
    let before_workdir = named_subtree(repo, &tree, BEFORE, &claimed_id, true)?
        .ok_or_else(|| corrupt(&claimed_id, MISSING_TREES))?;
    let after_workdir = named_subtree(repo, &tree, AFTER, &claimed_id, true)?
        .ok_or_else(|| corrupt(&claimed_id, MISSING_TREES))?;
    let before_index = named_subtree(repo, &tree, INDEX_BEFORE, &claimed_id, false)?;
    let after_index = named_subtree(repo, &tree, INDEX_AFTER, &claimed_id, false)?;
    Ok(DiscardEntry {
        commit_id: commit.id(),
        message,
        before_workdir,
        after_workdir,
        before_index,
        after_index,
    })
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
    let trees = [
        Some(&entry.before_workdir),
        Some(&entry.after_workdir),
        entry.before_index.as_ref(),
        entry.after_index.as_ref(),
    ];
    let mut paths = BTreeSet::new();
    let mut oids = BTreeSet::new();
    for tree in trees.into_iter().flatten() {
        for (path, oid) in tree_blobs(tree)? {
            oids.insert(oid);
            paths.insert(crate::path_identity::encode(&path));
        }
    }
    let mut bytes = 0u64;
    for oid in oids {
        bytes = bytes.saturating_add(blob_size(repo, oid)?);
    }
    Ok((paths.into_iter().collect(), bytes))
}

fn discard_refs_glob(repo: &Repository) -> Result<git2::References<'_>, Error> {
    let glob = format!("{DISCARD_REF_PREFIX}*");
    repo.references_glob(&glob).map_err(git_error)
}

fn all_discard_refs(repo: &Repository) -> Result<(Vec<Reference<'_>>, bool), Error> {
    let mut refs = Vec::new();
    let mut truncated = false;
    for reference in discard_refs_glob(repo)? {
        if refs.len() >= MAX_DISCARD_READ_ENTRIES {
            truncated = true;
            break;
        }
        refs.push(reference.map_err(git_error)?);
    }
    Ok((refs, truncated))
}

fn every_discard_ref(repo: &Repository) -> Result<Vec<Reference<'_>>, Error> {
    discard_refs_glob(repo)?.collect::<Result<Vec<_>, _>>().map_err(git_error)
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
    let (refs, truncated) = all_discard_refs(&repo)?;
    for reference in refs {
        match read_entry(&repo, &reference) {
            Ok(entry) => {
                let (paths, bytes) = entry_paths_and_bytes(&repo, &entry)?;
                if entry.message.worktree == identity {
                    used = used.saturating_add(bytes);
                    summaries.push(DiscardSummary {
                        id: entry.commit_id.to_string(),
                        operation: entry.message.operation,
                        created_at: entry.message.created_at,
                        paths,
                        byte_size: bytes,
                    });
                }
            }
            Err(_) => unreadable.push(entry_id(&reference)?),
        }
    }
    summaries.sort_by_key(|summary| std::cmp::Reverse(summary.created_at));
    Ok(DiscardListing {
        entries: summaries,
        budget_bytes_used: used,
        budget_bytes_max: DISCARD_MAX_REPO_BYTES,
        retention_days: DISCARD_RETENTION_DAYS,
        unreadable_entries: unreadable,
        truncated,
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
    for reference in every_discard_ref(repo)? {
        crate::ref_transaction::delete_reference(repo, &reference, environment)?;
        removed += 1;
    }
    Ok(removed)
}

fn cleanup_expired(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    exclude: Option<Oid>,
) -> Option<String> {
    match cleanup_expired_inner(repo, environment, exclude) {
        Ok(()) => None,
        Err(error) => Some(error.to_string()),
    }
}

fn cleanup_expired_inner(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    exclude: Option<Oid>,
) -> Result<(), Error> {
    let now = unix_now()?;
    let identity = worktree_identity(repo);
    let mut aged: Vec<(Reference<'_>, i64, u64)> = Vec::new();
    let (refs, _) = all_discard_refs(repo)?;
    for reference in refs {
        if reference.target() == exclude {
            continue;
        }
        if let Ok(entry) = read_entry(repo, &reference) {
            if entry.message.worktree == identity {
                let (_, bytes) = entry_paths_and_bytes(repo, &entry)?;
                aged.push((reference, entry.message.created_at.min(now), bytes));
            }
        }
    }
    for reference in expired_entries(aged, now) {
        let name = reference.name().map_err(git_error)?.to_owned();
        match repo.find_reference(&name) {
            Ok(_) => crate::ref_transaction::delete_reference(repo, &reference, environment)?,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_error(error)),
        }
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

    let all_workdir_paths = blob_paths([&entry.before_workdir, &entry.after_workdir].into_iter())?;
    let all_staged_paths =
        blob_paths([&entry.before_index, &entry.after_index].into_iter().flatten())?;
    for raw in all_workdir_paths.iter().chain(all_staged_paths.iter()) {
        validated_index_entry_path(&repo, &crate::path_identity::encode(raw))?;
    }

    let mut not_restored: BTreeSet<String> = BTreeSet::new();
    for raw in unsaved_at_capture.iter() {
        if all_workdir_paths.contains(raw) || all_staged_paths.contains(raw) {
            not_restored.insert(crate::path_identity::encode(raw));
        }
    }
    let workdir_paths = without_unsaved(&all_workdir_paths, &unsaved_at_capture);
    let staged_paths = without_unsaved(&all_staged_paths, &unsaved_at_capture);

    let (present_oid, present_unreadable) = workdir_snapshot_tree(repo_path, &workdir_paths)?;
    let present_unreadable: BTreeSet<Vec<u8>> = present_unreadable.into_iter().collect();
    for raw in &present_unreadable {
        not_restored.insert(crate::path_identity::encode(raw));
    }
    let eligible_workdir_paths = without_unsaved(&workdir_paths, &present_unreadable);
    let present_tree = repo.find_tree(present_oid).map_err(git_error)?;

    let merged = repo
        .merge_trees(&entry.after_workdir, &present_tree, &entry.before_workdir, None)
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
    let (Some(after_index), Some(before_index)) = (&entry.after_index, &entry.before_index) else {
        return Ok(Vec::new());
    };
    let mut unstaged = Vec::new();
    let mut live_index = repo.index().map_err(git_error)?;
    live_index.read(true).map_err(git_error)?;
    let mut pending = Vec::new();
    for raw in staged_paths {
        let relative = validated_path(&crate::path_identity::encode(raw))?;
        let current = live_index.get_path(&relative, 0).map(|entry| (entry.id, entry.mode));
        if current != tree_entry_value(after_index, &relative) {
            unstaged.push(crate::path_identity::encode(raw));
            continue;
        }
        pending.push((raw.clone(), relative, tree_entry_value(before_index, &relative)));
    }
    if pending.is_empty() {
        return Ok(unstaged);
    }
    live_index.read(true).map_err(git_error)?;
    for (raw, relative, before_value) in &pending {
        let current = live_index.get_path(relative, 0).map(|entry| (entry.id, entry.mode));
        if current != tree_entry_value(after_index, relative) {
            unstaged.push(crate::path_identity::encode(raw));
            continue;
        }
        match before_value {
            Some((oid, mode)) => {
                live_index.add(&index_entry(raw.clone(), *oid, *mode)).map_err(git_error)?;
            }
            None => match live_index.remove_path(relative) {
                Ok(()) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_error(error)),
            },
        }
    }
    if live_index.write().is_err() {
        for (raw, _, _) in &pending {
            unstaged.push(crate::path_identity::encode(raw));
        }
    }
    Ok(unstaged)
}

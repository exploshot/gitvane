use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use git2::{ErrorCode, FileMode, Oid, Reference, Repository, Signature};
use shared_errors::{DiscardRejection, Error};
use shared_types::{
    DiscardCleanupReport, DiscardFileEntry, DiscardFileState, DiscardListing, DiscardManifest,
    DiscardOperation, DiscardPayload, DiscardRestoreOutcome, DiscardRestoreStatus, DiscardSide,
    DiscardSummary,
};

use crate::git_environment::GitEnvironmentPolicy;
use crate::ref_ledger::{self, PublishOutcome};
use crate::repository::{git_err, open_repository};

pub(crate) use crate::ref_ledger::unix_now;

pub const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";
pub const DISCARD_FORMAT_VERSION: u32 = 1;
pub const DISCARD_RETENTION_SECONDS: i64 = 14 * 24 * 60 * 60;
pub const DISCARD_MAX_REPO_BYTES: u64 = 500 * 1024 * 1024;
pub const DISCARD_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const DISCARD_RETENTION_DAYS: u32 = 14;
const MAX_DISCARD_ENTRIES: usize = 2_000;

const OPERATION: &str = "discard";
const MANIFEST_ENTRY: &str = "manifest.json";
const OBJECTS_ENTRY: &str = "o";
const SIGNATURE_NAME: &str = "gitvane";
const SIGNATURE_EMAIL: &str = "gitvane@localhost";
const COMMIT_MESSAGE: &str = "discard entry";
const SYMLINK_MODE: u32 = 0o120_000;
const EXECUTABLE_MODE: u32 = 0o100_755;
const REGULAR_MODE: u32 = 0o100_644;
const NO_WORKDIR: &str = "repository has no working directory";
const PATH_TRAVERSAL: &str = "restore path would write through a symlinked parent";
const INVALID_SYMLINK_CONTENT: &str = "stored symlink target is not valid UTF-8";

static RESTORE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub(crate) enum ContentSource {
    ExistingBlob { oid: Oid, mode: u32 },
    WorkdirFile { absolute: PathBuf, mode: u32 },
    Bytes { bytes: Vec<u8>, mode: u32 },
}

pub(crate) struct PendingDiscardFile {
    pub path: String,
    pub side: DiscardSide,
    pub original: ContentSource,
    pub baseline: Option<ContentSource>,
}

pub(crate) fn git_mode_for(executable: bool, symlink: bool) -> u32 {
    if symlink {
        SYMLINK_MODE
    } else if executable {
        EXECUTABLE_MODE
    } else {
        REGULAR_MODE
    }
}

#[cfg(unix)]
pub(crate) fn disk_mode(metadata: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    if metadata.file_type().is_symlink() {
        return SYMLINK_MODE;
    }
    git_mode_for(metadata.permissions().mode() & 0o111 != 0, false)
}

#[cfg(not(unix))]
pub(crate) fn disk_mode(_metadata: &std::fs::Metadata) -> u32 {
    REGULAR_MODE
}

fn git_error(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn rejected(reason: DiscardRejection) -> Error {
    Error::Discard { reason: Box::new(reason) }
}

fn parse_oid(value: &str) -> Result<Oid, Error> {
    crate::validation::validated_oid(value)
}

/// Captures the pre-operation content of `files` into a single discard
/// ledger entry under a private ref, before the caller performs the
/// destructive mutation. Returns `None` when there is nothing to save.
pub(crate) fn capture_discard(
    repo: &Repository,
    operation: DiscardOperation,
    files: Vec<PendingDiscardFile>,
    ignored_paths: Vec<String>,
    now: i64,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    if files.is_empty() {
        return Ok(None);
    }
    let mut entries = Vec::with_capacity(files.len());
    let mut oversized_paths = Vec::new();
    let mut used_oids: BTreeMap<Oid, ()> = BTreeMap::new();
    let mut total_bytes: u64 = 0;

    for file in files {
        match build_entry(repo, &file, &mut total_bytes)? {
            Some(entry) => {
                used_oids.insert(parse_oid(&entry.original.oid)?, ());
                if let Some(baseline) = &entry.baseline {
                    used_oids.insert(parse_oid(&baseline.oid)?, ());
                }
                entries.push(entry);
            }
            None => oversized_paths.push(file.path),
        }
    }

    if entries.is_empty() {
        return Ok(None);
    }
    cleanup_discards_in(repo, now, environment)?;

    let mut objects_builder = repo.treebuilder(None).map_err(git_error)?;
    for oid in used_oids.keys() {
        objects_builder.insert(oid.to_string(), *oid, FileMode::Blob.into()).map_err(git_error)?;
    }
    let objects_tree_oid = objects_builder.write().map_err(git_error)?;

    let id = ref_ledger::next_sequence(repo, DISCARD_REF_PREFIX)?.to_string();
    let manifest = DiscardManifest {
        format_version: DISCARD_FORMAT_VERSION,
        id: id.clone(),
        operation,
        created_at: now,
        total_bytes,
        payload: DiscardPayload::Files { entries },
        ignored_paths,
        oversized_paths,
    };
    write_ledger_entry(repo, &manifest, Some(objects_tree_oid))?;
    Ok(Some(id))
}

/// Registers an on-disk backup (the merge-abort backup `merge_discard.rs`
/// already writes) in the discard ledger for listing, aging out and
/// cleanup, without duplicating the backup's own content into git objects.
pub(crate) fn capture_external_discard(
    repo: &Repository,
    operation: DiscardOperation,
    backup_path: &Path,
    affected_paths: Vec<String>,
    now: i64,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    cleanup_discards_in(repo, now, environment)?;
    let total_bytes = directory_size(backup_path)?;
    let backup_path = backup_path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: "backup path is not valid UTF-8".to_owned() })?
        .to_owned();
    let id = ref_ledger::next_sequence(repo, DISCARD_REF_PREFIX)?.to_string();
    let manifest = DiscardManifest {
        format_version: DISCARD_FORMAT_VERSION,
        id: id.clone(),
        operation,
        created_at: now,
        total_bytes,
        payload: DiscardPayload::External { backup_path, affected_paths },
        ignored_paths: Vec::new(),
        oversized_paths: Vec::new(),
    };
    write_ledger_entry(repo, &manifest, None)?;
    Ok(Some(id))
}

fn directory_size(path: &Path) -> Result<u64, Error> {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let metadata = entry.metadata().map_err(io_error)?;
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    Ok(total)
}

fn write_ledger_entry(
    repo: &Repository,
    manifest: &DiscardManifest,
    objects_tree_oid: Option<Oid>,
) -> Result<(), Error> {
    let manifest_bytes = serde_json::to_vec(manifest)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let manifest_blob = repo.blob(&manifest_bytes).map_err(git_error)?;

    let mut root_builder = repo.treebuilder(None).map_err(git_error)?;
    root_builder.insert(MANIFEST_ENTRY, manifest_blob, FileMode::Blob.into()).map_err(git_error)?;
    if let Some(objects_tree_oid) = objects_tree_oid {
        root_builder
            .insert(OBJECTS_ENTRY, objects_tree_oid, FileMode::Tree.into())
            .map_err(git_error)?;
    }
    let root_tree_oid = root_builder.write().map_err(git_error)?;
    let root_tree = repo.find_tree(root_tree_oid).map_err(git_error)?;

    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).map_err(git_error)?;
    let commit_oid = repo
        .commit(None, &signature, &signature, COMMIT_MESSAGE, &root_tree, &[])
        .map_err(git_error)?;

    let ref_name = format!("{DISCARD_REF_PREFIX}{}", manifest.id);
    if !Reference::is_valid_name(&ref_name) {
        return Err(rejected(DiscardRejection::InvalidEntryId { id: manifest.id.clone() }));
    }
    match ref_ledger::publish_entry(repo, &ref_name, commit_oid, COMMIT_MESSAGE)? {
        PublishOutcome::Published => Ok(()),
        PublishOutcome::Collision => {
            Err(rejected(DiscardRejection::RefCollision { ref_name: ref_name.clone() }))
        }
    }
}

fn build_entry(
    repo: &Repository,
    file: &PendingDiscardFile,
    total_bytes: &mut u64,
) -> Result<Option<DiscardFileEntry>, Error> {
    let Some((original, original_size)) = resolve_source(repo, &file.original)? else {
        return Ok(None);
    };
    let baseline = match &file.baseline {
        Some(source) => match resolve_source(repo, source)? {
            Some((state, size)) => {
                *total_bytes = total_bytes.saturating_add(size);
                Some(state)
            }
            None => return Ok(None),
        },
        None => None,
    };
    *total_bytes = total_bytes.saturating_add(original_size);
    Ok(Some(DiscardFileEntry { path: file.path.clone(), side: file.side, original, baseline }))
}

fn resolve_source(
    repo: &Repository,
    source: &ContentSource,
) -> Result<Option<(DiscardFileState, u64)>, Error> {
    let (oid, mode, size) = match source {
        ContentSource::ExistingBlob { oid, mode } => {
            let (size, _) = repo.odb().and_then(|odb| odb.read_header(*oid)).map_err(git_error)?;
            (*oid, *mode, size as u64)
        }
        ContentSource::WorkdirFile { absolute, mode } => {
            let metadata = std::fs::symlink_metadata(absolute).map_err(io_error)?;
            let size = metadata.len();
            if size > DISCARD_MAX_FILE_BYTES {
                return Ok(None);
            }
            let oid = repo.blob_path(absolute).map_err(git_error)?;
            (oid, *mode, size)
        }
        ContentSource::Bytes { bytes, mode } => {
            let size = bytes.len() as u64;
            if size > DISCARD_MAX_FILE_BYTES {
                return Ok(None);
            }
            let oid = repo.blob(bytes).map_err(git_error)?;
            (oid, *mode, size)
        }
    };
    if size > DISCARD_MAX_FILE_BYTES {
        return Ok(None);
    }
    Ok(Some((DiscardFileState { mode, oid: oid.to_string(), symlink: mode == SYMLINK_MODE }, size)))
}

// see NGG-4365: id is already known at every call site (the ref_ledger
// listing parsed it, or the caller received it as an argument), so the
// manifest no longer re-derives it from the ref name.
fn read_manifest(
    repo: &Repository,
    reference: &Reference<'_>,
    id: &str,
) -> Result<DiscardManifest, Error> {
    let commit = reference.peel_to_commit().map_err(git_error)?;
    let tree = commit.tree().map_err(git_error)?;
    let entry = tree.get_name(MANIFEST_ENTRY).ok_or_else(|| {
        rejected(DiscardRejection::CorruptManifest {
            id: id.to_owned(),
            detail: "manifest.json entry missing".to_owned(),
        })
    })?;
    let blob = repo.find_blob(entry.id()).map_err(git_error)?;
    let manifest: DiscardManifest = serde_json::from_slice(blob.content()).map_err(|error| {
        rejected(DiscardRejection::CorruptManifest { id: id.to_owned(), detail: error.to_string() })
    })?;
    if manifest.format_version != DISCARD_FORMAT_VERSION {
        return Err(rejected(DiscardRejection::CorruptManifest {
            id: id.to_owned(),
            detail: format!(
                "ledger entry format_version {} is not {DISCARD_FORMAT_VERSION}",
                manifest.format_version
            ),
        }));
    }
    Ok(manifest)
}

fn payload_paths(payload: &DiscardPayload) -> Vec<String> {
    match payload {
        DiscardPayload::Files { entries } => {
            entries.iter().map(|entry| entry.path.clone()).collect()
        }
        DiscardPayload::External { affected_paths, .. } => affected_paths.clone(),
    }
}

fn summarize(manifest: &DiscardManifest) -> DiscardSummary {
    DiscardSummary {
        id: manifest.id.clone(),
        operation: manifest.operation,
        created_at: manifest.created_at,
        paths: payload_paths(&manifest.payload),
        byte_size: manifest.total_bytes,
        ignored_paths: manifest.ignored_paths.clone(),
        oversized_paths: manifest.oversized_paths.clone(),
    }
}

/// Evicts entries past the retention window or byte budget, oldest
/// first, only when a new discard is saved, never from a read. An
/// unreadable or newer-format entry is kept and reported, not deleted.
pub fn cleanup_discards(
    repo_path: &str,
    now: i64,
    environment: GitEnvironmentPolicy,
) -> Result<DiscardCleanupReport, Error> {
    let repo = open_repository(repo_path)?;
    cleanup_discards_in(&repo, now, environment)
}

fn cleanup_discards_in(
    repo: &Repository,
    now: i64,
    environment: GitEnvironmentPolicy,
) -> Result<DiscardCleanupReport, Error> {
    let mut aged: Vec<((DiscardManifest, Reference<'_>), i64, u64)> = Vec::new();
    let mut unreadable_entries = Vec::new();
    for entry in ref_ledger::all_entries(repo, DISCARD_REF_PREFIX, MAX_DISCARD_ENTRIES)? {
        match read_manifest(repo, &entry.reference, &entry.id) {
            Ok(manifest) => {
                let created_at = manifest.created_at;
                let total_bytes = manifest.total_bytes;
                aged.push(((manifest, entry.reference), created_at, total_bytes));
            }
            Err(_) => unreadable_entries.push(entry.id),
        }
    }

    let (expired, _kept) =
        ref_ledger::partition_expired(aged, now, DISCARD_RETENTION_SECONDS, DISCARD_MAX_REPO_BYTES);
    let mut removed_entries = 0usize;
    let mut removed_bytes = 0u64;
    for (manifest, reference) in expired {
        evict(repo, &reference, &manifest, environment)?;
        removed_entries += 1;
        removed_bytes = removed_bytes.saturating_add(manifest.total_bytes);
    }

    Ok(DiscardCleanupReport { removed_entries, removed_bytes, unreadable_entries })
}

fn evict(
    repo: &Repository,
    reference: &Reference<'_>,
    manifest: &DiscardManifest,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    if let DiscardPayload::External { backup_path, .. } = &manifest.payload {
        match std::fs::remove_dir_all(backup_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    crate::ref_transaction::delete_reference(repo, reference, environment)
}

/// Pure read: never deletes, ages out or writes anything, so opening the
/// ledger to look at it can never race with, or be mistaken for, the save
/// that actually prunes it.
pub fn list_discards(repo_path: &str) -> Result<DiscardListing, Error> {
    let repo = open_repository(repo_path)?;
    let mut summaries = Vec::new();
    let mut unreadable_entries = Vec::new();
    let mut used = 0u64;
    for entry in ref_ledger::all_entries(&repo, DISCARD_REF_PREFIX, MAX_DISCARD_ENTRIES)? {
        match read_manifest(&repo, &entry.reference, &entry.id) {
            Ok(manifest) => {
                used = used.saturating_add(manifest.total_bytes);
                summaries.push(summarize(&manifest));
            }
            Err(_) => unreadable_entries.push(entry.id),
        }
    }
    summaries.sort_by(|left, right| right.created_at.cmp(&left.created_at));
    Ok(DiscardListing {
        entries: summaries,
        budget_bytes_used: used,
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
    let manifest = read_manifest(&repo, &reference, id)?;
    evict(&repo, &reference, &manifest, environment)
}

/// Unconditionally removes every saved discard, readable or not: history
/// purge finalize calls this first, since a discard can hold any past
/// snapshot and the reachability check must never see one. Returns the count.
pub(crate) fn delete_all_discards(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<usize, Error> {
    let mut removed = 0usize;
    for entry in ref_ledger::all_entries(repo, DISCARD_REF_PREFIX, MAX_DISCARD_ENTRIES)? {
        match read_manifest(repo, &entry.reference, &entry.id) {
            Ok(manifest) => evict(repo, &entry.reference, &manifest, environment)?,
            Err(_) => {
                crate::ref_transaction::delete_reference(repo, &entry.reference, environment)?
            }
        }
        removed += 1;
    }
    Ok(removed)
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

pub fn restore_discard(repo_path: &str, id: &str) -> Result<DiscardRestoreOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let reference = find_entry_ref(&repo, id)?;
    let manifest = read_manifest(&repo, &reference, id)?;
    let (restored, conflicted) = match &manifest.payload {
        DiscardPayload::Files { entries } => restore_files(&repo, entries)?,
        DiscardPayload::External { backup_path, .. } => {
            return Err(rejected(DiscardRejection::ManualRestoreRequired {
                id: id.to_owned(),
                backup_path: backup_path.clone(),
            }));
        }
    };
    if restored.is_empty() && conflicted.is_empty() {
        return Err(rejected(DiscardRejection::NothingToRestore { id: id.to_owned() }));
    }
    let status = if conflicted.is_empty() {
        DiscardRestoreStatus::Applied
    } else {
        DiscardRestoreStatus::Conflicted
    };
    Ok(DiscardRestoreOutcome {
        id: id.to_owned(),
        status,
        restored_paths: restored,
        conflicted_paths: conflicted,
    })
}

fn restore_files(
    repo: &Repository,
    entries: &[DiscardFileEntry],
) -> Result<(Vec<String>, Vec<String>), Error> {
    let mut restored = Vec::new();
    let mut conflicted = Vec::new();
    let mut index = repo.index().map_err(git_error)?;
    let mut index_dirty = false;

    for entry in entries {
        match entry.side {
            DiscardSide::Staged => {
                let relative = crate::validation::validated_path(&entry.path)?;
                let current = index.get_path(&relative, 0);
                if !baseline_matches_index(&entry.baseline, current.as_ref()) {
                    conflicted.push(entry.path.clone());
                    continue;
                }
                apply_staged_entry(&mut index, &entry.path, &entry.original)?;
                index_dirty = true;
                restored.push(entry.path.clone());
            }
            DiscardSide::Unstaged | DiscardSide::Untracked => {
                let target = secure_restore_target(repo, &entry.path)?;
                if !baseline_matches_disk(repo, &entry.baseline, &target)? {
                    conflicted.push(entry.path.clone());
                    continue;
                }
                write_original_to_disk(repo, &entry.original, &target)?;
                restored.push(entry.path.clone());
            }
        }
    }
    if index_dirty {
        index.write().map_err(git_error)?;
    }
    Ok((restored, conflicted))
}

fn baseline_matches_index(
    baseline: &Option<DiscardFileState>,
    current: Option<&git2::IndexEntry>,
) -> bool {
    match (baseline, current) {
        (None, None) => true,
        (None, Some(_)) | (Some(_), None) => false,
        (Some(expected), Some(current)) => {
            let Ok(expected_oid) = parse_oid(&expected.oid) else { return false };
            current.id == expected_oid && current.mode == expected.mode
        }
    }
}

fn baseline_matches_disk(
    repo: &Repository,
    baseline: &Option<DiscardFileState>,
    target: &Path,
) -> Result<bool, Error> {
    let current = match std::fs::symlink_metadata(target) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error(error)),
    };
    match (baseline, current) {
        (None, None) => Ok(true),
        (None, Some(_)) | (Some(_), None) => Ok(false),
        (Some(expected), Some(metadata)) => {
            let Ok(expected_oid) = parse_oid(&expected.oid) else { return Ok(false) };
            if disk_mode(&metadata) != expected.mode {
                return Ok(false);
            }
            if !metadata.is_file() && !metadata.file_type().is_symlink() {
                return Ok(false);
            }
            let current_oid = repo.blob_path(target).map_err(git_error)?;
            Ok(current_oid == expected_oid)
        }
    }
}

fn apply_staged_entry(
    index: &mut git2::Index,
    path: &str,
    state: &DiscardFileState,
) -> Result<(), Error> {
    let relative = crate::validation::validated_path(path)?;
    let path_bytes = relative
        .to_str()
        .ok_or_else(|| Error::Validation { reason: "restore path is not valid UTF-8".to_owned() })?
        .as_bytes()
        .to_vec();
    let entry = git2::IndexEntry {
        ctime: git2::IndexTime::new(0, 0),
        mtime: git2::IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: state.mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: parse_oid(&state.oid)?,
        flags: 0,
        flags_extended: 0,
        path: path_bytes,
    };
    index.add(&entry).map_err(git_error)?;
    Ok(())
}

pub(crate) fn secure_restore_target(repo: &Repository, path: &str) -> Result<PathBuf, Error> {
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;
    let relative = crate::validation::validated_path(path)?;
    let mut components: Vec<_> = relative.components().collect();
    let Some(_final_component) = components.pop() else {
        return Err(Error::Validation { reason: PATH_TRAVERSAL.to_owned() });
    };
    let mut probe = workdir.to_path_buf();
    for component in &components {
        if component.as_os_str().as_encoded_bytes().eq_ignore_ascii_case(b".git") {
            return Err(Error::Validation { reason: PATH_TRAVERSAL.to_owned() });
        }
        probe.push(component);
        match std::fs::symlink_metadata(&probe) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(Error::Validation { reason: PATH_TRAVERSAL.to_owned() }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(workdir.join(relative))
}

fn write_original_to_disk(
    repo: &Repository,
    state: &DiscardFileState,
    target: &Path,
) -> Result<(), Error> {
    let blob = repo.find_blob(parse_oid(&state.oid)?).map_err(git_error)?;
    let parent =
        target.parent().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;
    std::fs::create_dir_all(parent).map_err(io_error)?;
    let counter = RESTORE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!(".ngg-discard-restore-{}-{counter}", std::process::id());
    let temp_path = parent.join(temp_name);
    if state.symlink {
        let text = std::str::from_utf8(blob.content())
            .map_err(|_| Error::Validation { reason: INVALID_SYMLINK_CONTENT.to_owned() })?;
        create_symlink(text, &temp_path)?;
    } else {
        write_regular_file(&temp_path, blob.content(), state.mode)?;
    }
    std::fs::rename(&temp_path, target).map_err(|error| {
        let _ = std::fs::remove_file(&temp_path);
        io_error(error)
    })
}

#[cfg(unix)]
fn create_symlink(target: &str, link: &Path) -> Result<(), Error> {
    std::os::unix::fs::symlink(target, link).map_err(io_error)
}

#[cfg(not(unix))]
fn create_symlink(_target: &str, _link: &Path) -> Result<(), Error> {
    Err(Error::Validation { reason: "symlink restore is unsupported on this platform".to_owned() })
}

#[cfg(unix)]
fn write_regular_file(path: &Path, content: &[u8], mode: u32) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, content).map_err(io_error)?;
    let permissions =
        std::fs::Permissions::from_mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 });
    std::fs::set_permissions(path, permissions).map_err(io_error)
}

#[cfg(not(unix))]
fn write_regular_file(path: &Path, content: &[u8], _mode: u32) -> Result<(), Error> {
    std::fs::write(path, content).map_err(io_error)
}

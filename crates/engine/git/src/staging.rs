use crate::checkout_filters::guarded_checkout;
use crate::index_lock_retry::{IndexAttempt, SystemIndexLockWait, retry_index_lock};
use crate::open_change::IndexLock;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use git2::{
    ApplyLocation, ApplyOptions, Commit, Delta, Diff, DiffDelta, DiffFile, DiffOptions, FileMode,
    Index, Oid, Patch, Repository,
};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{DiscardCaptureOutcome, DiscardOperation, HunkLineSelection, HunkSelection};

use crate::{
    GitEnvironmentPolicy,
    diff::{live_diff, patch_identity, selected_delta_index, selection_id},
    discard::{DiscardRequest, Files, capture_around, standing},
    external_filter::{
        FilterUse, commit_index, comparing_edits, require_editable_form, with_clean_filters,
        with_filters,
    },
    index_add::{AddOptions, add_to_index, remove_from_index},
    merge_cleanup::is_hidden,
    patch::{hunk_range, matching_hunks},
    pathspecs::Pathspec,
    repository::{git_err, open_repository},
    reset::diff_paths,
    validation::{validated_index_entry_path, validated_pathspec, validated_repo_path},
};

const INDEX_WRITE: &str = "index_write";
const INDEX_STAGE_MASK: u16 = 0x3000;
const UNMERGED_PATH: &str = "path is unmerged";
const RESTORE_PATHS_REQUIRED: &str = "restore requires at least one path";
const UNSUPPORTED_PARTIAL: &str = "a part of this file cannot be chosen: it has to be a regular \
    text file, not binary, a link or an LFS file, with the same name and mode; stage the whole file";
const SNAPSHOT_IO: &str = "selection_snapshot";
const INVALID_SNAPSHOT_PATH: &str = "index path is not a safe repository-relative path";
const INVALID_PAYLOAD: &str = "selection must be a lowercase hexadecimal SHA-1 identity";
const INVALID_LINE_SELECTION: &str =
    "line selection must name distinct addition or deletion lines that exist in the hunk";
const UNTERMINATED_LINE: &str =
    "line selection would leave a line without its newline before further content";
const CONTEXT_ORIGIN: char = ' ';
const ADDITION_ORIGIN: char = '+';
const DELETION_ORIGIN: char = '-';
const NEWLINE: u8 = b'\n';
const INVALIDATED_STAT_TIME: i32 = 0;
const INVALIDATED_STAT_NANOSECONDS: u32 = 0;
const GITIGNORE_FILE: &str = ".gitignore";
const GITIGNORE_MAX_BYTES: usize = 1024 * 1024;
const GITIGNORE_ANCHOR: char = '/';
const GITIGNORE_ESCAPE: char = '\\';
const GITIGNORE_ESCAPED: [char; 8] = ['\\', '#', '!', '[', ']', '*', '?', ' '];
const READ_GITIGNORE: &str = "read_gitignore";
const WRITE_GITIGNORE: &str = "write_gitignore";
const GITIGNORE_WORKDIR_REQUIRED: &str = "repository must have a working directory";
const GITIGNORE_LINE_BREAK_PATH: &str = "Git ignore patterns cannot contain line breaks";
const GITIGNORE_SYMLINK: &str = "gitignore is a symlink";
const GITIGNORE_LOCK_FILE: &str = "gitvane-gitignore.lock";
const GITIGNORE_LOCK_MODE: u32 = 0o600;
const LOCK_GITIGNORE: &str = "lock_gitignore";
const PATHSPEC_DIRECTORY_MARKER: char = '/';
const INDEX_STAGES: [i32; 4] = [0, 1, 2, 3];

type IndexEntryStates = BTreeMap<(Vec<u8>, u16), (Oid, u32)>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagePathspecOutcome {
    pub paths: Vec<String>,
    pub warnings: Vec<StagePathspecWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StagePathspecWarning {
    EmbeddedRepository { path: String },
}

pub fn stage_file(repo_path: &str, path: &str) -> Result<(), Error> {
    stage_file_with_retry(repo_path, path, &mut SystemIndexLockWait, || Ok(()))
}

pub fn stage_file_with_retry(
    repo_path: &str,
    path: &str,
    policy: &mut SystemIndexLockWait,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    retry_index_lock(repo_path, policy, &checkpoint, || {
        let target = validated_index_entry_path(&repo, path)?;
        let relative = crate::validation::validated_path(path)?;

        match std::fs::symlink_metadata(target) {
            Ok(metadata) => {
                checkpoint()?;
                let Some((mut index, lock)) = IndexLock::try_take(&repo, INDEX_WRITE)? else {
                    return Ok(IndexAttempt::Locked);
                };
                let options = AddOptions { force: !metadata.is_dir(), intent_to_add: false };
                let named = vec![Pathspec::literal(path, &relative)];
                add_to_index(&repo, &mut index, named, options, &checkpoint)?;
                write_index(&repo, lock, ())
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let Some((mut index, lock)) = IndexLock::try_take(&repo, INDEX_WRITE)? else {
                    return Ok(IndexAttempt::Locked);
                };
                let path_bytes = relative.as_os_str().as_bytes();
                if !remove_from_index(&repo, &mut index, path_bytes)?
                    && !is_in_head(&repo, &relative)?
                {
                    return Err(Error::StagePathspecUnmatched { path: path.to_owned() });
                }
                checkpoint()?;
                write_index(&repo, lock, ())
            }
            Err(err) => Err(snapshot_io(err)),
        }
    })
}

fn is_in_head(repo: &Repository, path: &Path) -> Result<bool, Error> {
    let Some(commit) = head_commit(repo)? else {
        return Ok(false);
    };
    let tree = commit.tree().map_err(|error| git_err("head_tree", error))?;
    match tree.get_path(path) {
        Ok(_) => Ok(true),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err("head_tree_path", error)),
    }
}

pub fn unstage_file(repo_path: &str, path: &str) -> Result<(), Error> {
    unstage_file_with_retry(repo_path, path, &mut SystemIndexLockWait, || Ok(()))
}

pub fn unstage_file_with_retry(
    repo_path: &str,
    path: &str,
    policy: &mut SystemIndexLockWait,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    unstage_paths_with_retry(repo_path, &[path.to_owned()], policy, checkpoint).map(|_| ())
}

pub fn unstage_paths_with_retry(
    repo_path: &str,
    paths: &[String],
    policy: &mut SystemIndexLockWait,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    index_paths_with_retry(repo_path, paths, policy, &checkpoint, |repo, index, operands| {
        let mut original = git2::Index::new().map_err(|err| staging_err("index_new", err))?;
        if let Some(commit) = head_commit(repo)? {
            let tree = commit.tree().map_err(|err| staging_err("head_tree", err))?;
            original.read_tree(&tree).map_err(|err| staging_err("index_read_tree", err))?;
        }
        let mut matching_paths = BTreeSet::new();
        for (path, relative) in paths.iter().zip(operands) {
            let covered: Vec<_> = original
                .iter()
                .chain(index.iter())
                .map(|entry| entry.path)
                .filter(|entry| literal_pathspec_covers(relative.as_os_str().as_bytes(), entry))
                .collect();
            if covered.is_empty() {
                return Err(Error::StagePathspecUnmatched { path: path.clone() });
            }
            matching_paths.extend(covered);
        }
        for covered in matching_paths {
            let relative = PathBuf::from(OsStr::from_bytes(&covered));
            match original.get_path(&relative, 0) {
                Some(entry) => index.add(&entry).map_err(|err| staging_err("index_add", err))?,
                None => {
                    index.remove_path(&relative).map_err(|err| staging_err("remove_path", err))?
                }
            }
        }
        checkpoint()?;
        Ok(paths.to_vec())
    })
}

pub fn intent_to_add_paths_with_retry(
    repo_path: &str,
    paths: &[String],
    policy: &mut SystemIndexLockWait,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    index_paths_with_retry(repo_path, paths, policy, &checkpoint, |repo, index, operands| {
        for (path, relative) in paths.iter().zip(operands) {
            if INDEX_STAGES[1..].iter().any(|stage| index.get_path(relative, *stage).is_some()) {
                return Err(Error::Validation { reason: UNMERGED_PATH.to_owned() });
            }
            if ignored_literal_path(repo, index, relative.as_os_str().as_bytes())? {
                return Err(Error::StagePathIgnored { paths: vec![path.clone()] });
            }
        }
        let tracked: BTreeSet<Vec<u8>> = index.iter().map(|entry| entry.path).collect();
        let named =
            paths.iter().zip(operands).map(|(raw, path)| Pathspec::literal(raw, path)).collect();
        let options = AddOptions { force: false, intent_to_add: true };
        add_to_index(repo, index, named, options, &checkpoint)?;
        let marked = index
            .iter()
            .filter(|entry| {
                entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() != 0
                    && !tracked.contains(&entry.path)
            })
            .map(|entry| crate::path_identity::encode(&entry.path))
            .collect();
        Ok(marked)
    })
}

fn embedded_repository_warnings(
    before: &IndexEntryStates,
    after: &IndexEntryStates,
) -> Vec<StagePathspecWarning> {
    after
        .iter()
        .filter(|(key, (_, mode))| {
            *mode == u32::from(FileMode::Commit) && !before.contains_key(*key)
        })
        .map(|((path, _), _)| StagePathspecWarning::EmbeddedRepository {
            path: crate::path_identity::encode(path),
        })
        .collect()
}

pub fn stage_pathspec_with_retry(
    repo_path: &str,
    pathspecs: &[String],
    force: bool,
    policy: &mut SystemIndexLockWait,
    checkpoint: impl Fn() -> Result<(), Error>,
) -> Result<StagePathspecOutcome, Error> {
    let repo = open_repository(repo_path)?;
    retry_index_lock(repo_path, policy, &checkpoint, || {
        let Some((mut index, lock)) = IndexLock::try_take(&repo, INDEX_WRITE)? else {
            return Ok(IndexAttempt::Locked);
        };
        let before = index_entry_states(&index);
        let parsed =
            pathspecs.iter().map(|raw| Pathspec::parse(raw)).collect::<Result<Vec<_>, _>>()?;
        let options = AddOptions { force, intent_to_add: false };
        add_to_index(&repo, &mut index, parsed, options, &checkpoint)?;
        let after = index_entry_states(&index);
        let paths = changed_entry_paths(&before, &after);
        let warnings = embedded_repository_warnings(&before, &after);
        write_index(&repo, lock, StagePathspecOutcome { paths, warnings })
    })
}

fn changed_entry_paths(before: &IndexEntryStates, after: &IndexEntryStates) -> Vec<String> {
    before
        .iter()
        .filter(|(key, state)| after.get(*key) != Some(*state))
        .chain(after.iter().filter(|(key, _)| !before.contains_key(*key)))
        .map(|((path, _), _)| crate::path_identity::encode(path))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn write_index<T>(repo: &Repository, lock: IndexLock, value: T) -> Result<IndexAttempt<T>, Error> {
    commit_index(repo, GitEnvironmentPolicy::ScrubInherited, lock)?;
    Ok(IndexAttempt::Complete(value))
}

fn index_paths_with_retry<T>(
    repo_path: &str,
    paths: &[String],
    policy: &mut SystemIndexLockWait,
    checkpoint: &impl Fn() -> Result<(), Error>,
    apply: impl Fn(&Repository, &mut Index, &[PathBuf]) -> Result<T, Error>,
) -> Result<T, Error> {
    let repo = open_repository(repo_path)?;
    retry_index_lock(repo_path, policy, checkpoint, || {
        let Some((mut index, lock)) = IndexLock::try_take(&repo, INDEX_WRITE)? else {
            return Ok(IndexAttempt::Locked);
        };
        let operands = paths
            .iter()
            .map(|path| {
                validated_index_entry_path(&repo, path)?;
                crate::validation::validated_path(path)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let value = apply(&repo, &mut index, &operands)?;
        write_index(&repo, lock, value)
    })
}

fn literal_pathspec_covers(spec: &[u8], path: &[u8]) -> bool {
    let directory = match spec.strip_suffix(&[PATHSPEC_DIRECTORY_MARKER as u8]) {
        Some(trimmed) => trimmed,
        None => spec,
    };
    path == directory
        || path
            .strip_prefix(directory)
            .is_some_and(|rest| rest.first() == Some(&(PATHSPEC_DIRECTORY_MARKER as u8)))
}

fn index_entry_states(index: &Index) -> IndexEntryStates {
    index
        .iter()
        .map(|entry| ((entry.path, entry.flags & INDEX_STAGE_MASK), (entry.id, entry.mode)))
        .collect()
}

fn ignored_literal_path(repo: &Repository, index: &Index, spec: &[u8]) -> Result<bool, Error> {
    if spec.is_empty() {
        return Ok(false);
    }
    let trimmed = match spec.strip_suffix(&[PATHSPEC_DIRECTORY_MARKER as u8]) {
        Some(trimmed) => trimmed,
        None => spec,
    };
    let relative = Path::new(std::ffi::OsStr::from_bytes(trimmed));
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: GITIGNORE_WORKDIR_REQUIRED.to_string() })?;
    let metadata = match std::fs::symlink_metadata(workdir.join(relative)) {
        Ok(metadata) => metadata,
        Err(err) if crate::validation::is_absent(&err) => {
            return Ok(false);
        }
        Err(err) => return Err(staging_io_err("stage_ignore_metadata", err)),
    };
    let tracked = INDEX_STAGES.iter().any(|stage| index.get_path(relative, *stage).is_some())
        || (metadata.is_dir()
            && index.iter().any(|entry| {
                literal_pathspec_covers(relative.as_os_str().as_bytes(), &entry.path)
            }));
    if tracked {
        return Ok(false);
    }
    repo.status_should_ignore(relative).map_err(|err| staging_err("stage_ignore_check", err))
}

fn gitignore_pattern(path: &[u8]) -> Vec<u8> {
    let mut pattern = Vec::with_capacity(path.len() + GITIGNORE_ANCHOR.len_utf8());
    pattern.push(GITIGNORE_ANCHOR as u8);
    for &byte in path {
        if GITIGNORE_ESCAPED.contains(&char::from(byte)) {
            pattern.push(GITIGNORE_ESCAPE as u8);
        }
        pattern.push(byte);
    }
    pattern
}

pub fn ignore_file(repo_path: &str, path: &str) -> Result<(), Error> {
    ignore_paths(repo_path, &[path.to_owned()])
}

pub fn ignore_paths(repo_path: &str, paths: &[String]) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let mut patterns = Vec::with_capacity(paths.len());
    for path in paths {
        let relative = crate::validation::validated_path(path)?;
        validated_repo_path(&repo, path)?;
        if relative.as_os_str().as_bytes().iter().any(|byte| *byte == b'\n' || *byte == b'\r') {
            return Err(Error::Validation { reason: GITIGNORE_LINE_BREAK_PATH.to_string() });
        }
        patterns.push(gitignore_pattern(relative.as_os_str().as_bytes()));
    }
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: GITIGNORE_WORKDIR_REQUIRED.to_string() })?;
    let gitignore = workdir.join(GITIGNORE_FILE);
    let lock_path = repo.commondir().join(GITIGNORE_LOCK_FILE);
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .mode(GITIGNORE_LOCK_MODE)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|error| Error::Repo {
            operation: LOCK_GITIGNORE,
            path: Some(lock_path.clone()),
            detail: error.to_string(),
        })?;
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).map_err(|error| {
        Error::Repo { operation: LOCK_GITIGNORE, path: Some(lock_path), detail: error.to_string() }
    })?;
    match std::fs::symlink_metadata(&gitignore) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(Error::Validation { reason: GITIGNORE_SYMLINK.to_string() });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Repo {
                operation: READ_GITIGNORE,
                path: Some(gitignore),
                detail: error.to_string(),
            });
        }
    }
    let mut existing = Vec::new();
    match File::open(&gitignore) {
        Ok(file) => {
            file.take((GITIGNORE_MAX_BYTES + 1) as u64).read_to_end(&mut existing).map_err(
                |error| Error::Repo {
                    operation: READ_GITIGNORE,
                    path: Some(gitignore.clone()),
                    detail: error.to_string(),
                },
            )?;
            if existing.len() > GITIGNORE_MAX_BYTES {
                return Err(Error::OutputLimitExceeded {
                    operation: READ_GITIGNORE,
                    limit: GITIGNORE_MAX_BYTES,
                });
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Repo {
                operation: READ_GITIGNORE,
                path: Some(gitignore.clone()),
                detail: error.to_string(),
            });
        }
    }
    let mut updated = existing.clone();
    for pattern in patterns {
        if updated.split(|byte| *byte == NEWLINE).any(|line| line == pattern) {
            continue;
        }
        if !updated.is_empty() && !updated.ends_with(&[NEWLINE]) {
            updated.push(NEWLINE);
        }
        updated.extend_from_slice(&pattern);
        updated.push(NEWLINE);
    }
    if updated == existing {
        return Ok(());
    }
    crate::atomic_write::publish(&gitignore, &updated, false).map_err(|error| Error::Repo {
        operation: WRITE_GITIGNORE,
        path: Some(gitignore),
        detail: error.to_string(),
    })
}

pub fn stage_hunk(repo_path: &str, selection: &HunkSelection) -> Result<(), Error> {
    apply_selection(repo_path, selection, false, false, ApplyLocation::Index, false).map(|_| ())
}

pub fn unstage_hunk(repo_path: &str, selection: &HunkSelection) -> Result<(), Error> {
    apply_selection(repo_path, selection, true, true, ApplyLocation::Index, false).map(|_| ())
}

pub fn restore_paths(
    repo_path: &str,
    paths: &[String],
    confirm_without_backup: bool,
    confirmed_unsaved_paths: &[String],
) -> Result<DiscardCaptureOutcome, Error> {
    if paths.is_empty() {
        return Err(Error::Validation { reason: RESTORE_PATHS_REQUIRED.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    index.read(true).map_err(|err| staging_err("index_read", err))?;
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force().update_index(false).disable_pathspec_match(true);
    let mut entries = BTreeSet::new();
    let mut named_marked = BTreeSet::new();
    for path in paths {
        let spec = validated_pathspec(path)?;
        if !spec.is_empty() {
            validated_index_entry_path(&repo, path)?;
        }
        let covered: Vec<_> = index
            .iter()
            .filter(|entry| spec.is_empty() || literal_pathspec_covers(&spec, &entry.path))
            .filter(|entry| !crate::commit::is_intent_to_add(entry))
            .collect();
        if covered.is_empty() {
            return Err(Error::StagePathspecUnmatched { path: path.clone() });
        }
        if covered.iter().any(|entry| entry.flags & INDEX_STAGE_MASK != 0) {
            return Err(Error::Staging {
                operation: "restore_paths",
                detail: format!("{UNMERGED_PATH}: {path}"),
            });
        }
        for entry in covered {
            if !is_hidden(&entry) {
                entries.insert(entry.path);
            } else if entry.path == spec {
                named_marked.insert(entry.path);
            }
        }
    }
    let differing = changed_against_index(&repo, &index)?;
    entries.retain(|path| differing.contains(path));
    entries.append(&mut named_marked);
    if entries.is_empty() {
        return Ok(DiscardCaptureOutcome::default());
    }
    for entry in &entries {
        checkout.path(entry.as_slice()).map_err(|err| staging_err("restore_paths", err))?;
    }
    let blockers = files_at_parent_paths(&repo, &entries)?;
    for blocker in &blockers {
        checkout.path(*blocker).map_err(|err| staging_err("restore_paths", err))?;
    }
    guarded_checkout(&repo, None, Some(&index), &checkout)?;
    let mut workdir_paths = BTreeSet::new();
    let mut after = Files::new();
    for path in &entries {
        workdir_paths.extend(standing(&repo, path)?);
        workdir_paths.insert(path.clone());
        let entry = index.get_path(Path::new(OsStr::from_bytes(path)), 0);
        after.extend(entry.map(|entry| (path.clone(), (entry.id, entry.mode))));
    }
    let (_, discard) = capture_around(
        &repo,
        DiscardRequest {
            operation: DiscardOperation::Paths,
            workdir_paths,
            staged_paths: BTreeSet::new(),
            after,
            environment: GitEnvironmentPolicy::ScrubInherited,
            confirm_without_backup,
            confirmed_unsaved_paths: confirmed_unsaved_paths.to_vec(),
        },
        || {
            guarded_checkout(&repo, None, Some(&index), &checkout)?.run(|| {
                repo.checkout_index(Some(&mut index), Some(&mut checkout))
                    .map_err(|err| staging_err("restore_paths", err))
            })
        },
    )?;
    Ok(discard)
}

fn changed_against_index(repo: &Repository, index: &Index) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut options = DiffOptions::new();
    options.include_untracked(false).show_binary(true).update_index(false);
    let diff = comparing_edits(repo, GitEnvironmentPolicy::ScrubInherited, || {
        repo.diff_index_to_workdir(Some(index), Some(&mut options))
            .map_err(|err| staging_err("restore_paths_diff", err))
    })?;
    Ok(diff_paths(&diff))
}

fn files_at_parent_paths<'entries>(
    repo: &Repository,
    entries: &'entries BTreeSet<Vec<u8>>,
) -> Result<Vec<&'entries Path>, Error> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: GITIGNORE_WORKDIR_REQUIRED.to_string() })?;
    let parents: BTreeSet<_> = entries
        .iter()
        .flat_map(|entry| Path::new(OsStr::from_bytes(entry)).ancestors().skip(1))
        .collect();
    let mut blockers = Vec::new();
    for parent in parents {
        match std::fs::symlink_metadata(workdir.join(parent)) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => blockers.push(parent),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(snapshot_io(error)),
        }
    }
    Ok(blockers)
}

pub fn discard_hunk(
    repo_path: &str,
    selection: &HunkSelection,
    confirm_without_backup: bool,
) -> Result<DiscardCaptureOutcome, Error> {
    apply_selection(
        repo_path,
        selection,
        false,
        true,
        ApplyLocation::WorkDir,
        confirm_without_backup,
    )
}

pub(crate) fn head_commit(repo: &Repository) -> Result<Option<Commit<'_>>, Error> {
    if let Some((own, _)) = crate::own_head::held(repo)? {
        return own
            .map(|oid| repo.find_commit(oid))
            .transpose()
            .map_err(|err| git_err("head_commit", err));
    }
    match repo.head() {
        Ok(reference) => {
            let commit =
                reference.peel_to_commit().map_err(|err| git_err("head_peel_to_commit", err))?;
            Ok(Some(commit))
        }
        Err(err)
            if err.code() == git2::ErrorCode::UnbornBranch
                || err.code() == git2::ErrorCode::NotFound =>
        {
            Ok(None)
        }
        Err(err) => Err(git_err("head", err)),
    }
}

pub(crate) fn selection_error() -> Error {
    Error::StaleHunkSelection
}

fn unsupported_partial() -> Error {
    Error::Staging { operation: "unsupported_partial", detail: UNSUPPORTED_PARTIAL.to_string() }
}

fn side_is_lfs_pointer(repo: &Repository, file: &DiffFile<'_>) -> Result<bool, Error> {
    if !file.exists() || !file.is_valid_id() {
        return Ok(false);
    }
    let odb = repo.odb().map_err(|error| git_err("lfs_partial_odb", error))?;
    Ok(crate::lfs_pointer::committed_pointer(&odb, file.id())?.is_some())
}

fn apply_selection(
    repo_path: &str,
    selection: &HunkSelection,
    staged: bool,
    reverse: bool,
    location: ApplyLocation,
    confirm_without_backup: bool,
) -> Result<DiscardCaptureOutcome, Error> {
    if selection.id.len() != crate::validation::SHA1_OID_HEX_LEN
        || !selection.id.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::Validation { reason: INVALID_PAYLOAD.to_string() });
    }
    let repo = open_repository(repo_path)?;
    let before = snapshot(&repo)?;
    let diff = live_diff(&repo, staged, false)?;
    let (file_index, hunk_index) = find_selection(&repo, &before, &diff, selection, staged)?;
    let delta = diff.get_delta(file_index).ok_or_else(selection_error)?;
    let one_sided = matches!(location, ApplyLocation::Index) && is_one_sided(delta.status());
    let present =
        if delta.status() == Delta::Deleted { delta.old_file() } else { delta.new_file() };
    let comparable = one_sided
        || (delta.status() == Delta::Modified
            && delta.old_file().path_bytes() == delta.new_file().path_bytes()
            && delta.old_file().mode() == delta.new_file().mode());
    if !comparable
        || !matches!(present.mode(), FileMode::Blob | FileMode::BlobExecutable)
        || delta.old_file().is_binary()
        || delta.new_file().is_binary()
        || side_is_lfs_pointer(&repo, &delta.old_file())?
        || side_is_lfs_pointer(&repo, &delta.new_file())?
    {
        return Err(unsupported_partial());
    }
    let path =
        present.path_bytes().map(crate::path_identity::encode).ok_or_else(unsupported_partial)?;
    validated_repo_path(&repo, &path)?;
    if !staged && matches!(location, ApplyLocation::Index) {
        require_editable_form(&repo, present.path().ok_or_else(unsupported_partial)?)?;
    }
    if !one_sided || (!staged && delta.status() != Delta::Deleted) {
        validate_partial_path(&repo, &path)?;
    }
    let patch = Patch::from_diff(&diff, file_index)
        .map_err(|err| staging_err("selection_patch", err))?
        .ok_or_else(unsupported_partial)?;
    let context = PartialContext {
        repo: &repo,
        path: &path,
        staged,
        reverse,
        location,
        before,
        confirm_without_backup,
    };
    if one_sided {
        return apply_one_sided(&context, &delta, &patch, hunk_index, &selection.lines);
    }
    if matches!(location, ApplyLocation::WorkDir)
        && let Some(sides) = worktree_form_sides(&context, &delta, &patch)?
    {
        return discard_in_worktree_form(&context, &sides, hunk_index, &selection.lines);
    }
    match &selection.lines {
        HunkLineSelection::WholeHunk => apply_whole_hunk(&context, &delta, &patch, hunk_index),
        HunkLineSelection::Lines { line_indices } => {
            apply_line_selection(&context, &delta, &patch, hunk_index, line_indices)
        }
    }
}

#[derive(Clone, Copy)]
struct PartialContext<'repo> {
    repo: &'repo Repository,
    path: &'repo str,
    staged: bool,
    reverse: bool,
    location: ApplyLocation,
    before: Oid,
    confirm_without_backup: bool,
}

fn apply_whole_hunk(
    context: &PartialContext<'_>,
    delta: &DiffDelta<'_>,
    patch: &Patch<'_>,
    hunk_index: usize,
) -> Result<DiscardCaptureOutcome, Error> {
    let PartialContext { repo, path, staged, reverse, location, before, confirm_without_backup } =
        *context;
    let (hunk, _) = patch.hunk(hunk_index).map_err(|err| staging_err("selection_hunk", err))?;
    let selected_range = if reverse {
        (hunk.new_start(), hunk.new_lines(), hunk.old_start(), hunk.old_lines())
    } else {
        hunk_range(&hunk)
    };
    let selected_diff = live_diff(repo, staged, reverse)?;
    let selected_index =
        selected_delta_index(&selected_diff, Some(path))?.ok_or_else(unsupported_partial)?;
    let selected_delta = selected_diff.get_delta(selected_index).ok_or_else(unsupported_partial)?;
    if selected_delta.old_file().path_bytes() != delta.old_file().path_bytes()
        || selected_delta.new_file().path_bytes() != delta.new_file().path_bytes()
    {
        return Err(unsupported_partial());
    }
    let selected_patch = Patch::from_diff(&selected_diff, selected_index)
        .map_err(|err| staging_err("selected_patch", err))?
        .ok_or_else(unsupported_partial)?;
    let matched = matching_hunks(&selected_patch, selected_range)
        .map_err(|err| staging_err("selected_hunk", err))?;
    if matched != 1 {
        return Err(unsupported_partial());
    }
    let mut options = ApplyOptions::new();
    options.delta_callback(|candidate| {
        candidate.is_some_and(|candidate| {
            candidate.old_file().path_bytes() == delta.old_file().path_bytes()
                && candidate.new_file().path_bytes() == delta.new_file().path_bytes()
        })
    });
    options.hunk_callback(|hunk| hunk.is_some_and(|hunk| hunk_range(&hunk) == selected_range));
    if before != snapshot(repo)? {
        return Err(selection_error());
    }
    if matches!(location, ApplyLocation::WorkDir) {
        return discard_selected_diff(
            repo,
            path,
            &selected_diff,
            &mut options,
            &before,
            confirm_without_backup,
        );
    }
    let (base, target) = partial_sides(repo, delta, staged, reverse, path)?;
    let hunks = read_hunks(patch, reverse)?;
    if recompose(&base, &hunks, &changed_masks(&hunks), reverse)? != target {
        return Err(selection_error());
    }
    let mut masks = unchanged_masks(&hunks);
    let selected = hunks.get(hunk_index).ok_or_else(selection_error)?;
    let slot = masks.get_mut(hunk_index).ok_or_else(selection_error)?;
    *slot = selected.lines.iter().map(|(origin, _)| *origin != CONTEXT_ORIGIN).collect();
    let content = recompose(&base, &hunks, &masks, reverse)?;
    write_partial_index(repo, path, &content).map(|()| DiscardCaptureOutcome::default())
}

fn is_one_sided(status: Delta) -> bool {
    matches!(status, Delta::Added | Delta::Untracked | Delta::Deleted)
}

fn apply_one_sided(
    context: &PartialContext<'_>,
    delta: &DiffDelta<'_>,
    patch: &Patch<'_>,
    hunk_index: usize,
    selection: &HunkLineSelection,
) -> Result<DiscardCaptureOutcome, Error> {
    let PartialContext { repo, path, staged, reverse, before, .. } = *context;
    let created = delta.status() != Delta::Deleted;
    let present = if created { delta.new_file() } else { delta.old_file() };
    let bytes = if staged || !created {
        blob_content(repo, &present)?
    } else {
        cleaned_content(repo, path)?
    };
    if crate::lfs_pointer::parse_lfs_pointer(&bytes).is_some() {
        return Err(unsupported_partial());
    }
    let (old, new) = if created { (Vec::new(), bytes) } else { (bytes, Vec::new()) };
    let (base, target) = if reverse { (new, old) } else { (old, new) };
    let hunks = read_hunks(patch, reverse)?;
    if recompose(&base, &hunks, &changed_masks(&hunks), reverse)? != target {
        return Err(unsupported_partial());
    }
    let mut masks = unchanged_masks(&hunks);
    let mask = chosen_mask(hunks.get(hunk_index).ok_or_else(selection_error)?, selection)?;
    *masks.get_mut(hunk_index).ok_or_else(selection_error)? = mask;
    let content = recompose(&base, &hunks, &masks, reverse)?;
    let gone = content.is_empty() && created == reverse;
    let relative = crate::validation::validated_path(path)?;
    let plain =
        delta.status() == Delta::Untracked && !crate::status::Conventions::read(repo)?.file_mode;
    let mode = if plain { FileMode::Blob } else { present.mode() };
    let Some((mut index, lock)) = IndexLock::try_take(repo, INDEX_WRITE)? else {
        return Err(Error::WorktreeLockedByAgent {
            worktree_path: repo.path().display().to_string(),
        });
    };
    if before != snapshot(repo)? {
        return Err(selection_error());
    }
    if gone {
        index.remove_path(&relative).map_err(|err| staging_err("remove_path", err))?;
    } else {
        let unread = git2::IndexTime::new(INVALIDATED_STAT_TIME, INVALIDATED_STAT_NANOSECONDS);
        let entry = git2::IndexEntry {
            ctime: unread,
            mtime: unread,
            dev: 0,
            ino: 0,
            mode: u32::from(mode),
            uid: 0,
            gid: 0,
            file_size: u32::try_from(content.len()).map_err(|_| unsupported_partial())?,
            id: repo.blob(&content).map_err(|err| staging_err("partial_blob_write", err))?,
            flags: 0,
            flags_extended: 0,
            path: relative.as_os_str().as_bytes().to_vec(),
        };
        index.add(&entry).map_err(|err| staging_err("index_add", err))?;
    }
    commit_index(repo, GitEnvironmentPolicy::ScrubInherited, lock)
        .map(|()| DiscardCaptureOutcome::default())
}

fn cleaned_content(repo: &Repository, path: &str) -> Result<Vec<u8>, Error> {
    let working = std::fs::read(validated_repo_path(repo, path)?).map_err(snapshot_io)?;
    let relative = crate::validation::validated_path(path)?;
    with_clean_filters(repo, GitEnvironmentPolicy::ScrubInherited, || {
        repo.filter_to_odb(&relative, &working).map_err(|err| staging_err("partial_clean", err))
    })
}

fn chosen_mask(hunk: &HunkPatch, selection: &HunkLineSelection) -> Result<Vec<bool>, Error> {
    match selection {
        HunkLineSelection::WholeHunk => {
            Ok(hunk.lines.iter().map(|(origin, _)| *origin != CONTEXT_ORIGIN).collect())
        }
        HunkLineSelection::Lines { line_indices } => selected_mask(hunk, line_indices),
    }
}

fn invalid_line_selection() -> Error {
    Error::Validation { reason: INVALID_LINE_SELECTION.to_string() }
}

fn unterminated_line() -> Error {
    Error::Validation { reason: UNTERMINATED_LINE.to_string() }
}

struct HunkPatch {
    begin: usize,
    end: usize,
    other_begin: usize,
    lines: Vec<(char, Vec<u8>)>,
}

fn apply_line_selection(
    context: &PartialContext<'_>,
    delta: &DiffDelta<'_>,
    patch: &Patch<'_>,
    hunk_index: usize,
    line_indices: &[u32],
) -> Result<DiscardCaptureOutcome, Error> {
    let PartialContext { repo, path, staged, reverse, location, before, confirm_without_backup } =
        *context;
    let (base, target) = partial_sides(repo, delta, staged, reverse, path)?;
    let hunks = read_hunks(patch, reverse)?;
    if recompose(&base, &hunks, &changed_masks(&hunks), reverse)? != target {
        return Err(selection_error());
    }
    let hunk = hunks.get(hunk_index).ok_or_else(selection_error)?;
    let mask = selected_mask(hunk, line_indices)?;
    let mut masks = unchanged_masks(&hunks);
    let slot = masks.get_mut(hunk_index).ok_or_else(selection_error)?;
    *slot = mask;
    let content = recompose(&base, &hunks, &masks, reverse)?;
    if matches!(location, ApplyLocation::WorkDir) {
        return write_partial_workdir(repo, path, &content, &base, &before, confirm_without_backup);
    }
    if before != snapshot(repo)? {
        return Err(selection_error());
    }
    write_partial_index(repo, path, &content).map(|()| DiscardCaptureOutcome::default())
}

struct WorktreeFormSides {
    working: Vec<u8>,
    hunks: Vec<HunkPatch>,
}

fn worktree_form_sides(
    context: &PartialContext<'_>,
    delta: &DiffDelta<'_>,
    patch: &Patch<'_>,
) -> Result<Option<WorktreeFormSides>, Error> {
    let PartialContext { repo, path, .. } = *context;
    if crate::agent_worktrees::is_managed_filter_worktree(repo)? {
        return Ok(None);
    }
    let raw = crate::path_identity::decode(path)?;
    let relative = Path::new(OsStr::from_bytes(&raw));
    let committed = repo
        .find_blob(delta.old_file().id())
        .map_err(|err| staging_err("partial_blob_read", err))?;
    let working = std::fs::read(validated_repo_path(repo, path)?).map_err(snapshot_io)?;
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let restored = with_filters(repo, environment, FilterUse::Checkout, &|| Ok(()), || {
        repo.filter_to_worktree(relative, &committed)
            .map_err(|err| staging_err("partial_smudge", err))
    })?;
    let shown =
        repo.filter_to_odb(relative, &working).map_err(|err| staging_err("partial_clean", err))?;
    if restored == committed.content() && shown == working {
        return Ok(None);
    }
    let changes_on_return = restored != committed.content()
        && with_clean_filters(repo, environment, || {
            repo.filter_to_odb(relative, &restored).map_err(|err| staging_err("partial_clean", err))
        })? != committed.content();
    if changes_on_return
        || line_count(&restored) != line_count(committed.content())
        || line_count(&shown) != line_count(&working)
    {
        return Err(unsupported_partial());
    }
    let working_lines = lines_of(&working);
    let restored_lines = lines_of(&restored);
    let mut hunks = read_hunks(patch, true)?;
    for hunk in &mut hunks {
        let (mut kept, mut returning) = (hunk.begin, hunk.other_begin);
        for (origin, content) in &mut hunk.lines {
            let line = if *origin == DELETION_ORIGIN {
                returning += 1;
                restored_lines.get(returning - 1)
            } else {
                returning += usize::from(*origin == CONTEXT_ORIGIN);
                kept += 1;
                working_lines.get(kept - 1)
            };
            *content = line.ok_or_else(selection_error)?.to_vec();
        }
    }
    if recompose(&working, &hunks, &changed_masks(&hunks), true)? != restored {
        return Err(unsupported_partial());
    }
    Ok(Some(WorktreeFormSides { working, hunks }))
}

fn lines_of(content: &[u8]) -> Vec<&[u8]> {
    content.split_inclusive(|byte| *byte == NEWLINE).collect()
}

fn line_count(content: &[u8]) -> usize {
    lines_of(content).len()
}

fn discard_in_worktree_form(
    context: &PartialContext<'_>,
    sides: &WorktreeFormSides,
    hunk_index: usize,
    selection: &HunkLineSelection,
) -> Result<DiscardCaptureOutcome, Error> {
    let PartialContext { repo, path, before, confirm_without_backup, .. } = *context;
    let hunk = sides.hunks.get(hunk_index).ok_or_else(selection_error)?;
    let mask = chosen_mask(hunk, selection)?;
    let mut masks = unchanged_masks(&sides.hunks);
    *masks.get_mut(hunk_index).ok_or_else(selection_error)? = mask;
    let content = recompose(&sides.working, &sides.hunks, &masks, true)?;
    write_partial_workdir(repo, path, &content, &sides.working, &before, confirm_without_backup)
}

fn partial_sides(
    repo: &Repository,
    delta: &DiffDelta<'_>,
    staged: bool,
    reverse: bool,
    path: &str,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let old = blob_content(repo, &delta.old_file())?;
    let new = if staged {
        blob_content(repo, &delta.new_file())?
    } else {
        let target = validated_repo_path(repo, path)?;
        std::fs::read(target).map_err(snapshot_io)?
    };
    if reverse { Ok((new, old)) } else { Ok((old, new)) }
}

fn blob_content(repo: &Repository, file: &DiffFile<'_>) -> Result<Vec<u8>, Error> {
    if file.id().is_zero() || !file.is_valid_id() {
        return Err(unsupported_partial());
    }
    let blob = repo.find_blob(file.id()).map_err(|err| staging_err("partial_blob_read", err))?;
    Ok(blob.content().to_vec())
}

fn read_hunks(patch: &Patch<'_>, reverse: bool) -> Result<Vec<HunkPatch>, Error> {
    let mut hunks = Vec::with_capacity(patch.num_hunks());
    for hunk_index in 0..patch.num_hunks() {
        let (hunk, _) = patch.hunk(hunk_index).map_err(|err| staging_err("selection_hunk", err))?;
        let old = (hunk.old_start(), hunk.old_lines());
        let new = (hunk.new_start(), hunk.new_lines());
        let ((start, count), (other_start, other_count)) =
            if reverse { (new, old) } else { (old, new) };
        let (begin, end) = hunk_region(start, count)?;
        let (other_begin, _) = hunk_region(other_start, other_count)?;
        let line_count = patch
            .num_lines_in_hunk(hunk_index)
            .map_err(|err| staging_err("selection_hunk_lines", err))?;
        let mut lines = Vec::with_capacity(line_count);
        for line_index in 0..line_count {
            let line = patch
                .line_in_hunk(hunk_index, line_index)
                .map_err(|err| staging_err("selection_hunk_line", err))?;
            let origin = line.origin();
            match origin {
                CONTEXT_ORIGIN | ADDITION_ORIGIN | DELETION_ORIGIN => {
                    lines.push((origin, line.content().to_vec()));
                }
                '=' | '<' | '>' => {}
                _ => return Err(unsupported_partial()),
            }
        }
        hunks.push(HunkPatch { begin, end, other_begin, lines });
    }
    Ok(hunks)
}

fn hunk_region(start: u32, count: u32) -> Result<(usize, usize), Error> {
    let start = usize::try_from(start).map_err(|_| selection_error())?;
    let count = usize::try_from(count).map_err(|_| selection_error())?;
    let begin = match count {
        0 => start,
        _ => start.checked_sub(1).ok_or_else(selection_error)?,
    };
    let end = begin.checked_add(count).ok_or_else(selection_error)?;
    Ok((begin, end))
}

fn changed_masks(hunks: &[HunkPatch]) -> Vec<Vec<bool>> {
    hunks
        .iter()
        .map(|hunk| hunk.lines.iter().map(|(origin, _)| *origin != CONTEXT_ORIGIN).collect())
        .collect()
}

fn unchanged_masks(hunks: &[HunkPatch]) -> Vec<Vec<bool>> {
    hunks.iter().map(|hunk| vec![false; hunk.lines.len()]).collect()
}

fn selected_mask(hunk: &HunkPatch, line_indices: &[u32]) -> Result<Vec<bool>, Error> {
    if line_indices.is_empty() {
        return Err(invalid_line_selection());
    }
    let mut mask = vec![false; hunk.lines.len()];
    for line_index in line_indices {
        let line_index = usize::try_from(*line_index).map_err(|_| invalid_line_selection())?;
        let (origin, _) = hunk.lines.get(line_index).ok_or_else(invalid_line_selection)?;
        if *origin == CONTEXT_ORIGIN {
            return Err(invalid_line_selection());
        }
        let chosen = mask.get_mut(line_index).ok_or_else(invalid_line_selection)?;
        if *chosen {
            return Err(invalid_line_selection());
        }
        *chosen = true;
    }
    Ok(mask)
}

fn recompose(
    base: &[u8],
    hunks: &[HunkPatch],
    masks: &[Vec<bool>],
    reverse: bool,
) -> Result<Vec<u8>, Error> {
    if hunks.len() != masks.len() {
        return Err(selection_error());
    }
    let base_lines: Vec<&[u8]> = base.split_inclusive(|byte| *byte == NEWLINE).collect();
    let mut output = Vec::with_capacity(base.len());
    let mut cursor = 0;
    for (hunk, mask) in hunks.iter().zip(masks) {
        if hunk.begin < cursor || hunk.lines.len() != mask.len() {
            return Err(selection_error());
        }
        for line in base_lines.get(cursor..hunk.begin).ok_or_else(selection_error)? {
            append_line(&mut output, line)?;
        }
        cursor = hunk.begin;
        let mut line_index = 0;
        while let Some((origin, content)) = hunk.lines.get(line_index) {
            if *origin == CONTEXT_ORIGIN {
                let base_line = base_lines.get(cursor).ok_or_else(selection_error)?;
                if *base_line != content.as_slice() || mask[line_index] {
                    return Err(selection_error());
                }
                append_line(&mut output, base_line)?;
                cursor += 1;
                line_index += 1;
            } else {
                let begin = line_index;
                while hunk.lines.get(line_index).is_some_and(|(kind, _)| *kind != CONTEXT_ORIGIN) {
                    line_index += 1;
                }
                recompose_change_block(
                    &base_lines,
                    &mut cursor,
                    &hunk.lines[begin..line_index],
                    &mask[begin..line_index],
                    reverse,
                    &mut output,
                )?;
            }
        }
        if cursor != hunk.end {
            return Err(selection_error());
        }
    }
    for line in base_lines.get(cursor..).ok_or_else(selection_error)? {
        append_line(&mut output, line)?;
    }
    Ok(output)
}

fn recompose_change_block(
    base_lines: &[&[u8]],
    cursor: &mut usize,
    lines: &[(char, Vec<u8>)],
    mask: &[bool],
    reverse: bool,
    output: &mut Vec<u8>,
) -> Result<(), Error> {
    let base_origin = if reverse { ADDITION_ORIGIN } else { DELETION_ORIGIN };
    let target_origin = if reverse { DELETION_ORIGIN } else { ADDITION_ORIGIN };
    let mut before = Vec::new();
    let mut after = Vec::new();
    for ((origin, content), chosen) in lines.iter().zip(mask) {
        if *origin == base_origin {
            let base_line = base_lines.get(*cursor).ok_or_else(selection_error)?;
            if *base_line != content.as_slice() {
                return Err(selection_error());
            }
            *cursor += 1;
            before.push((content.as_slice(), *chosen));
        } else if *origin == target_origin {
            after.push((content.as_slice(), *chosen));
        } else {
            return Err(selection_error());
        }
    }
    for index in 0..before.len().max(after.len()) {
        if let Some((content, false)) = before.get(index) {
            append_line(output, content)?;
        }
        if let Some((content, true)) = after.get(index) {
            append_line(output, content)?;
        }
    }
    Ok(())
}

fn append_line(output: &mut Vec<u8>, line: &[u8]) -> Result<(), Error> {
    if output.last().is_some_and(|byte| *byte != NEWLINE) {
        return Err(unterminated_line());
    }
    output.extend_from_slice(line);
    Ok(())
}

fn write_partial_index(repo: &Repository, path: &str, content: &[u8]) -> Result<(), Error> {
    let relative = crate::validation::validated_path(path)?;
    let shown = repo
        .index()
        .map_err(|err| git_err("repo_index", err))?
        .get_path(&relative, 0)
        .ok_or_else(unsupported_partial)?;
    let Some((mut index, lock)) = IndexLock::try_take(repo, INDEX_WRITE)? else {
        return Err(Error::WorktreeLockedByAgent {
            worktree_path: repo.path().display().to_string(),
        });
    };
    let mut entry = index
        .get_path(&relative, 0)
        .filter(|entry| (entry.id, entry.mode) == (shown.id, shown.mode))
        .ok_or_else(selection_error)?;
    entry.id = repo.blob(content).map_err(|err| staging_err("partial_blob_write", err))?;
    entry.file_size = u32::try_from(content.len()).map_err(|_| unsupported_partial())?;
    entry.flags_extended &= !git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits();
    entry.ctime = git2::IndexTime::new(INVALIDATED_STAT_TIME, INVALIDATED_STAT_NANOSECONDS);
    entry.mtime = git2::IndexTime::new(INVALIDATED_STAT_TIME, INVALIDATED_STAT_NANOSECONDS);
    index.add(&entry).map_err(|err| staging_err("index_add", err))?;
    commit_index(repo, GitEnvironmentPolicy::ScrubInherited, lock)
}

fn write_partial_workdir(
    repo: &Repository,
    path: &str,
    content: &[u8],
    preimage: &[u8],
    before: &Oid,
    confirm_without_backup: bool,
) -> Result<DiscardCaptureOutcome, Error> {
    let target = validated_repo_path(repo, path)?;
    if *before != snapshot(repo)? {
        return Err(selection_error());
    }
    validate_partial_path(repo, path)?;
    let raw = crate::path_identity::decode(path)?;
    let index = repo.index().map_err(|err| staging_err("repo_index", err))?;
    let entry =
        index.get_path(Path::new(OsStr::from_bytes(&raw)), 0).ok_or_else(unsupported_partial)?;
    let blob = repo.blob(content).map_err(|err| staging_err("partial_blob_write", err))?;
    let (_, capture) = capture_around(
        repo,
        DiscardRequest {
            operation: DiscardOperation::Hunk,
            workdir_paths: BTreeSet::from([raw.clone()]),
            staged_paths: BTreeSet::new(),
            after: Files::from([(raw, (blob, entry.mode))]),
            environment: GitEnvironmentPolicy::ScrubInherited,
            confirm_without_backup,
            confirmed_unsaved_paths: Vec::new(),
        },
        || publish_partial_workdir(&target, path, content, preimage),
    )?;
    Ok(capture)
}

fn discard_selected_diff(
    repo: &Repository,
    path: &str,
    diff: &Diff<'_>,
    options: &mut ApplyOptions<'_>,
    before: &Oid,
    confirm_without_backup: bool,
) -> Result<DiscardCaptureOutcome, Error> {
    let target = validated_repo_path(repo, path)?;
    let content = std::fs::read(&target).map_err(snapshot_io)?;
    let relative = crate::validation::validated_path(path)?;
    let index = repo.index().map_err(|err| staging_err("repo_index", err))?;
    let mut entry = index.get_path(&relative, 0).ok_or_else(unsupported_partial)?;
    entry.id = repo.blob(&content).map_err(|err| staging_err("discard_preimage", err))?;
    let mut preimage = git2::Index::new().map_err(|err| staging_err("index_new", err))?;
    preimage.add(&entry).map_err(|err| staging_err("index_add", err))?;
    let tree_id =
        preimage.write_tree_to(repo).map_err(|err| staging_err("discard_preimage_tree", err))?;
    let tree = repo.find_tree(tree_id).map_err(|err| staging_err("find_tree", err))?;
    let postimage = repo
        .apply_to_tree(&tree, diff, Some(options))
        .map_err(|err| staging_err("apply_selected_hunk", err))?;
    let entry = postimage.get_path(&relative, 0).ok_or_else(unsupported_partial)?;
    let blob = repo.find_blob(entry.id).map_err(|err| staging_err("discard_postimage", err))?;
    write_partial_workdir(repo, path, blob.content(), &content, before, confirm_without_backup)
}

fn publish_partial_workdir(
    target: &Path,
    path: &str,
    content: &[u8],
    preimage: &[u8],
) -> Result<(), Error> {
    match crate::atomic_write::publish_if_matches(target, content, preimage).map_err(snapshot_io)? {
        true => Ok(()),
        false => Err(Error::WorkingFileStale { path: path.to_owned() }),
    }
}

fn find_selection(
    repo: &Repository,
    snapshot: &Oid,
    diff: &Diff<'_>,
    selection: &HunkSelection,
    staged: bool,
) -> Result<(usize, usize), Error> {
    for file_index in 0..diff.deltas().len() {
        let patch = Patch::from_diff(diff, file_index)
            .map_err(|err| staging_err("selection_patch", err))?;
        if let Some(mut patch) = patch {
            let patch_oid = patch_identity(&mut patch)?;
            let delta = diff.get_delta(file_index).ok_or_else(selection_error)?;
            let path_snapshot = match delta.status() {
                status
                    if (status == Delta::Modified || is_one_sided(status))
                        && delta.old_file().path_bytes() == delta.new_file().path_bytes() =>
                {
                    match delta.new_file().path_bytes() {
                        Some(path) => {
                            matchable_snapshot(repo, &crate::path_identity::encode(path))?
                        }
                        None => None,
                    }
                }
                _ => None,
            };
            for hunk_index in 0..patch.num_hunks() {
                let full_match =
                    selection_id(snapshot, &patch_oid, hunk_index, staged)? == selection.id;
                let path_match = match &path_snapshot {
                    Some(path_snapshot) => {
                        selection_id(path_snapshot, &patch_oid, hunk_index, staged)? == selection.id
                    }
                    None => false,
                };
                if full_match || path_match {
                    return Ok((file_index, hunk_index));
                }
            }
        }
    }
    Err(selection_error())
}

fn matchable_snapshot(repo: &Repository, path: &str) -> Result<Option<Oid>, Error> {
    match snapshot_path(repo, path) {
        Ok(snapshot) => Ok(Some(snapshot)),
        Err(Error::Validation { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn snapshot(repo: &Repository) -> Result<Oid, Error> {
    snapshot_with_mode(repo, SnapshotMode::Content)
}

pub(crate) fn snapshot_path(repo: &Repository, path: &str) -> Result<Oid, Error> {
    let relative = crate::validation::validated_diff_path(path)?;
    let target = crate::validation::validated_diff_index_entry_path(repo, path)?;
    let mut bytes = Vec::new();
    append_digest(&mut bytes, relative.as_os_str().as_bytes())?;
    let mut index = repo.index().map_err(|err| staging_err("snapshot_index", err))?;
    if !crate::own_head::is_borrowed(repo) {
        index.read(true).map_err(|err| staging_err("snapshot_index_read", err))?;
    }
    if let Some(entry) = index.get_path(&relative, 0) {
        bytes.push(1);
        bytes.extend_from_slice(entry.id.as_bytes());
        bytes.extend_from_slice(&entry.mode.to_le_bytes());
    } else {
        bytes.push(0);
    }
    if let Some(commit) = head_commit(repo)? {
        let tree = commit.tree().map_err(|err| staging_err("snapshot_head_tree", err))?;
        match tree.get_path(&relative) {
            Ok(entry) => {
                bytes.push(1);
                bytes.extend_from_slice(entry.id().as_bytes());
                bytes.extend_from_slice(&entry.filemode().to_le_bytes());
            }
            Err(error) if error.code() == git2::ErrorCode::NotFound => bytes.push(0),
            Err(error) => return Err(staging_err("snapshot_head_path", error)),
        }
    } else {
        bytes.push(0);
    }
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) => {
            bytes.push(1);
            bytes.extend_from_slice(&metadata.permissions().mode().to_le_bytes());
            if metadata.file_type().is_symlink() {
                let link = std::fs::read_link(&target).map_err(snapshot_io)?;
                append_digest(&mut bytes, link.as_os_str().as_bytes())?;
            } else if metadata.is_file() {
                append_digest(&mut bytes, &std::fs::read(&target).map_err(snapshot_io)?)?;
            } else {
                bytes.push(0);
            }
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            bytes.push(0)
        }
        Err(error) => return Err(snapshot_io(error)),
    }
    Oid::hash_object(git2::ObjectType::Blob, &bytes)
        .map_err(|error| staging_err(SNAPSHOT_IO, error))
}

pub(crate) fn rename_snapshot(repo: &Repository) -> Result<Oid, Error> {
    snapshot_with_mode(repo, SnapshotMode::Metadata)
}

#[derive(Clone, Copy)]
enum SnapshotMode {
    Content,
    Metadata,
}

fn snapshot_with_mode(repo: &Repository, mode: SnapshotMode) -> Result<Oid, Error> {
    let mut bytes = Vec::new();
    let root = repo.workdir().ok_or_else(unsupported_partial)?;
    append_digest(&mut bytes, root.as_os_str().as_encoded_bytes())?;
    let mut index = repo.index().map_err(|err| staging_err("snapshot_index", err))?;
    let index_path = index.path().ok_or_else(unsupported_partial)?.to_path_buf();
    let written = match std::fs::metadata(&index_path) {
        Ok(metadata) => Some((metadata.mtime(), metadata.mtime_nsec())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(snapshot_io(err)),
    };
    index.read(true).map_err(|err| staging_err("snapshot_index_read", err))?;
    match std::fs::read(&index_path) {
        Ok(content) => {
            bytes.push(1);
            append_digest(&mut bytes, &content)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => bytes.push(0),
        Err(err) => return Err(snapshot_io(err)),
    }
    let mut tracked = SnapshotPaths::default();
    tracked.add_index(&index)?;
    match head_commit(repo)? {
        Some(commit) => {
            bytes.push(1);
            bytes.extend_from_slice(commit.id().as_bytes());
            let tree = commit.tree().map_err(|err| staging_err("snapshot_head_tree", err))?;
            let mut head_index =
                git2::Index::new().map_err(|err| staging_err("snapshot_head_index", err))?;
            head_index.read_tree(&tree).map_err(|err| staging_err("snapshot_head_entries", err))?;
            tracked.add_index(&head_index)?;
        }
        None => bytes.push(0),
    }
    let checkout = SnapshotCheckout { repo, root, index: &index, written, mode };
    snapshot_directory(&checkout, root, Some(&tracked), false, &mut bytes)?;
    Oid::hash_object(git2::ObjectType::Blob, &bytes).map_err(|err| staging_err(SNAPSHOT_IO, err))
}

#[derive(Default)]
pub(crate) struct SnapshotPaths {
    pub(crate) children: BTreeMap<OsString, SnapshotPaths>,
}

impl SnapshotPaths {
    pub(crate) fn add_index(&mut self, index: &git2::Index) -> Result<(), Error> {
        for entry in index.iter() {
            let path = snapshot_index_path(&entry.path)?;
            let mut node = &mut *self;
            for component in path.components() {
                let Component::Normal(name) = component else {
                    return Err(invalid_snapshot_path());
                };
                if name.as_encoded_bytes().eq_ignore_ascii_case(b".git") {
                    return Err(invalid_snapshot_path());
                }
                node = node.children.entry(name.to_os_string()).or_default();
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn snapshot_index_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    use std::os::unix::ffi::OsStrExt;
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(invalid_snapshot_path());
    }
    Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)).to_path_buf())
}

#[cfg(not(unix))]
fn snapshot_index_path(bytes: &[u8]) -> Result<PathBuf, Error> {
    let value = std::str::from_utf8(bytes).map_err(|_| invalid_snapshot_path())?;
    if value.is_empty() || value.as_bytes().contains(&0) {
        return Err(invalid_snapshot_path());
    }
    Ok(PathBuf::from(value))
}

fn invalid_snapshot_path() -> Error {
    Error::Validation { reason: INVALID_SNAPSHOT_PATH.to_string() }
}

struct SnapshotCheckout<'a> {
    repo: &'a Repository,
    root: &'a Path,
    index: &'a Index,
    written: Option<(i64, i64)>,
    mode: SnapshotMode,
}

impl SnapshotCheckout<'_> {
    fn unchanged_blob(&self, relative: &Path, metadata: &std::fs::Metadata) -> Option<Oid> {
        let entry = self.index.get_path(relative, 0)?;
        let intended =
            entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() != 0;
        let modified = (metadata.mtime(), metadata.mtime_nsec());
        let changed = (metadata.ctime(), metadata.ctime_nsec());
        (!intended
            && self.written.is_some_and(|written| modified < written)
            && index_stamp(entry.mtime) == modified
            && index_stamp(entry.ctime) == changed
            && u64::from(entry.file_size) == metadata.len())
        .then_some(entry.id)
    }
}

fn index_stamp(time: git2::IndexTime) -> (i64, i64) {
    (i64::from(time.seconds()), i64::from(time.nanoseconds()))
}

fn snapshot_directory(
    checkout: &SnapshotCheckout<'_>,
    directory: &Path,
    tracked: Option<&SnapshotPaths>,
    ignored: bool,
    bytes: &mut Vec<u8>,
) -> Result<(), Error> {
    let SnapshotCheckout { repo, root, mode, .. } = *checkout;
    let nested_owns_paths = match tracked {
        Some(paths) => paths.children.is_empty(),
        None => true,
    };
    if directory != root && nested_owns_paths && snapshot_nested_repository(directory, mode, bytes)?
    {
        return Ok(());
    }
    let mut names = std::collections::BTreeSet::new();
    if let Some(tracked) = tracked {
        names.extend(tracked.children.keys().cloned());
    }
    if !ignored {
        for entry in std::fs::read_dir(directory).map_err(snapshot_io)? {
            names.insert(entry.map_err(snapshot_io)?.file_name());
        }
    }
    for name in names {
        if name == ".git" {
            continue;
        }
        let path = directory.join(&name);
        let relative = path.strip_prefix(root).map_err(|_| invalid_snapshot_path())?;
        let tracked_child = tracked.and_then(|node| node.children.get(&name));
        let ignored_child = if tracked_child.is_some() {
            false
        } else {
            repo.status_should_ignore(relative)
                .map_err(|err| staging_err("snapshot_ignore", err))?
        };
        if ignored_child && tracked_child.is_none() {
            continue;
        }
        append_digest(bytes, path.as_os_str().as_encoded_bytes())?;
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && tracked_child.is_some() => {
                bytes.push(b'x');
                continue;
            }
            Err(err) => return Err(snapshot_io(err)),
        };
        append_permissions(bytes, &metadata);
        if matches!(mode, SnapshotMode::Metadata) {
            append_metadata_identity(bytes, &metadata)?;
        }
        if metadata.is_symlink() {
            bytes.push(b'l');
            let target = std::fs::read_link(&path).map_err(snapshot_io)?;
            append_digest(bytes, target.as_os_str().as_encoded_bytes())?;
        } else if metadata.is_dir() {
            bytes.push(b'd');
            snapshot_directory(checkout, &path, tracked_child, ignored_child, bytes)?;
        } else if metadata.is_file() {
            bytes.push(b'f');
            if matches!(mode, SnapshotMode::Content) {
                let unchanged =
                    tracked_child.and_then(|_| checkout.unchanged_blob(relative, &metadata));
                let oid = match unchanged {
                    Some(oid) => oid,
                    None => Oid::hash_file(git2::ObjectType::Blob, &path)
                        .map_err(|err| staging_err(SNAPSHOT_IO, err))?,
                };
                bytes.extend_from_slice(oid.as_bytes());
            }
        } else {
            return Err(unsupported_partial());
        }
    }
    Ok(())
}

fn snapshot_nested_repository(
    directory: &Path,
    mode: SnapshotMode,
    bytes: &mut Vec<u8>,
) -> Result<bool, Error> {
    let metadata = match std::fs::symlink_metadata(directory.join(".git")) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(snapshot_io(err)),
    };
    if metadata.is_symlink() {
        return Err(unsupported_partial());
    }
    let nested = crate::repository::open_repository_path(directory)?;
    let nested_root = nested.workdir().ok_or_else(unsupported_partial)?;
    if nested_root.canonicalize().map_err(snapshot_io)?
        != directory.canonicalize().map_err(snapshot_io)?
    {
        return Err(unsupported_partial());
    }
    bytes.push(b'g');
    bytes.extend_from_slice(snapshot_with_mode(&nested, mode)?.as_bytes());
    Ok(true)
}

#[cfg(unix)]
fn append_metadata_identity(
    bytes: &mut Vec<u8>,
    metadata: &std::fs::Metadata,
) -> Result<(), Error> {
    bytes.extend_from_slice(&metadata.dev().to_le_bytes());
    bytes.extend_from_slice(&metadata.ino().to_le_bytes());
    bytes.extend_from_slice(&metadata.mode().to_le_bytes());
    bytes.extend_from_slice(&metadata.len().to_le_bytes());
    bytes.extend_from_slice(&metadata.mtime().to_le_bytes());
    bytes.extend_from_slice(&metadata.mtime_nsec().to_le_bytes());
    bytes.extend_from_slice(&metadata.ctime().to_le_bytes());
    bytes.extend_from_slice(&metadata.ctime_nsec().to_le_bytes());
    Ok(())
}

#[cfg(not(unix))]
fn append_metadata_identity(
    bytes: &mut Vec<u8>,
    metadata: &std::fs::Metadata,
) -> Result<(), Error> {
    bytes.extend_from_slice(&metadata.len().to_le_bytes());
    for stamp in [metadata.modified(), metadata.created()] {
        let stamp = stamp.map_err(snapshot_io)?;
        match stamp.duration_since(std::time::UNIX_EPOCH) {
            Ok(duration) => {
                bytes.push(1);
                bytes.extend_from_slice(&duration.as_nanos().to_le_bytes());
            }
            Err(error) => {
                bytes.push(0);
                bytes.extend_from_slice(&error.duration().as_nanos().to_le_bytes());
            }
        }
    }
    Ok(())
}

fn append_digest(bytes: &mut Vec<u8>, content: &[u8]) -> Result<(), Error> {
    let oid = Oid::hash_object(git2::ObjectType::Blob, content)
        .map_err(|err| staging_err(SNAPSHOT_IO, err))?;
    bytes.extend_from_slice(oid.as_bytes());
    Ok(())
}

fn snapshot_io(err: std::io::Error) -> Error {
    Error::Staging { operation: SNAPSHOT_IO, detail: err.to_string() }
}

fn staging_err(operation: &'static str, err: git2::Error) -> Error {
    Error::Staging { operation, detail: err.message().to_string() }
}

fn staging_io_err(operation: &'static str, err: std::io::Error) -> Error {
    Error::Staging { operation, detail: err.to_string() }
}

fn validate_partial_path(repo: &Repository, path: &str) -> Result<(), Error> {
    let mut target = repo.workdir().ok_or_else(unsupported_partial)?.to_path_buf();
    let relative = crate::validation::validated_path(path)?;
    for component in relative.components() {
        if component.as_os_str().as_encoded_bytes().eq_ignore_ascii_case(b".git") {
            return Err(unsupported_partial());
        }
        target.push(component);
        if std::fs::symlink_metadata(&target).map_err(snapshot_io)?.is_symlink() {
            return Err(unsupported_partial());
        }
    }
    if !std::fs::symlink_metadata(target).map_err(snapshot_io)?.is_file() {
        return Err(unsupported_partial());
    }
    Ok(())
}

#[cfg(unix)]
fn append_permissions(bytes: &mut Vec<u8>, metadata: &std::fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    bytes.extend_from_slice(&metadata.permissions().mode().to_le_bytes());
}

#[cfg(not(unix))]
fn append_permissions(bytes: &mut Vec<u8>, metadata: &std::fs::Metadata) {
    bytes.push(u8::from(metadata.permissions().readonly()));
}

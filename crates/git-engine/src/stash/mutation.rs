use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use git2::build::CheckoutBuilder;
use git2::{
    CheckoutNotificationType, Delta, Diff, ErrorCode, Index, IndexEntry, IndexEntryExtendedFlag,
    IndexEntryFlag, MergeFileOptions, ObjectType, Oid, Repository, StashApplyOptions, Status,
    StatusOptions,
};
use shared_errors::{Error, IndexMark, StashMutationRefusal};
use shared_types::{
    StashApplyRequest, StashDropRequest, StashEntry, StashListing, StashPopRequest,
    StashSaveRequest,
};

use crate::{
    GitEnvironmentPolicy,
    checkout_filters::restoring_on_failure,
    conflicts::{ConflictPathsError, conflicted_index_paths},
    discard::{
        changed_from, has_content, index_entry, marked_changes, replaced_by_folded_name, standing,
    },
    external_filter::{FilterUse, filtered_statuses, with_clean_filters, with_filters},
    open_change::{IndexLock, OpenChange},
    path_identity::{decode, encode},
    repository::{git_err, open_repository},
    status::SparsePatterns,
    worktree_update::changes as checkout_changes,
};

use super::{locked::LockedStash, staged::StagedAside};

const SAVE_OPERATION: &str = "save_stash";
const APPLY_OPERATION: &str = "apply_stash";
const POP_OPERATION: &str = "pop_stash";
const DROP_OPERATION: &str = "drop_stash";
const INVALID_CONFLICT_PATH: &str = "stash conflict path is not valid UTF-8";
const STASH_INDEX_PATH_MISSING: &str = "stash index has no on-disk path";
const STASH_INDEX_TIMESTAMP_INVALID: &str = "stash index timestamp predates the Unix epoch";
const GITLINK_MODE: u32 = 0o160000;
const LINK_MODE: u32 = 0o120000;
const INDEX_MODE_MASK: u32 = 0o170000;
const REGULAR_FILE_MODE: u32 = 0o100000;
const INVALID_INTENT_TO_ADD_PATH: &str = "intent-to-add stash path is not valid UTF-8";
const INVALID_LOCAL_CHANGE_PATH: &str = "locally changed stash path is not valid UTF-8";
const ANCESTOR_LABEL: &str = "ancestor";
const OUR_LABEL: &str = "Updated upstream";
const THEIR_LABEL: &str = "Stashed changes";
const CONFLICT_STYLE_KEY: &str = "merge.conflictstyle";
const DIFF3_STYLE: &str = "diff3";
const ZDIFF3_STYLE: &str = "zdiff3";
const APPLY_NOT_RUN: &str = "the stash apply did not run";
const MISSING_DELTA_PATH: &str = "stash change did not identify a path";
const FOLDER_END: &[u8] = b"/";
const UNTRACKED: Status = Status::WT_NEW.union(Status::IGNORED);
const DELETED: Status = Status::INDEX_DELETED.union(Status::WT_DELETED);
const STASH_BASE_PARENT: usize = 0;
const STASH_INDEX_PARENT: usize = 1;
const STASH_UNTRACKED_PARENT: usize = 2;
const MERGED_INDEX_STAGE: i32 = 0;
const UNMARK_OPERATION: &str = "clear_index_marks";
const NOT_MARKED: &str = "this file carries no mark to clear";
const REINSTATE_CONFLICT_PATHS_EMPTY: &str =
    "reinstate-index conflict reported but no differing stash path was found";
const OVERWRITTEN_LOCAL_CHANGES: Status = Status::WT_MODIFIED
    .union(Status::WT_DELETED)
    .union(Status::WT_TYPECHANGE)
    .union(Status::WT_RENAMED)
    .union(Status::WT_NEW)
    .union(Status::IGNORED)
    .union(Status::CONFLICTED);

pub fn save_stash(repo_path: &str, request: &StashSaveRequest) -> Result<StashEntry, Error> {
    let repository = open_repository(repo_path)?;
    let index = repository.index().map_err(|err| git_err(SAVE_OPERATION, err))?;
    if let Some(entry) = index.iter().find(crate::commit::is_intent_to_add) {
        let path = String::from_utf8(entry.path).map_err(|error| Error::Validation {
            reason: format!("{INVALID_INTENT_TO_ADD_PATH}: {error}"),
        })?;
        return Err(refused(SAVE_OPERATION, StashMutationRefusal::IntentToAddEntry { path }));
    }
    let _change = OpenChange::begin(SAVE_OPERATION)?;
    mark_same_second_index_entries_for_content_check(&repository)?;
    if request.paths.is_empty() {
        refuse_whole_save_losses(&repository, &index, request.include_untracked)?;
    } else {
        require_marked_files_unchanged(&repository, &index)?;
    }
    super::save::save(repo_path, &repository, request)
}

fn refuse_whole_save_losses(
    repository: &Repository,
    index: &Index,
    include_untracked: bool,
) -> Result<(), Error> {
    with_clean_filters(repository, GitEnvironmentPolicy::ScrubInherited, || {
        require_local_changes(SAVE_OPERATION, repository, include_untracked)
    })?;
    require_marked_files_unchanged(repository, index)?;
    let paths = unsaved_in_untracked_folders(repository, index, include_untracked)?;
    if !paths.is_empty() {
        let refusal = StashMutationRefusal::UnsavedFilesInUntrackedFolder { paths };
        return Err(refused(SAVE_OPERATION, refusal));
    }
    let paths = untracked_files_replaced(repository, index, include_untracked)?;
    let renamed = renamed_by_case(repository, index, &paths)?;
    if !renamed.is_empty() {
        let refusal = StashMutationRefusal::RenamedFileChanged { paths: renamed };
        return Err(refused(SAVE_OPERATION, refusal));
    }
    if !paths.is_empty() {
        let refusal = StashMutationRefusal::UntrackedFilesReplaced { paths: encoded(&paths) };
        return Err(refused(SAVE_OPERATION, refusal));
    }
    Ok(())
}

fn require_marked_files_unchanged(repository: &Repository, index: &Index) -> Result<(), Error> {
    let changed = marked_changes(repository, index)?;
    let sparse = SparsePatterns::read(repository, index)?;
    for mark in [IndexMark::AssumeUnchanged, IndexMark::SkipWorktree, IndexMark::SparseCheckout] {
        let paths: Vec<_> = changed
            .iter()
            .filter(|path| {
                merged_entry(index, path)
                    .is_some_and(|entry| index_mark(&entry, &sparse) == Some(mark))
            })
            .map(|path| encode(path))
            .collect();
        if !paths.is_empty() {
            let refusal = StashMutationRefusal::MarkedFilesChanged { mark, paths };
            return Err(refused(SAVE_OPERATION, refusal));
        }
    }
    Ok(())
}

fn merged_entry(index: &Index, path: &[u8]) -> Option<IndexEntry> {
    index
        .get_path(Path::new(OsStr::from_bytes(path)), MERGED_INDEX_STAGE)
        .filter(|entry| entry.path == path)
}

fn index_mark(entry: &IndexEntry, sparse: &SparsePatterns) -> Option<IndexMark> {
    if entry.flags & IndexEntryFlag::VALID.bits() != 0 {
        return Some(IndexMark::AssumeUnchanged);
    }
    if entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() == 0 {
        return None;
    }
    if sparse.is_configured() && !sparse.contains(&entry.path) {
        Some(IndexMark::SparseCheckout)
    } else {
        Some(IndexMark::SkipWorktree)
    }
}

pub fn clear_index_marks(repo_path: &str, paths: &[String]) -> Result<(), Error> {
    let repository = open_repository(repo_path)?;
    let (mut index, lock) = IndexLock::take(&repository, UNMARK_OPERATION)?;
    let sparse = SparsePatterns::read(&repository, &index)?;
    for path in paths {
        let raw = decode(path)?;
        let marked = merged_entry(&index, &raw)
            .and_then(|entry| index_mark(&entry, &sparse).map(|mark| (entry, mark)));
        let Some((mut entry, mark)) = marked else {
            return Err(Error::Validation { reason: format!("{NOT_MARKED}: {path}") });
        };
        match mark {
            IndexMark::AssumeUnchanged => entry.flags &= !IndexEntryFlag::VALID.bits(),
            IndexMark::SkipWorktree => {
                entry.flags_extended &= !IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
            }
            IndexMark::SparseCheckout => {
                let paths = vec![path.clone()];
                let refusal = StashMutationRefusal::MarkedFilesChanged { mark, paths };
                return Err(refused(UNMARK_OPERATION, refusal));
            }
        }
        index.add(&entry).map_err(|err| git_err(UNMARK_OPERATION, err))?;
    }
    lock.commit().map_err(|err| git_err(UNMARK_OPERATION, err))
}

fn encoded(paths: &BTreeSet<Vec<u8>>) -> Vec<String> {
    paths.iter().map(|path| encode(path)).collect()
}

fn renamed_by_case(
    repository: &Repository,
    index: &Index,
    paths: &BTreeSet<Vec<u8>>,
) -> Result<Vec<String>, Error> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let head = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(SAVE_OPERATION, err))?;
    let mut renamed = Vec::new();
    for path in paths {
        let relative = Path::new(OsStr::from_bytes(path));
        let tracked = index.get_path(relative, MERGED_INDEX_STAGE);
        if tracked.is_none_or(|entry| entry.path == *path) {
            continue;
        }
        match head.get_path(relative) {
            Ok(entry) if entry.kind() != Some(ObjectType::Tree) => renamed.push(encode(path)),
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(SAVE_OPERATION, error)),
        }
    }
    Ok(renamed)
}

fn untracked_files_replaced(
    repository: &Repository,
    index: &Index,
    include_untracked: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let failed = |err| git_err(SAVE_OPERATION, err);
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(include_untracked).update_index(false);
    let statuses = repository.statuses(Some(&mut options)).map_err(failed)?;
    let mut untracked = BTreeSet::new();
    let assumed: BTreeSet<_> = index
        .iter()
        .filter(|entry| entry.flags & IndexEntryFlag::VALID.bits() != 0)
        .map(|entry| entry.path)
        .collect();
    let mut missing: Vec<_> = assumed.iter().cloned().collect();
    for entry in statuses.iter() {
        if entry.status().contains(Status::WT_NEW) {
            untracked.insert(entry.path_bytes().to_vec());
        }
        if entry.status().intersects(DELETED) {
            missing.push(entry.path_bytes().to_vec());
        }
    }
    let tracked = |file: &[u8]| {
        index
            .get_path(Path::new(OsStr::from_bytes(file)), MERGED_INDEX_STAGE)
            .filter(|entry| entry.path == file)
    };
    let mut replaced = BTreeSet::new();
    let mut unsaved = Vec::new();
    for path in missing {
        for file in standing(repository, &path)? {
            let reported = untracked.contains(&file);
            if file != path {
                if tracked(&file).is_none() && !(include_untracked && reported) {
                    replaced.insert(file);
                }
            } else if !reported && !assumed.contains(&file) {
                unsaved.push(file);
            }
        }
    }
    if unsaved.is_empty() {
        return Ok(replaced);
    }
    let head = repository.head().and_then(|head| head.peel_to_tree()).map_err(failed)?;
    let mut stored = BTreeMap::new();
    for path in unsaved {
        let (id, mode) = match tracked(&path) {
            Some(entry) => (entry.id, entry.mode),
            None => {
                let entry = head.get_path(Path::new(OsStr::from_bytes(&path))).map_err(failed)?;
                (entry.id(), entry.filemode_raw() as u32)
            }
        };
        if mode & INDEX_MODE_MASK != GITLINK_MODE {
            stored.insert(path, (id, mode));
        }
    }
    let entries = stored.iter().map(|(path, (id, mode))| index_entry(path.clone(), *id, *mode));
    for path in changed_from(repository, entries.collect())? {
        let relative = Path::new(OsStr::from_bytes(&path));
        let same_content = match stored.get(&path).filter(|_| !path.is_ascii()) {
            Some((id, mode)) if *mode != LINK_MODE => has_content(repository, relative, *id)?,
            _ => false,
        };
        if !same_content {
            replaced.insert(path);
        }
    }
    Ok(replaced)
}

fn unsaved_in_untracked_folders(
    repository: &Repository,
    index: &Index,
    include_untracked: bool,
) -> Result<Vec<String>, Error> {
    let failed = |err| git_err(SAVE_OPERATION, err);
    let mut top_level = StatusOptions::new();
    top_level.include_untracked(true).update_index(false);
    let mut contents = StatusOptions::new();
    contents
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .update_index(false);
    let mut removed = BTreeSet::new();
    for entry in repository.statuses(Some(&mut top_level)).map_err(failed)?.iter() {
        let path = entry.path_bytes();
        let Some(folder) = path.strip_suffix(FOLDER_END) else {
            continue;
        };
        let relative = Path::new(OsStr::from_bytes(folder));
        if include_untracked || index.get_path(relative, MERGED_INDEX_STAGE).is_some() {
            removed.insert(path.to_vec());
        }
    }
    if removed.is_empty() {
        return Ok(Vec::new());
    }
    let contents = repository.statuses(Some(&mut contents)).map_err(failed)?;
    Ok(contents
        .iter()
        .filter(|entry| {
            let path = entry.path_bytes();
            let saved = include_untracked
                && entry.status() != Status::IGNORED
                && !path.ends_with(FOLDER_END);
            !saved
                && entry.status().intersects(UNTRACKED)
                && removed.iter().any(|folder| path.starts_with(folder) && path != folder)
        })
        .map(|entry| encode(entry.path_bytes()))
        .collect())
}

fn mark_same_second_index_entries_for_content_check(repository: &Repository) -> Result<(), Error> {
    let mut index = repository.index().map_err(|err| git_err(SAVE_OPERATION, err))?;
    let index_path = index.path().ok_or_else(|| Error::Git {
        operation: SAVE_OPERATION,
        detail: STASH_INDEX_PATH_MISSING.to_owned(),
    })?;
    let index_modified = std::fs::metadata(index_path)
        .and_then(|metadata| metadata.modified())
        .map_err(|err| Error::Git { operation: SAVE_OPERATION, detail: err.to_string() })?;
    let index_second = index_modified
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Git {
            operation: SAVE_OPERATION,
            detail: STASH_INDEX_TIMESTAMP_INVALID.to_owned(),
        })?
        .as_secs();
    let mut changed = false;
    let entries: Vec<_> = index.iter().collect();
    for mut entry in entries {
        if (entry.mode & INDEX_MODE_MASK) != GITLINK_MODE
            && entry.file_size != 0
            && u64::try_from(entry.mtime.seconds()) == Ok(index_second)
        {
            entry.file_size = 0;
            index.add(&entry).map_err(|err| git_err(SAVE_OPERATION, err))?;
            changed = true;
        }
    }
    if changed {
        index.write().map_err(|err| git_err(SAVE_OPERATION, err))?;
    }
    Ok(())
}

pub fn apply_stash(repo_path: &str, request: &StashApplyRequest) -> Result<StashListing, Error> {
    let mut repository = open_repository(repo_path)?;
    let lock_repository = open_repository(repo_path)?;
    let stash = LockedStash::new(
        APPLY_OPERATION,
        &lock_repository,
        request.index,
        &request.oid,
        crate::GitEnvironmentPolicy::ScrubInherited,
    )?;
    let _change = OpenChange::begin(APPLY_OPERATION)?;
    apply_without_conflict(
        APPLY_OPERATION,
        &lock_repository,
        &mut repository,
        request.index,
        &request.oid,
        request.reinstate_index,
    )?;
    drop(stash);
    drop(repository);
    crate::stash::list_stashes(repo_path)
}

pub fn pop_stash(
    repo_path: &str,
    request: &StashPopRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<StashListing, Error> {
    pop_stash_reporting_removal(repo_path, request, environment)??;
    crate::stash::list_stashes(repo_path)
}

// see NGG-4366
pub(crate) fn pop_stash_reporting_removal(
    repo_path: &str,
    request: &StashPopRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Result<(), Error>, Error> {
    let mut repository = open_repository(repo_path)?;
    let lock_repository = open_repository(repo_path)?;
    let stash = LockedStash::new(
        POP_OPERATION,
        &lock_repository,
        request.index,
        &request.oid,
        environment,
    )?;
    let _change = OpenChange::begin(POP_OPERATION)?;
    apply_without_conflict(
        POP_OPERATION,
        &lock_repository,
        &mut repository,
        request.index,
        &request.oid,
        request.reinstate_index,
    )?;
    Ok(stash.remove())
}

fn apply_without_conflict(
    operation: &'static str,
    filters: &Repository,
    repository: &mut Repository,
    index: usize,
    stash_oid: &str,
    reinstate_index: bool,
) -> Result<(), Error> {
    let tracked = tracked_untracked_paths(operation, repository, stash_oid)?;
    if !tracked.is_empty() {
        let refusal = StashMutationRefusal::UntrackedFilesAlreadyTracked { paths: tracked };
        return Err(refused(operation, refusal));
    }
    refuse_overwritten_local_changes(operation, repository, stash_oid)?;
    let (written, marked) = paths_written_by_apply(operation, filters, stash_oid)?;
    let replaced = replaced_by_folded_name(filters, &written)?;
    if !replaced.is_empty() {
        let paths = replaced.iter().map(|path| String::from_utf8_lossy(path).into_owned());
        let refusal = StashMutationRefusal::UntrackedFilesReplaced { paths: paths.collect() };
        return Err(refused(operation, refusal));
    }
    let staged_commits = stash_index_commits(operation, filters, stash_oid)?;
    let aside = StagedAside::begin(operation, repository, filters, staged_commits, &written)?;
    let conflicts = Rc::new(RefCell::new(BTreeSet::new()));
    let mut options = apply_options(Rc::clone(&conflicts), reinstate_index);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let mut applied = Ok(());
    let written_changes = checkout_changes(&written)?;
    restoring_on_failure(filters, &written_changes, environment, &marked, || {
        let mut result = None;
        let session = with_filters(filters, environment, FilterUse::Checkout, &|| Ok(()), || {
            result = Some(repository.stash_apply(index, Some(&mut options)));
            Ok(())
        });
        let finished = match (result, session) {
            (Some(Ok(())), Err(error)) => {
                tracing::warn!(%error, "a filter failed after the stash was applied");
                Ok(())
            }
            (_, Err(error)) => Err(error),
            (Some(Err(err)), Ok(())) if err.code() != ErrorCode::Conflict => {
                Err(git_err(operation, err))
            }
            (Some(result), Ok(())) => {
                applied = result;
                Ok(())
            }
            (None, Ok(())) => Err(Error::Git { operation, detail: APPLY_NOT_RUN.to_owned() }),
        };
        finished?;
        match aside {
            Some(aside) if applied.is_ok() => aside.merge_back(),
            _ => Ok(()),
        }
    })?;
    match applied {
        Ok(()) => {}
        Err(err) if err.code() == ErrorCode::Conflict => {
            let checkout_conflicts = conflicts.borrow().clone();
            if !checkout_conflicts.is_empty() || !reinstate_index {
                return Err(conflict_refusal(operation, checkout_conflicts));
            }
            let paths = reinstate_index_conflict_paths(operation, repository, stash_oid)?;
            if paths.is_empty() {
                return Err(Error::Git {
                    operation,
                    detail: REINSTATE_CONFLICT_PATHS_EMPTY.to_owned(),
                });
            }
            return Err(conflict_refusal(operation, paths));
        }
        Err(err) => return Err(git_err(operation, err)),
    }
    let index_conflicts = conflicts_from_index(operation, repository)?;
    if !index_conflicts.is_empty() {
        return Err(conflict_refusal(operation, index_conflicts));
    }
    Ok(())
}

fn stash_index_commits(
    operation: &'static str,
    repository: &Repository,
    stash_oid: &str,
) -> Result<(Oid, Oid), Error> {
    let failed = |err| git_err(operation, err);
    let stash_oid =
        crate::validation::parse_repository_oid(repository, stash_oid).map_err(failed)?;
    let stash = repository.find_commit(stash_oid).map_err(failed)?;
    let base = stash.parent_id(STASH_BASE_PARENT).map_err(failed)?;
    let index = stash.parent_id(STASH_INDEX_PARENT).map_err(failed)?;
    Ok((base, index))
}

fn paths_written_by_apply<'repo>(
    operation: &'static str,
    repository: &'repo Repository,
    stash_oid: &str,
) -> Result<(Diff<'repo>, Vec<(PathBuf, Oid)>), Error> {
    let failed = |err| git_err(operation, err);
    let stash_oid =
        crate::validation::parse_repository_oid(repository, stash_oid).map_err(failed)?;
    let stash = repository.find_commit(stash_oid).map_err(failed)?;
    let stashed = stash.tree().map_err(failed)?;
    let base = stash.parent(STASH_BASE_PARENT).and_then(|base| base.tree()).map_err(failed)?;
    let head = repository.head().and_then(|head| head.peel_to_tree()).map_err(failed)?;
    let merged = repository.merge_trees(&base, &head, &stashed, None).map_err(failed)?;
    let mut written =
        repository.diff_tree_to_tree(Some(&base), Some(&stashed), None).map_err(failed)?;
    let onto_head =
        repository.diff_tree_to_index(Some(&head), Some(&merged), None).map_err(failed)?;
    written.merge(&onto_head).map_err(failed)?;
    if stash.parent_count() > STASH_UNTRACKED_PARENT {
        let untracked = stash
            .parent(STASH_UNTRACKED_PARENT)
            .and_then(|commit| commit.tree())
            .map_err(failed)?;
        let added = repository.diff_tree_to_tree(None, Some(&untracked), None).map_err(failed)?;
        written.merge(&added).map_err(failed)?;
    }
    Ok((written, conflict_marker_blobs(operation, repository, &merged)?))
}

fn conflict_marker_blobs(
    operation: &'static str,
    repository: &Repository,
    merged: &Index,
) -> Result<Vec<(PathBuf, Oid)>, Error> {
    let failed = |err| git_err(operation, err);
    let config = repository.config().map_err(failed)?;
    let mut options = MergeFileOptions::new();
    options.ancestor_label(ANCESTOR_LABEL).map_err(failed)?;
    options.our_label(OUR_LABEL).map_err(failed)?;
    options.their_label(THEIR_LABEL).map_err(failed)?;
    match config.get_string(CONFLICT_STYLE_KEY) {
        Ok(style) => {
            options.style_diff3(style == DIFF3_STYLE).style_zdiff3(style == ZDIFF3_STYLE);
        }
        Err(err) if err.code() == ErrorCode::NotFound => {}
        Err(err) => return Err(failed(err)),
    }
    let mut marked = Vec::new();
    with_clean_filters(repository, GitEnvironmentPolicy::ScrubInherited, || {
        for conflict in merged.conflicts().map_err(failed)? {
            let conflict = conflict.map_err(failed)?;
            let (Some(our), Some(their)) = (conflict.our, conflict.their) else {
                continue;
            };
            let ancestor = match conflict.ancestor {
                Some(ancestor) => ancestor,
                None => IndexEntry {
                    id: repository.blob(&[]).map_err(failed)?,
                    path: our.path.clone(),
                    ..our
                },
            };
            let sides = [&ancestor, &our, &their];
            if sides.iter().any(|side| side.mode & INDEX_MODE_MASK != REGULAR_FILE_MODE) {
                continue;
            }
            let result = repository
                .merge_file_from_index(&ancestor, &our, &their, Some(&mut options))
                .map_err(failed)?;
            let path = PathBuf::from(OsString::from_vec(our.path));
            let cleaned = match repository.filter_to_odb(&path, result.content()) {
                Ok(cleaned) => Some(cleaned),
                Err(error) => {
                    tracing::warn!(%error, "conflict markers could not be cleaned");
                    None
                }
            };
            for content in [Some(result.content()), cleaned.as_deref()].into_iter().flatten() {
                let id =
                    Oid::hash_object_ext(ObjectType::Blob, content, repository.object_format())
                        .map_err(failed)?;
                marked.push((path.clone(), id));
            }
        }
        Ok(())
    })?;
    Ok(marked)
}

// Stock git refuses before mutating when the merge would
// rewrite a path whose worktree differs from the index.
fn refuse_overwritten_local_changes(
    operation: &'static str,
    repository: &Repository,
    stash_oid: &str,
) -> Result<(), Error> {
    let rewritten = paths_rewritten_by_stash(operation, repository, stash_oid)?;
    if rewritten.is_empty() {
        return Ok(());
    }
    let mut status_options = StatusOptions::new();
    status_options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .disable_pathspec_match(true)
        .update_index(false);
    for path in &rewritten {
        status_options.pathspec(path.as_path()).map_err(|err| git_err(operation, err))?;
    }
    let statuses = filtered_statuses(repository, operation, &mut status_options)?;
    let mut overwritten = Vec::new();
    for entry in statuses.iter() {
        if entry.status().intersects(OVERWRITTEN_LOCAL_CHANGES) {
            let path = String::from_utf8(entry.path_bytes().to_vec()).map_err(|error| {
                Error::Validation { reason: format!("{INVALID_LOCAL_CHANGE_PATH}: {error}") }
            })?;
            overwritten.push(path);
        }
    }
    if overwritten.is_empty() {
        return Ok(());
    }
    Err(refused(
        operation,
        StashMutationRefusal::LocalChangesWouldBeOverwritten { paths: overwritten },
    ))
}

fn paths_rewritten_by_stash(
    operation: &'static str,
    repository: &Repository,
    stash_oid: &str,
) -> Result<Vec<PathBuf>, Error> {
    let stash_oid = crate::validation::parse_repository_oid(repository, stash_oid)
        .map_err(|err| git_err(operation, err))?;
    let stash = repository.find_commit(stash_oid).map_err(|err| git_err(operation, err))?;
    let stashed_tree = stash.tree().map_err(|err| git_err(operation, err))?;
    let base_tree = stash
        .parent(STASH_BASE_PARENT)
        .and_then(|base| base.tree())
        .map_err(|err| git_err(operation, err))?;
    let diff = repository
        .diff_tree_to_tree(Some(&base_tree), Some(&stashed_tree), None)
        .map_err(|err| git_err(operation, err))?;
    let index = repository.index().map_err(|err| git_err(operation, err))?;
    let mut rewritten = Vec::new();
    for delta in diff.deltas() {
        let path = delta
            .new_file()
            .path()
            .ok_or_else(|| Error::Git { operation, detail: MISSING_DELTA_PATH.to_owned() })?;
        let stashed = match delta.status() {
            Delta::Deleted => None,
            _ => Some(delta.new_file().id()),
        };
        let staged = index.get_path(path, MERGED_INDEX_STAGE).map(|entry| entry.id);
        if staged != stashed {
            rewritten.push(path.to_path_buf());
        }
    }
    Ok(rewritten)
}

pub fn stash_apply_would_conflict(repo_path: &str, stash_oid: &str) -> Result<bool, Error> {
    let repository = open_repository(repo_path)?;
    let failed = |err| git_err(APPLY_OPERATION, err);
    let stash_oid =
        crate::validation::parse_repository_oid(&repository, stash_oid).map_err(failed)?;
    let stash = repository.find_commit(stash_oid).map_err(failed)?;
    let base_tree =
        stash.parent(STASH_BASE_PARENT).and_then(|commit| commit.tree()).map_err(failed)?;
    let stashed_tree = stash.tree().map_err(failed)?;
    let mut index = repository.index().map_err(failed)?;
    if index.has_conflicts() {
        return Ok(true);
    }
    let current = index.write_tree().map_err(failed)?;
    let current = repository.find_tree(current).map_err(failed)?;
    let merged =
        repository.merge_trees(&base_tree, &current, &stashed_tree, None).map_err(failed)?;
    let tracked = tracked_untracked_paths(APPLY_OPERATION, &repository, &stash.id().to_string())?;
    Ok(merged.has_conflicts() || !tracked.is_empty())
}

fn tracked_untracked_paths(
    operation: &'static str,
    repository: &Repository,
    stash_oid: &str,
) -> Result<Vec<String>, Error> {
    let failed = |err| git_err(operation, err);
    let stash_oid =
        crate::validation::parse_repository_oid(repository, stash_oid).map_err(failed)?;
    let stash = repository.find_commit(stash_oid).map_err(failed)?;
    if stash.parent_count() <= STASH_UNTRACKED_PARENT {
        return Ok(Vec::new());
    }
    let untracked =
        stash.parent(STASH_UNTRACKED_PARENT).and_then(|commit| commit.tree()).map_err(failed)?;
    let added = repository.diff_tree_to_tree(None, Some(&untracked), None).map_err(failed)?;
    let index = repository.index().map_err(failed)?;
    let mut tracked = BTreeSet::new();
    for delta in added.deltas() {
        let file = delta.new_file();
        let path = file
            .path()
            .ok_or_else(|| Error::Git { operation, detail: MISSING_DELTA_PATH.to_owned() })?;
        let clashes = match index.get_path(path, MERGED_INDEX_STAGE) {
            Some(entry) => entry.id != file.id() || entry.mode != u32::from(file.mode()),
            None => {
                let mut folder = path.as_os_str().as_bytes().to_vec();
                folder.extend_from_slice(FOLDER_END);
                let holds_folder = match index.find_prefix(folder) {
                    Ok(_) => true,
                    Err(err) if err.code() == ErrorCode::NotFound => false,
                    Err(err) => return Err(failed(err)),
                };
                holds_folder
                    || path
                        .ancestors()
                        .skip(1)
                        .filter(|parent| !parent.as_os_str().is_empty())
                        .any(|parent| index.get_path(parent, MERGED_INDEX_STAGE).is_some())
            }
        };
        if clashes {
            tracked.insert(path.as_os_str().as_bytes().to_vec());
        }
    }
    Ok(encoded(&tracked))
}

fn reinstate_index_conflict_paths(
    operation: &'static str,
    repository: &Repository,
    stash_oid: &str,
) -> Result<BTreeSet<String>, Error> {
    let stash_oid = crate::validation::parse_repository_oid(repository, stash_oid)
        .map_err(|err| git_err(operation, err))?;
    let stash = repository.find_commit(stash_oid).map_err(|err| git_err(operation, err))?;
    let base_tree = stash
        .parent(STASH_BASE_PARENT)
        .and_then(|commit| commit.tree())
        .map_err(|err| git_err(operation, err))?;
    let stashed_index_tree = stash
        .parent(STASH_INDEX_PARENT)
        .and_then(|commit| commit.tree())
        .map_err(|err| git_err(operation, err))?;
    let head_tree = repository
        .head()
        .and_then(|head| head.peel_to_tree())
        .map_err(|err| git_err(operation, err))?;

    let merged = repository
        .merge_trees(&base_tree, &head_tree, &stashed_index_tree, None)
        .map_err(|err| git_err(operation, err))?;
    if !merged.has_conflicts() {
        return Ok(BTreeSet::new());
    }
    index_conflict_paths(&merged, operation)
}

fn conflicts_from_index(
    operation: &'static str,
    repository: &Repository,
) -> Result<BTreeSet<String>, Error> {
    let index = repository.index().map_err(|err| git_err(operation, err))?;
    if !index.has_conflicts() {
        return Ok(BTreeSet::new());
    }
    index_conflict_paths(&index, operation)
}

fn index_conflict_paths(index: &Index, operation: &'static str) -> Result<BTreeSet<String>, Error> {
    conflicted_index_paths(index, operation).map_err(|error| match error {
        ConflictPathsError::NonUtf8(error) => {
            Error::Validation { reason: format!("{INVALID_CONFLICT_PATH}: {error}") }
        }
        ConflictPathsError::Git { operation, detail } => Error::Git { operation, detail },
    })
}

pub fn drop_stash(
    repo_path: &str,
    request: &StashDropRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<StashListing, Error> {
    let repository = open_repository(repo_path)?;
    LockedStash::new(DROP_OPERATION, &repository, request.index, &request.oid, environment)?
        .remove()?;
    drop(repository);
    crate::stash::list_stashes(repo_path)
}

fn refused(operation: &'static str, reason: StashMutationRefusal) -> Error {
    Error::StashMutationRefused { operation, reason }
}

fn conflict_refusal(operation: &'static str, paths: BTreeSet<String>) -> Error {
    refused(
        operation,
        StashMutationRefusal::ConflictsOnApply { paths: paths.into_iter().collect() },
    )
}

fn apply_options(
    conflicts: Rc<RefCell<BTreeSet<String>>>,
    reinstate_index: bool,
) -> StashApplyOptions<'static> {
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().overwrite_ignored(false);
    checkout.notify_on(CheckoutNotificationType::CONFLICT);
    checkout.notify(move |_kind, path, _baseline, _target, _workdir| {
        if let Some(path) = path.and_then(Path::to_str) {
            conflicts.borrow_mut().insert(path.to_string());
        }
        true
    });
    let mut options = StashApplyOptions::new();
    options.checkout_options(checkout);
    if reinstate_index {
        options.reinstantiate_index();
    }
    options
}

fn require_local_changes(
    operation: &'static str,
    repo: &Repository,
    include_untracked: bool,
) -> Result<(), Error> {
    let mut status_options = StatusOptions::new();
    status_options
        .include_untracked(include_untracked)
        .recurse_untracked_dirs(include_untracked)
        .include_ignored(false)
        .update_index(false);
    let statuses = filtered_statuses(repo, operation, &mut status_options)?;
    if statuses.is_empty() {
        return Err(refused(operation, StashMutationRefusal::NoLocalChanges));
    }
    Ok(())
}

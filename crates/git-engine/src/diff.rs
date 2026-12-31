use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use git2::{
    AttrCheckFlags, AttrValue, Delta, Diff, DiffBinary, DiffDelta, DiffFindOptions,
    DiffHunk as GitDiffHunk, DiffLine as GitDiffLine,
};
use git2::{DiffOptions, FileMode, ObjectType, Oid, Repository, Tree};
use shared_errors::Error;
use shared_types::{
    DiffBlob, DiffFile, DiffFileStatus, DiffFileSummary, DiffHunk, DiffLine, DiffLineOrigin,
    DiffTarget, EMPTY_TREE_SHA, WorkingBlob,
};

use crate::external_filter::comparing_edits;
use crate::git_environment::GitEnvironmentPolicy;
use crate::{
    repository::{git_err, open_repository, with_read_repository},
    staging::head_commit,
    validation::{existing_repo_file_metadata_raw, validated_diff_path, validated_oid},
};

const STAGED_PATHS_OPERATION: &str = "staged_paths";
const STAGED_PATH_MISSING: &str = "staged delta has no path";
const TREE_TO_WORKDIR_OPERATION: &str = "diff_tree_to_workdir_with_index";
const MAX_TARGET_REF_BYTES: usize = 4096;
const CONTENT_ATTRIBUTES: [&str; 7] = ["text", "eol", "crlf", "diff", "binary", "filter", "ident"];
const CONTENT_CONFIG: [&str; 2] = ["core.autocrlf", "core.eol"];
const RENAME_PARTNER_CANDIDATE_LIMIT: usize = 64;
const WIP_DIFF_PASSES: u32 = 2;
const EMPTY_DIFF_OPERATION: &str = "diff_empty";
const PATHSPEC_OPERATION: &str = "diff_pathspec";

fn live_rename_candidates(
    repo: &Repository,
    target: &DiffTarget,
    selected: DiffDelta<'_>,
    path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    let wanted = match (target, selected.status()) {
        (DiffTarget::WorkdirToIndex, Delta::Added | Delta::Untracked) => Delta::Deleted,
        (DiffTarget::WorkdirToIndex, Delta::Deleted) => Delta::Untracked,
        (DiffTarget::IndexToHead, Delta::Added) => Delta::Deleted,
        (DiffTarget::IndexToHead, Delta::Deleted) => Delta::Added,
        _ => return Ok(Vec::new()),
    };
    let mut options = DiffOptions::new();
    let diff = match target {
        DiffTarget::WorkdirToIndex => {
            let include_untracked = wanted == Delta::Untracked;
            let dirty = crate::status::dirty_workdir_paths(repo, include_untracked, false)?;
            if dirty.is_empty() {
                return Ok(Vec::new());
            }
            options.disable_pathspec_match(true).update_index(false);
            restrict_to_paths(&mut options, &dirty, include_untracked)?;
            repo.diff_index_to_workdir(None, Some(&mut options))
                .map_err(|err| git_err("rename_workdir_candidates", err))?
        }
        DiffTarget::IndexToHead => {
            let tree = head_tree(repo)?;
            repo.diff_tree_to_index(tree.as_ref(), None, Some(&mut options))
                .map_err(|err| git_err("rename_index_candidates", err))?
        }
        _ => return Ok(Vec::new()),
    };
    let selected_id = match selected.status() {
        Delta::Added | Delta::Untracked => selected.new_file().id(),
        _ => selected.old_file().id(),
    };
    let selected_path = std::path::Path::new(path);
    let selected_parts: Vec<_> = selected_path.components().collect();
    let mut candidates = Vec::new();
    for entry in diff.deltas() {
        checkpoint()?;
        if entry.status() == wanted || wanted == Delta::Untracked && entry.status() == Delta::Added
        {
            let candidate_file =
                if wanted == Delta::Deleted { entry.old_file() } else { entry.new_file() };
            let candidate = crate::path_identity::encode(
                candidate_file.path_bytes().ok_or_else(missing_diff_file)?,
            );
            if candidate != path {
                let candidate_id = candidate_file.id();
                let candidate_path = std::path::Path::new(&candidate);
                let candidate_parts: Vec<_> = candidate_path.components().collect();
                let common = selected_parts
                    .iter()
                    .zip(&candidate_parts)
                    .take_while(|(left, right)| left == right)
                    .count();
                let rank = (
                    selected_id.is_zero() || candidate_id != selected_id,
                    selected_path.file_name() != candidate_path.file_name(),
                    selected_path.extension().is_none()
                        || selected_path.extension() != candidate_path.extension(),
                    selected_parts.len() + candidate_parts.len() - 2 * common,
                );
                candidates.push((rank, candidate));
            }
        }
    }
    candidates.sort_by(|(left_rank, left_path), (right_rank, right_path)| {
        left_rank.cmp(right_rank).then_with(|| left_path.cmp(right_path))
    });
    Ok(candidates.into_iter().take(RENAME_PARTNER_CANDIDATE_LIMIT).map(|(_, path)| path).collect())
}

fn workdir_rename_candidates(
    repo: &Repository,
    sha: &str,
    path: &str,
    selected: Delta,
    cross_directory: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    let tree = resolve_tree(repo, sha)?;
    let index = repo.index().map_err(|err| git_err("rename_index", err))?;
    let mut candidates = Vec::new();
    let requested = validated_diff_path(path)?;
    let parent = requested.parent().ok_or_else(missing_diff_file)?;
    if !cross_directory {
        if selected == Delta::Added {
            let directory = if parent.as_os_str().is_empty() {
                Some(tree)
            } else {
                match tree.get_path(parent) {
                    Ok(entry) if entry.kind() == Some(ObjectType::Tree) => Some(
                        repo.find_tree(entry.id()).map_err(|err| git_err("rename_tree", err))?,
                    ),
                    Ok(_) => None,
                    Err(error) if error.code() == git2::ErrorCode::NotFound => None,
                    Err(error) => return Err(git_err("rename_tree_path", error)),
                }
            };
            if let Some(directory) = directory {
                deleted_tree_candidates(
                    repo,
                    &directory,
                    &index,
                    parent,
                    false,
                    checkpoint,
                    &mut candidates,
                )?;
            }
        } else {
            for entry in index.iter() {
                let relative = std::path::Path::new(std::ffi::OsStr::from_bytes(&entry.path));
                if relative.parent() != Some(parent) {
                    continue;
                }
                match tree.get_path(relative) {
                    Ok(_) => {}
                    Err(err) if err.code() == git2::ErrorCode::NotFound => {
                        if existing_repo_file_metadata_raw(repo, &entry.path)?.is_some() {
                            checkpoint()?;
                            candidates.push(crate::path_identity::encode(&entry.path));
                        }
                    }
                    Err(err) => return Err(git_err("rename_tree_path", err)),
                }
            }
        }
        return Ok(candidates);
    }
    if selected == Delta::Added {
        deleted_tree_candidates(
            repo,
            &tree,
            &index,
            std::path::Path::new(""),
            true,
            checkpoint,
            &mut candidates,
        )?;
    } else {
        for entry in index.iter() {
            let relative = std::path::Path::new(std::ffi::OsStr::from_bytes(&entry.path));
            match tree.get_path(relative) {
                Ok(_) => {}
                Err(err) if err.code() == git2::ErrorCode::NotFound => {
                    if existing_repo_file_metadata_raw(repo, &entry.path)?.is_some() {
                        checkpoint()?;
                        candidates.push(crate::path_identity::encode(&entry.path));
                    }
                }
                Err(err) => return Err(git_err("rename_tree_path", err)),
            }
        }
    }
    Ok(candidates)
}

fn deleted_tree_candidates(
    repo: &Repository,
    tree: &Tree<'_>,
    index: &git2::Index,
    parent: &std::path::Path,
    recursive: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    candidates: &mut Vec<String>,
) -> Result<(), Error> {
    for entry in tree.iter() {
        let relative = parent.join(std::ffi::OsStr::from_bytes(entry.name_bytes()));
        if entry.kind() == Some(ObjectType::Tree) && recursive {
            let child = repo.find_tree(entry.id()).map_err(|err| git_err("rename_tree", err))?;
            deleted_tree_candidates(repo, &child, index, &relative, true, checkpoint, candidates)?;
        } else if entry.kind() != Some(ObjectType::Tree)
            && (index.get_path(&relative, 0).is_none()
                || existing_repo_file_metadata_raw(repo, relative.as_os_str().as_bytes())?
                    .is_none())
        {
            checkpoint()?;
            candidates.push(crate::path_identity::encode(relative.as_os_str().as_bytes()));
        }
    }
    Ok(())
}

const RENAME_CONFIG_KEY: &str = "diff.renames";
const RENAME_CONFIG: [&str; 2] = [RENAME_CONFIG_KEY, "diff.renameLimit"];
const RENAME_CACHE_CAPACITY: usize = 8;

struct RenameCacheEntry {
    repository: PathBuf,
    target: String,
    state: Vec<Oid>,
    config: Vec<Option<String>>,
    pairs: Vec<(String, String)>,
}

static RENAME_CACHE: OnceLock<Mutex<VecDeque<RenameCacheEntry>>> = OnceLock::new();
fn detect_similar(
    repo: &Repository,
    diff: &mut Diff<'_>,
    include_untracked: bool,
) -> Result<(), Error> {
    let mut options = DiffFindOptions::new();
    options.by_config();
    if include_untracked {
        let config = repo.config().map_err(|err| git_err("diff_rename_config", err))?;
        match rename_setting(&config, RENAME_CONFIG_KEY)? {
            Some(RenameSetting::RenamesAndCopies) => {
                options.renames(true).copies(true).for_untracked(true);
            }
            Some(RenameSetting::Renames) | None => {
                options.renames(true).for_untracked(true);
            }
            Some(RenameSetting::Disabled) => {}
        }
    }
    diff.find_similar(Some(&mut options)).map_err(|err| git_err("diff_find_similar", err))
}

pub(crate) fn detect_tree_renames(diff: &mut Diff<'_>) -> Result<(), Error> {
    let mut options = DiffFindOptions::new();
    options.renames(true);
    diff.find_similar(Some(&mut options)).map_err(|err| git_err("diff_find_similar", err))
}

fn selectable_diff(
    repo_path: &str,
    staged: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let dirty = if staged {
            Vec::new()
        } else {
            crate::status::dirty_workdir_paths(repo, true, false)?
        };
        let selected_path = if staged {
            None
        } else {
            let probe = live_diff_restricted(repo, staged, false, true, &dirty)?;
            single_modified_path(&probe)
        };
        let selected_before = match selected_path.as_deref() {
            Some(path) => Some(crate::staging::snapshot_path(repo, path)?),
            None => None,
        };
        let full_before =
            if selected_path.is_none() { Some(crate::staging::snapshot(repo)?) } else { None };
        let diff = live_diff_restricted(repo, staged, false, true, &dirty)?;
        if selected_path.is_some() && single_modified_path(&diff) != selected_path {
            return Err(crate::staging::selection_error());
        }
        let mut files = collect_diff_files_with_progress(&diff, checkpoint, progress)?;
        let target = if staged { DiffTarget::IndexToHead } else { DiffTarget::WorkdirToIndex };
        checkpoint()?;
        attach_selected_context(repo, &diff, &mut files, &target, None, None, None)?;
        checkpoint()?;
        let snapshot = if selected_path.is_some() {
            crate::staging::snapshot(repo)?
        } else {
            full_before.ok_or_else(crate::staging::selection_error)?
        };
        for (file_index, file) in files.iter_mut().enumerate() {
            checkpoint()?;
            if file.hunks.is_empty() {
                continue;
            }
            let mut patch = git2::Patch::from_diff(&diff, file_index)
                .map_err(|err| git_err("selection_patch", err))?
                .ok_or_else(crate::staging::selection_error)?;
            let patch_oid = patch_identity(&mut patch)?;
            for (hunk_index, hunk) in file.hunks.iter_mut().enumerate() {
                checkpoint()?;
                hunk.selection = Some(shared_types::HunkSelection {
                    id: selection_id(&snapshot, &patch_oid, hunk_index, staged)?,
                    lines: shared_types::HunkLineSelection::WholeHunk,
                });
            }
        }
        if let Some(path) = selected_path.as_deref() {
            if selected_before.ok_or_else(crate::staging::selection_error)?
                != crate::staging::snapshot_path(repo, path)?
            {
                return Err(crate::staging::selection_error());
            }
        } else if snapshot != crate::staging::snapshot(repo)? {
            return Err(crate::staging::selection_error());
        }
        augment_lfs_metadata(repo, &mut files, !staged, checkpoint)?;
        if !staged {
            mark_unchanged_lfs_files(repo, &diff, &mut files, checkpoint)?;
        }
        Ok(files)
    })
}

fn single_modified_path(diff: &Diff<'_>) -> Option<String> {
    if diff.deltas().len() != 1 {
        return None;
    }
    let delta = diff.get_delta(0)?;
    if delta.status() != Delta::Modified
        || !matches!(delta.old_file().mode(), FileMode::Blob | FileMode::BlobExecutable)
        || delta.old_file().path_bytes() != delta.new_file().path_bytes()
    {
        return None;
    }
    delta.new_file().path_bytes().map(crate::path_identity::encode)
}

pub fn staged_paths(repo_path: &str) -> Result<Vec<String>, Error> {
    with_read_repository(repo_path, |repo| {
        let tree = head_tree(repo)?;
        let diff = repo
            .diff_tree_to_index(tree.as_ref(), None, None)
            .map_err(|err| git_err(STAGED_PATHS_OPERATION, err))?;
        diff.deltas()
            .map(|delta| {
                delta.new_file().path_bytes().map(crate::path_identity::encode).ok_or_else(|| {
                    Error::Git {
                        operation: STAGED_PATHS_OPERATION,
                        detail: STAGED_PATH_MISSING.to_owned(),
                    }
                })
            })
            .collect()
    })
}

pub(crate) fn live_diff<'repo>(
    repo: &'repo Repository,
    staged: bool,
    reverse: bool,
) -> Result<Diff<'repo>, Error> {
    live_diff_with_untracked(repo, staged, reverse, true)
}

pub(crate) fn live_diff_with_untracked<'repo>(
    repo: &'repo Repository,
    staged: bool,
    reverse: bool,
    include_untracked: bool,
) -> Result<Diff<'repo>, Error> {
    let dirty = if staged {
        Vec::new()
    } else {
        crate::status::dirty_workdir_paths(repo, include_untracked, false)?
    };
    live_diff_restricted(repo, staged, reverse, include_untracked, &dirty)
}

pub(crate) fn live_diff_restricted<'repo>(
    repo: &'repo Repository,
    staged: bool,
    reverse: bool,
    include_untracked: bool,
    dirty: &[Vec<u8>],
) -> Result<Diff<'repo>, Error> {
    let mut options = DiffOptions::new();
    options.reverse(reverse).disable_pathspec_match(true).show_binary(true);
    options.include_typechange(true).update_index(false);
    let mut diff = if staged {
        let tree = head_tree(repo)?;
        repo.diff_tree_to_index(tree.as_ref(), None, Some(&mut options))
            .map_err(|err| git_err("diff_tree_to_index", err))?
    } else if dirty.is_empty() {
        empty_diff(repo)?
    } else {
        restrict_to_paths(&mut options, dirty, include_untracked)?;
        repo.diff_index_to_workdir(None, Some(&mut options))
            .map_err(|err| git_err("diff_index_to_workdir", err))?
    };
    detect_similar(repo, &mut diff, !staged && include_untracked)?;
    Ok(diff)
}

fn empty_diff(repo: &Repository) -> Result<Diff<'_>, Error> {
    repo.diff_tree_to_tree(None, None, None).map_err(|err| git_err(EMPTY_DIFF_OPERATION, err))
}

fn restrict_to_paths(
    options: &mut DiffOptions,
    paths: &[Vec<u8>],
    include_untracked: bool,
) -> Result<(), Error> {
    if include_untracked {
        options.include_untracked(true).recurse_untracked_dirs(true).show_untracked_content(true);
    }
    for path in paths {
        options.pathspec(path.as_slice()).map_err(|err| git_err(PATHSPEC_OPERATION, err))?;
    }
    Ok(())
}

pub(crate) fn patch_identity(patch: &mut git2::Patch<'_>) -> Result<Oid, Error> {
    let bytes = patch.to_buf().map_err(|err| git_err("selection_patch_bytes", err))?;
    Oid::hash_object(ObjectType::Blob, &bytes)
        .map_err(|err| git_err("selection_patch_identity", err))
}

pub(crate) fn selection_id(
    snapshot: &git2::Oid,
    patch_oid: &git2::Oid,
    hunk_index: usize,
    staged: bool,
) -> Result<String, Error> {
    let mut identity = snapshot.as_bytes().to_vec();
    identity.push(u8::from(staged));
    identity.extend_from_slice(&hunk_index.to_le_bytes());
    identity.extend_from_slice(patch_oid.as_bytes());
    git2::Oid::hash_object(git2::ObjectType::Blob, &identity)
        .map(|oid| oid.to_string())
        .map_err(|err| git_err("selection_identity", err))
}

pub fn diff_tree_to_tree(
    repo_path: &str,
    old_sha: &str,
    new_sha: &str,
) -> Result<Vec<DiffFile>, Error> {
    tree_diff_files(repo_path, Some(old_sha), new_sha, &|| Ok(()), &|_, _| Ok(()))
}

pub(crate) fn tree_diff<'repo>(
    repo: &'repo Repository,
    old_sha: Option<&str>,
    new_sha: &str,
    include_typechange: bool,
) -> Result<Diff<'repo>, Error> {
    let old_tree = old_sha.map(|sha| resolve_tree(repo, sha)).transpose()?;
    let new_tree = resolve_tree(repo, new_sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).include_typechange(include_typechange);
    let mut diff = repo
        .diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), Some(&mut options))
        .map_err(|err| git_err("diff_tree_to_tree", err))?;
    detect_tree_renames(&mut diff)?;
    Ok(diff)
}

fn tree_diff_files(
    repo_path: &str,
    old_sha: Option<&str>,
    new_sha: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let diff = tree_diff(repo, old_sha, new_sha, true)?;
        let mut files = collect_diff_files_with_progress(&diff, checkpoint, progress)?;
        let target = match old_sha {
            Some(old_sha) => DiffTarget::TreeToTree {
                old_sha: old_sha.to_string(),
                new_sha: new_sha.to_string(),
            },
            None => DiffTarget::EmptyTreeToTree { new_sha: new_sha.to_string() },
        };
        checkpoint()?;
        attach_selected_context(repo, &diff, &mut files, &target, None, None, None)?;
        checkpoint()?;
        augment_lfs_metadata(repo, &mut files, false, checkpoint)?;
        Ok(files)
    })
}

pub(crate) fn workdir_diff<'repo>(
    repo: &'repo Repository,
    sha: &str,
) -> Result<Diff<'repo>, Error> {
    workdir_diff_with_untracked(repo, sha, false)
}

pub(crate) fn workdir_diff_with_untracked<'repo>(
    repo: &'repo Repository,
    sha: &str,
    include_untracked: bool,
) -> Result<Diff<'repo>, Error> {
    let dirty = crate::status::dirty_workdir_paths(repo, include_untracked, true)?;
    workdir_diff_over(repo, sha, dirty, include_untracked)
}

pub(crate) fn workdir_diff_over<'repo>(
    repo: &'repo Repository,
    sha: &str,
    mut dirty: Vec<Vec<u8>>,
    include_untracked: bool,
) -> Result<Diff<'repo>, Error> {
    let tree = resolve_tree(repo, sha)?;
    let head = head_tree(repo)?;
    let moved = repo
        .diff_tree_to_tree(Some(&tree), head.as_ref(), None)
        .map_err(|err| git_err("diff_tree_to_tree", err))?;
    for delta in moved.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            let path = file.path_bytes().ok_or_else(missing_diff_file)?;
            dirty.push(path.to_vec());
        }
    }
    if dirty.is_empty() {
        return empty_diff(repo);
    }
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).include_typechange(true).update_index(false);
    restrict_to_paths(&mut options, &dirty, include_untracked)?;
    let mut diff = repo
        .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
        .map_err(|err| git_err(TREE_TO_WORKDIR_OPERATION, err))?;
    detect_similar(repo, &mut diff, false)?;
    Ok(diff)
}

fn workdir_diff_files(
    repo_path: &str,
    sha: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let diff = workdir_diff(repo, sha)?;
        let mut files = collect_diff_files_with_progress(&diff, checkpoint, progress)?;
        let target = DiffTarget::TreeToWorkdir { sha: sha.to_string() };
        checkpoint()?;
        attach_selected_context(repo, &diff, &mut files, &target, None, None, None)?;
        checkpoint()?;
        augment_lfs_metadata(repo, &mut files, true, checkpoint)?;
        mark_unchanged_lfs_files(repo, &diff, &mut files, checkpoint)?;
        Ok(files)
    })
}

pub(crate) fn tree_to_index_diff<'repo>(
    repo: &'repo Repository,
    old_sha: &str,
) -> Result<Diff<'repo>, Error> {
    let tree = resolve_tree(repo, old_sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).show_binary(true);
    options.include_typechange(true).update_index(false);
    let mut diff = repo
        .diff_tree_to_index(Some(&tree), None, Some(&mut options))
        .map_err(|err| git_err("diff_tree_to_index", err))?;
    detect_similar(repo, &mut diff, false)?;
    Ok(diff)
}

fn tree_to_index_diff_files(
    repo_path: &str,
    old_sha: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let diff = tree_to_index_diff(repo, old_sha)?;
        let mut files = collect_diff_files_with_progress(&diff, checkpoint, progress)?;
        let target = DiffTarget::TreeToIndex { old_sha: old_sha.to_string() };
        checkpoint()?;
        attach_selected_context(repo, &diff, &mut files, &target, None, None, None)?;
        checkpoint()?;
        augment_lfs_metadata(repo, &mut files, false, checkpoint)?;
        Ok(files)
    })
}

pub fn get_worktree_wip_diff(
    worktree_path: &str,
    target_ref: &str,
) -> Result<Vec<DiffFile>, Error> {
    get_worktree_wip_diff_with_checkpoint(worktree_path, target_ref, &|| Ok(()))
}

pub fn get_worktree_wip_diff_with_checkpoint(
    worktree_path: &str,
    target_ref: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    get_worktree_wip_diff_with_progress(worktree_path, target_ref, checkpoint, &|_, _| Ok(()))
}

pub fn get_worktree_wip_diff_with_progress(
    worktree_path: &str,
    target_ref: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    if target_ref.trim().is_empty()
        || target_ref.len() > MAX_TARGET_REF_BYTES
        || target_ref.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: "target revision is invalid".to_string() });
    }
    let repo = open_repository(worktree_path)?;
    let head = repo
        .head()
        .map_err(|err| git_err("worktree_wip_head", err))?
        .peel_to_commit()
        .map_err(|err| git_err("worktree_wip_head_commit", err))?;
    let target = repo
        .revparse_single(target_ref)
        .map_err(|err| git_err("worktree_wip_target", err))?
        .peel_to_commit()
        .map_err(|err| git_err("worktree_wip_target_commit", err))?;
    let base = match repo.merge_base(head.id(), target.id()) {
        Ok(base) => base,
        Err(err) if err.code() == git2::ErrorCode::NotFound => {
            return Err(Error::WorktreeWipUnrelatedHistories);
        }
        Err(err) => return Err(git_err("worktree_wip_merge_base", err)),
    };
    checkpoint()?;
    let diff = workdir_diff_with_untracked(&repo, &base.to_string(), true)?;
    let mut files = collect_diff_files_with_progress(&diff, checkpoint, &|completed, total| {
        let total_units = total.checked_mul(WIP_DIFF_PASSES).ok_or_else(|| Error::Diff {
            detail: "WIP diff file count exceeds progress range".to_owned(),
        })?;
        progress(completed, total_units)
    })?;
    if files.is_empty() {
        checkpoint()?;
        return Ok(files);
    }
    let tree = repo
        .find_commit(base)
        .map_err(|err| git_err("worktree_wip_base_commit", err))?
        .tree()
        .map_err(|err| git_err("worktree_wip_base_tree", err))?;
    let mut options = DiffOptions::new();
    options
        .disable_pathspec_match(true)
        .ignore_filemode(false)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .update_index(false);
    for delta in diff.deltas() {
        checkpoint()?;
        let path = match delta.status() {
            Delta::Deleted => delta.old_file().path_bytes(),
            _ => delta.new_file().path_bytes(),
        }
        .ok_or_else(|| Error::Diff { detail: "WIP diff entry has no path".to_string() })?;
        options.pathspec(path.to_vec()).map_err(|err| git_err(PATHSPEC_OPERATION, err))?;
    }
    let final_diff = repo
        .diff_tree_to_workdir(Some(&tree), Some(&mut options))
        .map_err(|err| git_err("worktree_wip_final_diff", err))?;
    let mut final_paths = HashSet::new();
    for delta in final_diff.deltas() {
        checkpoint()?;
        let path = match delta.status() {
            Delta::Deleted => delta.old_file().path_bytes(),
            _ => delta.new_file().path_bytes(),
        }
        .ok_or_else(|| Error::Diff { detail: "WIP final diff entry has no path".to_string() })?;
        final_paths.insert(path.to_vec());
    }
    attach_selected_context(
        &repo,
        &diff,
        &mut files,
        &DiffTarget::TreeToWorkdir { sha: base.to_string() },
        None,
        None,
        Some(&final_paths),
    )?;
    let mut retained = Vec::with_capacity(files.len());
    let first_pass_units = u32::try_from(files.len()).map_err(|_| Error::Diff {
        detail: "WIP diff file count exceeds progress range".to_owned(),
    })?;
    let total_units = first_pass_units.checked_mul(WIP_DIFF_PASSES).ok_or_else(|| Error::Diff {
        detail: "WIP diff file count exceeds progress range".to_owned(),
    })?;
    for (position, file) in files.into_iter().enumerate() {
        checkpoint()?;
        let delta = diff.get_delta(position).ok_or_else(|| Error::Diff {
            detail: "WIP diff entry is missing its delta".to_string(),
        })?;
        let path = match delta.status() {
            Delta::Deleted => delta.old_file().path_bytes(),
            _ => delta.new_file().path_bytes(),
        }
        .ok_or_else(|| Error::Diff { detail: "WIP diff entry has no path".to_string() })?;
        if final_paths.contains(path) {
            retained.push(file);
        }
        let completed = u32::try_from(position + 1).map_err(|_| Error::Diff {
            detail: "WIP diff file count exceeds progress range".to_owned(),
        })?;
        progress(first_pass_units + completed, total_units)?;
    }
    checkpoint()?;
    augment_lfs_metadata(&repo, &mut retained, true, checkpoint)?;
    mark_unchanged_lfs_files(&repo, &diff, &mut retained, checkpoint)?;
    Ok(retained)
}

pub fn get_diff(repo_path: &str, target: &DiffTarget) -> Result<Vec<DiffFile>, Error> {
    get_diff_with_checkpoint(repo_path, target, &|| Ok(()))
}

pub fn get_diff_with_checkpoint(
    repo_path: &str,
    target: &DiffTarget,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    get_diff_with_progress(repo_path, target, checkpoint, &|_, _| Ok(()))
}

pub fn get_diff_with_progress(
    repo_path: &str,
    target: &DiffTarget,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    match target {
        DiffTarget::WorkdirToIndex => selectable_diff(repo_path, false, checkpoint, progress),
        DiffTarget::IndexToHead => selectable_diff(repo_path, true, checkpoint, progress),
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            tree_diff_files(repo_path, Some(old_sha), new_sha, checkpoint, progress)
        }
        DiffTarget::EmptyTreeToTree { new_sha } => {
            tree_diff_files(repo_path, None, new_sha, checkpoint, progress)
        }
        DiffTarget::TreeToWorkdir { sha } => {
            workdir_diff_files(repo_path, sha, checkpoint, progress)
        }
        DiffTarget::TreeToIndex { old_sha } => {
            tree_to_index_diff_files(repo_path, old_sha, checkpoint, progress)
        }
    }
}

pub fn list_diff_files(
    repo_path: &str,
    target: &DiffTarget,
) -> Result<Vec<DiffFileSummary>, Error> {
    list_diff_files_filtered(repo_path, target, false)
}

pub fn list_diff_files_filtered(
    repo_path: &str,
    target: &DiffTarget,
    tracked_only: bool,
) -> Result<Vec<DiffFileSummary>, Error> {
    list_diff_files_filtered_with_checkpoint(repo_path, target, tracked_only, &|| Ok(()))
}

pub fn list_diff_files_filtered_with_checkpoint(
    repo_path: &str,
    target: &DiffTarget,
    tracked_only: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFileSummary>, Error> {
    list_diff_files_filtered_with_progress(repo_path, target, tracked_only, checkpoint, &|_, _| {
        Ok(())
    })
}

pub fn list_diff_files_filtered_with_progress(
    repo_path: &str,
    target: &DiffTarget,
    tracked_only: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFileSummary>, Error> {
    with_read_repository(repo_path, |repo| {
        let diff = match target {
            DiffTarget::WorkdirToIndex => {
                live_diff_with_untracked(repo, false, false, !tracked_only)?
            }
            DiffTarget::IndexToHead => live_diff(repo, true, false)?,
            DiffTarget::TreeToTree { old_sha, new_sha } => {
                tree_diff(repo, Some(old_sha), new_sha, true)?
            }
            DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(repo, None, new_sha, true)?,
            DiffTarget::TreeToWorkdir { sha } => workdir_diff(repo, sha)?,
            DiffTarget::TreeToIndex { old_sha } => tree_to_index_diff(repo, old_sha)?,
        };
        checkpoint()?;
        let total = u32::try_from(diff.deltas().len()).map_err(|_| Error::Diff {
            detail: "Diff file count exceeds progress range".to_owned(),
        })?;
        progress(0, total)?;
        diff.deltas()
            .enumerate()
            .map(|(index, delta)| {
                checkpoint()?;
                let summary = DiffFileSummary {
                    old_path: delta.old_file().path_bytes().map(crate::path_identity::encode),
                    new_path: delta.new_file().path_bytes().map(crate::path_identity::encode),
                    status: file_status(delta.status()),
                    similarity: similarity_score(&delta)?,
                    identity: summary_identity(repo, target, &delta)?,
                };
                progress(
                    u32::try_from(index + 1).map_err(|_| Error::Diff {
                        detail: "Diff file count exceeds progress range".to_owned(),
                    })?,
                    total,
                )?;
                Ok(summary)
            })
            .collect()
    })
}

fn similarity_score(delta: &DiffDelta<'_>) -> Result<Option<u8>, Error> {
    match delta.status() {
        Delta::Renamed | Delta::Copied => u8::try_from(delta.similarity())
            .map(Some)
            .map_err(|_| Error::Diff { detail: "Diff similarity score exceeds 255".to_owned() }),
        _ => Ok(None),
    }
}

fn summary_identity(
    repo: &Repository,
    target: &DiffTarget,
    delta: &DiffDelta<'_>,
) -> Result<Option<String>, Error> {
    let zero = crate::validation::repository_zero_oid(repo)
        .map_err(|err| git_err("summary_identity", err))?;
    let old = delta.old_file();
    let new = delta.new_file();
    let old_id = if !old.exists() {
        Some(zero)
    } else if old.is_valid_id() {
        Some(old.id())
    } else {
        None
    };
    let new_identity = if !new.exists() {
        Some(zero.to_string())
    } else if new.is_valid_id() {
        Some(new.id().to_string())
    } else if matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. })
        && matches!(
            new.mode(),
            FileMode::Blob | FileMode::BlobExecutable | FileMode::BlobGroupWritable
        )
    {
        let path_bytes = new.path_bytes().ok_or_else(|| Error::Diff {
            detail: "Diff entry has no path for content identity".to_string(),
        })?;
        match existing_repo_file_metadata_raw(repo, path_bytes)? {
            Some(metadata) => Some(format!(
                "workdir:{}:{}:{}:{}:{}:{}",
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            )),
            None => Some(zero.to_string()),
        }
    } else {
        None
    };
    let (Some(old_id), Some(new_identity)) = (old_id, new_identity) else {
        return Ok(None);
    };
    let path = new.path().or_else(|| old.path()).ok_or_else(|| Error::Diff {
        detail: "Diff entry has no path for attribute identity".to_string(),
    })?;
    let attribute = diff_attribute_identity(repo, path)?;
    let source = format!(
        "{:?}:{}:{}:{}:{}:{:?}:{:?}:{}",
        delta.status(),
        old_id,
        new_identity,
        u32::from(old.mode()),
        u32::from(new.mode()),
        old.path_bytes(),
        new.path_bytes(),
        attribute,
    );
    Oid::hash_object(ObjectType::Blob, source.as_bytes())
        .map(|id| Some(id.to_string()))
        .map_err(|error| git_err("diff_summary_identity", error))
}

fn diff_attribute_identity(repo: &Repository, path: &std::path::Path) -> Result<String, Error> {
    let mut attributes = Vec::with_capacity(CONTENT_ATTRIBUTES.len());
    let mut driver = None;
    let mut filter = None;
    for name in CONTENT_ATTRIBUTES {
        let raw = repo
            .get_attr_bytes(path, name, AttrCheckFlags::FILE_THEN_INDEX)
            .map_err(|error| git_err("diff_summary_attribute", error))?;
        let value = AttrValue::from_bytes(raw);
        if name == "diff"
            && let AttrValue::String(value) = value
        {
            driver = Some(value.to_string());
        }
        if name == "filter"
            && let AttrValue::String(value) = value
        {
            filter = Some(value.to_string());
        }
        attributes.push(format!("{name}:{value:?}"));
    }
    let config = repo.config().map_err(|error| git_err("diff_summary_config", error))?;
    let mut settings = Vec::new();
    for key in CONTENT_CONFIG {
        settings.push(format!("{key}:{:?}", config_identity_value(&config, key)?));
    }
    if let Some(driver) = driver {
        let key = format!("diff.{driver}.binary");
        settings.push(format!("{key}:{:?}", config_identity_value(&config, &key)?));
    }
    if let Some(filter) = filter {
        for setting in ["clean", "process", "required"] {
            let key = format!("filter.{filter}.{setting}");
            settings.push(format!("{key}:{:?}", config_identity_value(&config, &key)?));
        }
    }
    Ok(format!("{attributes:?}:{settings:?}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameSetting {
    Disabled,
    Renames,
    RenamesAndCopies,
}

impl RenameSetting {
    pub(crate) fn enabled(self) -> bool {
        self != RenameSetting::Disabled
    }
}

// diff.renames/merge.renames accept "copy"/"copies" alongside a git bool;
// git2's get_bool rejects those words outright.
pub(crate) fn rename_setting(
    config: &git2::Config,
    key: &str,
) -> Result<Option<RenameSetting>, Error> {
    let Some(value) = config_identity_value(config, key)? else {
        return Ok(None);
    };
    if value.eq_ignore_ascii_case("copy") || value.eq_ignore_ascii_case("copies") {
        return Ok(Some(RenameSetting::RenamesAndCopies));
    }
    let enabled =
        git2::Config::parse_bool(&value).map_err(|error| git_err("rename_config", error))?;
    Ok(Some(if enabled { RenameSetting::Renames } else { RenameSetting::Disabled }))
}

fn config_identity_value(config: &git2::Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_entry(key) {
        Ok(entry) => Ok(Some(
            entry.value().map_err(|error| git_err("diff_summary_config", error))?.to_string(),
        )),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err("diff_summary_config", error)),
    }
}

const WHITESPACE_LIVE_TARGET: &str =
    "whitespace-insensitive diffs are not available for staging targets";

pub fn get_diff_file(repo_path: &str, target: &DiffTarget, path: &str) -> Result<DiffFile, Error> {
    get_diff_file_with_checkpoint(repo_path, target, path, &|| Ok(()))
}

pub fn get_diff_file_with_checkpoint(
    repo_path: &str,
    target: &DiffTarget,
    path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<DiffFile, Error> {
    checkpoint()?;
    validated_diff_path(path)?;
    let files = get_diff_path_validated(repo_path, target, path, false, checkpoint)?;
    select_diff_file(files, path)
}

pub fn select_diff_file(files: Vec<DiffFile>, path: &str) -> Result<DiffFile, Error> {
    files
        .into_iter()
        .find(|file| {
            file.old_path.as_deref() == Some(path) || file.new_path.as_deref() == Some(path)
        })
        .ok_or_else(missing_diff_file)
}

pub fn get_diff_path_whitespace_with_checkpoint(
    repo_path: &str,
    target: &DiffTarget,
    path: &str,
    ignore_whitespace: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    validated_diff_path(path)?;
    if ignore_whitespace
        && matches!(
            target,
            DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead | DiffTarget::TreeToIndex { .. }
        )
    {
        return Err(Error::Validation { reason: WHITESPACE_LIVE_TARGET.to_string() });
    }
    get_diff_path_validated(repo_path, target, path, ignore_whitespace, checkpoint)
}

fn get_diff_path_validated(
    repo_path: &str,
    target: &DiffTarget,
    path: &str,
    ignore_whitespace: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    let requested = validated_diff_path(path)?;
    with_read_repository(repo_path, |repo| {
        let staged = matches!(target, DiffTarget::IndexToHead | DiffTarget::TreeToIndex { .. });
        let live = matches!(
            target,
            DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead | DiffTarget::TreeToIndex { .. }
        );
        let directory = path.ends_with('/')
            || repo.workdir().is_some_and(|root| root.join(&requested).is_dir());
        let snapshot = if live {
            Some(if directory {
                crate::staging::snapshot(repo)?
            } else {
                crate::staging::snapshot_path(repo, path)?
            })
        } else {
            None
        };
        let mut diff = pathspec_diff(repo, target, &[path], ignore_whitespace)?;
        if !path.ends_with('/')
            && let DiffTarget::TreeToWorkdir { sha } = target
            && let Some(index) = selected_delta_index(&diff, Some(path))?
        {
            let delta = diff.get_delta(index).ok_or_else(missing_diff_file)?;
            if matches!(delta.status(), Delta::Added | Delta::Deleted) {
                let mut partner = None;
                for cross_directory in [false, true] {
                    let candidates = workdir_rename_candidates(
                        repo,
                        sha,
                        path,
                        delta.status(),
                        cross_directory,
                        checkpoint,
                    )?;
                    let mut paths = Vec::with_capacity(candidates.len() + 1);
                    paths.push(path);
                    paths.extend(candidates.iter().map(String::as_str));
                    let candidate_diff = pathspec_diff(repo, target, &paths, ignore_whitespace)?;
                    let candidate_index = selected_delta_index(&candidate_diff, Some(path))?;
                    if let Some(candidate_index) = candidate_index {
                        let candidate = candidate_diff
                            .get_delta(candidate_index)
                            .ok_or_else(missing_diff_file)?;
                        if candidate.status() == Delta::Renamed {
                            let other = if delta.status() == Delta::Added {
                                candidate.old_file().path_bytes()
                            } else {
                                candidate.new_file().path_bytes()
                            }
                            .ok_or_else(missing_diff_file)?;
                            partner = Some(crate::path_identity::encode(other));
                            break;
                        }
                    }
                }
                if let Some(partner) = partner {
                    diff = pathspec_diff(repo, target, &[path, &partner], ignore_whitespace)?;
                }
            }
        }
        if (!matches!(target, DiffTarget::TreeToWorkdir { .. }) || path.ends_with('/'))
            && diff.deltas().any(|delta| {
                matches!(delta.status(), Delta::Added | Delta::Deleted | Delta::Untracked)
            })
        {
            checkpoint()?;
            let mut paths = vec![path.to_owned()];
            if !directory && matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead)
            {
                if let Some(index) = selected_delta_index(&diff, Some(path))? {
                    let delta = diff.get_delta(index).ok_or_else(missing_diff_file)?;
                    paths.extend(live_rename_candidates(repo, target, delta, path, checkpoint)?);
                }
            } else {
                let stamp = match target {
                    DiffTarget::WorkdirToIndex
                    | DiffTarget::IndexToHead
                    | DiffTarget::TreeToIndex { .. } => {
                        Some(crate::staging::rename_snapshot(repo)?)
                    }
                    _ => None,
                };
                let pairs = rename_pairs(repo, target, stamp, checkpoint)?;
                for (old, new) in pairs {
                    checkpoint()?;
                    if path_component_matches(&old, &requested, path.ends_with('/'))?
                        || path_component_matches(&new, &requested, path.ends_with('/'))?
                    {
                        paths.push(old);
                        paths.push(new);
                    }
                }
            }
            if paths.len() > 1 {
                diff = pathspec_diff(
                    repo,
                    target,
                    &paths.iter().map(String::as_str).collect::<Vec<_>>(),
                    ignore_whitespace,
                )?;
            }
        }
        let descendants = diff.deltas().any(|delta| {
            [delta.old_file().path(), delta.new_file().path()].into_iter().flatten().any(
                |candidate| candidate != requested.as_path() && candidate.starts_with(&requested),
            )
        });
        let selected = if path.ends_with('/') || descendants {
            None
        } else {
            selected_delta_index(&diff, Some(path))?
        };
        let mut files = match selected {
            Some(index) => collect_diff_file_at(&diff, index, checkpoint)?,
            None => collect_diff_files(&diff, checkpoint)?,
        };
        if let Some(snapshot) = snapshot {
            for (file_index, file) in files.iter_mut().enumerate() {
                checkpoint()?;
                if file.hunks.is_empty() {
                    continue;
                }
                let patch_index = match selected {
                    Some(index) => index,
                    None => file_index,
                };
                let mut patch = git2::Patch::from_diff(&diff, patch_index)
                    .map_err(|err| git_err("selection_patch", err))?
                    .ok_or_else(crate::staging::selection_error)?;
                let patch_oid = patch_identity(&mut patch)?;
                for (hunk_index, hunk) in file.hunks.iter_mut().enumerate() {
                    checkpoint()?;
                    hunk.selection = Some(shared_types::HunkSelection {
                        id: selection_id(&snapshot, &patch_oid, hunk_index, staged)?,
                        lines: shared_types::HunkLineSelection::WholeHunk,
                    });
                }
            }
            let current = if directory {
                crate::staging::snapshot(repo)?
            } else {
                crate::staging::snapshot_path(repo, path)?
            };
            if snapshot != current {
                return Err(crate::staging::selection_error());
            }
        }
        checkpoint()?;
        attach_selected_context(repo, &diff, &mut files, target, None, selected, None)?;
        let working =
            matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. });
        augment_lfs_metadata(repo, &mut files, working, checkpoint)?;
        if working {
            mark_unchanged_lfs_files(repo, &diff, &mut files, checkpoint)?;
        }
        Ok(files)
    })
}

fn rename_pairs(
    repo: &Repository,
    target: &DiffTarget,
    snapshot: Option<Oid>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<(String, String)>, Error> {
    let state = match target {
        DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead | DiffTarget::TreeToIndex { .. } => {
            vec![snapshot.ok_or_else(missing_diff_file)?]
        }
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            vec![resolve_tree(repo, old_sha)?.id(), resolve_tree(repo, new_sha)?.id()]
        }
        DiffTarget::EmptyTreeToTree { new_sha } => vec![resolve_tree(repo, new_sha)?.id()],
        DiffTarget::TreeToWorkdir { sha } => {
            vec![resolve_tree(repo, sha)?.id(), crate::staging::rename_snapshot(repo)?]
        }
    };
    let config = repo.config().map_err(|error| git_err("diff_rename_config", error))?;
    let settings = RENAME_CONFIG
        .iter()
        .map(|key| config_identity_value(&config, key))
        .collect::<Result<Vec<_>, _>>()?;
    let target_key = format!("{target:?}");
    let cache = RENAME_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    {
        let entries = cache
            .lock()
            .map_err(|_| Error::Diff { detail: "Rename cache is unavailable".to_string() })?;
        if let Some(entry) = entries.iter().find(|entry| {
            entry.repository == repo.path()
                && entry.target == target_key
                && entry.state == state
                && entry.config == settings
        }) {
            return Ok(entry.pairs.clone());
        }
    }
    checkpoint()?;
    let listed = match target {
        DiffTarget::WorkdirToIndex => live_diff(repo, false, false)?,
        DiffTarget::IndexToHead => live_diff(repo, true, false)?,
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            tree_diff(repo, Some(old_sha), new_sha, true)?
        }
        DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(repo, None, new_sha, true)?,
        DiffTarget::TreeToWorkdir { sha } => workdir_diff(repo, sha)?,
        DiffTarget::TreeToIndex { old_sha } => tree_to_index_diff(repo, old_sha)?,
    };
    let mut pairs = Vec::new();
    for delta in listed.deltas() {
        checkpoint()?;
        if delta.status() == Delta::Renamed {
            let old = delta.old_file().path_bytes().ok_or_else(missing_diff_file)?;
            let new = delta.new_file().path_bytes().ok_or_else(missing_diff_file)?;
            pairs.push((crate::path_identity::encode(old), crate::path_identity::encode(new)));
        }
    }
    let mut entries = cache
        .lock()
        .map_err(|_| Error::Diff { detail: "Rename cache is unavailable".to_string() })?;
    if let Some(entry) = entries.iter().find(|entry| {
        entry.repository == repo.path()
            && entry.target == target_key
            && entry.state == state
            && entry.config == settings
    }) {
        return Ok(entry.pairs.clone());
    }
    if entries.len() == RENAME_CACHE_CAPACITY {
        entries.pop_front();
    }
    entries.push_back(RenameCacheEntry {
        repository: repo.path().to_path_buf(),
        target: target_key,
        state,
        config: settings,
        pairs: pairs.clone(),
    });
    Ok(pairs)
}

fn path_component_matches(
    candidate: &str,
    requested: &std::path::Path,
    directory: bool,
) -> Result<bool, Error> {
    let candidate = crate::path_identity::decode(candidate)?;
    let requested: std::path::PathBuf = requested.components().collect();
    let requested = requested.as_os_str().as_bytes();
    Ok((!directory && candidate == requested)
        || candidate.strip_prefix(requested).is_some_and(|suffix| suffix.first() == Some(&b'/')))
}

fn pathspec_diff<'repo>(
    repo: &'repo Repository,
    target: &DiffTarget,
    paths: &[&str],
    ignore_whitespace: bool,
) -> Result<Diff<'repo>, Error> {
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).show_binary(true).ignore_whitespace(ignore_whitespace);
    options.include_typechange(true).update_index(false);
    for path in paths {
        options
            .pathspec(crate::path_identity::decode(path)?)
            .map_err(|err| git_err(PATHSPEC_OPERATION, err))?;
    }
    let mut diff = match target {
        DiffTarget::WorkdirToIndex => {
            options
                .include_untracked(true)
                .recurse_untracked_dirs(true)
                .show_untracked_content(true);
            comparing_edits(repo, GitEnvironmentPolicy::ScrubInherited, || {
                repo.diff_index_to_workdir(None, Some(&mut options))
                    .map_err(|err| git_err("diff_index_to_workdir", err))
            })?
        }
        DiffTarget::IndexToHead => {
            let tree = head_tree(repo)?;
            repo.diff_tree_to_index(tree.as_ref(), None, Some(&mut options))
                .map_err(|err| git_err("diff_tree_to_index", err))?
        }
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            let old_tree = resolve_tree(repo, old_sha)?;
            let new_tree = resolve_tree(repo, new_sha)?;
            repo.diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))
                .map_err(|err| git_err("diff_tree_to_tree", err))?
        }
        DiffTarget::EmptyTreeToTree { new_sha } => {
            let new_tree = resolve_tree(repo, new_sha)?;
            repo.diff_tree_to_tree(None, Some(&new_tree), Some(&mut options))
                .map_err(|err| git_err("diff_tree_to_tree", err))?
        }
        DiffTarget::TreeToWorkdir { sha } => {
            let tree = resolve_tree(repo, sha)?;
            comparing_edits(repo, GitEnvironmentPolicy::ScrubInherited, || {
                repo.diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
                    .map_err(|err| git_err(TREE_TO_WORKDIR_OPERATION, err))
            })?
        }
        DiffTarget::TreeToIndex { old_sha } => {
            let tree = resolve_tree(repo, old_sha)?;
            repo.diff_tree_to_index(Some(&tree), None, Some(&mut options))
                .map_err(|err| git_err("diff_tree_to_index", err))?
        }
    };
    if matches!(target, DiffTarget::TreeToTree { .. } | DiffTarget::EmptyTreeToTree { .. }) {
        detect_tree_renames(&mut diff)?;
    } else {
        detect_similar(repo, &mut diff, matches!(target, DiffTarget::WorkdirToIndex))?;
    }
    Ok(diff)
}

fn missing_diff_file() -> Error {
    Error::Diff {
        detail: "The selected changed file is no longer available. Refresh the file list."
            .to_string(),
    }
}

pub(crate) fn selected_delta_index(
    diff: &Diff<'_>,
    requested: Option<&str>,
) -> Result<Option<usize>, Error> {
    let Some(path) = requested else {
        return Ok(None);
    };
    let requested = crate::path_identity::decode(path)?;
    let mut matching = None;
    for (index, delta) in diff.deltas().enumerate() {
        if delta.old_file().path_bytes() == Some(requested.as_slice())
            || delta.new_file().path_bytes() == Some(requested.as_slice())
        {
            if matching.is_some() {
                return Err(missing_diff_file());
            }
            matching = Some(index);
        }
    }
    Ok(matching)
}

fn collect_diff_file_at(
    diff: &Diff<'_>,
    index: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    let delta = diff.get_delta(index).ok_or_else(missing_diff_file)?;
    let mut accumulator = DiffAccumulator::default();
    accumulator.push_file(&delta);
    let patch = git2::Patch::from_diff(diff, index).map_err(|err| git_err("diff_patch", err))?;
    match patch {
        Some(patch) => {
            let patch_delta = patch.delta();
            if patch_delta.old_file().is_binary() || patch_delta.new_file().is_binary() {
                accumulator.mark_binary();
            }
            for hunk_index in 0..patch.num_hunks() {
                checkpoint()?;
                let (hunk, line_count) =
                    patch.hunk(hunk_index).map_err(|err| git_err("diff_hunk", err))?;
                accumulator.push_hunk(&hunk);
                for line_index in 0..line_count {
                    checkpoint()?;
                    let line = patch
                        .line_in_hunk(hunk_index, line_index)
                        .map_err(|err| git_err("diff_line", err))?;
                    accumulator.push_line(&line);
                }
            }
        }
        None => {
            if delta.old_file().is_binary() || delta.new_file().is_binary() {
                accumulator.mark_binary();
            }
        }
    }
    if let Some(error) = accumulator.error {
        return Err(error);
    }
    Ok(accumulator.files)
}

fn attach_selected_context(
    repo: &Repository,
    diff: &Diff<'_>,
    files: &mut [DiffFile],
    target: &DiffTarget,
    requested: Option<&str>,
    selected: Option<usize>,
    retained_paths: Option<&HashSet<Vec<u8>>>,
) -> Result<(), Error> {
    let mut snapshot_batch = crate::image_blob::begin_snapshot_batch();
    let attached = attach_working_blobs(
        repo,
        diff,
        files,
        target,
        selected,
        retained_paths,
        &mut snapshot_batch,
    );
    let released = snapshot_batch.release();
    attached?;
    released?;
    match (requested, selected) {
        (Some(_), None) => Ok(()),
        (_, Some(index)) => {
            let delta = diff.get_delta(index).ok_or_else(missing_diff_file)?;
            let file = files.first_mut().ok_or_else(missing_diff_file)?;
            let old = if file.status == DiffFileStatus::Added {
                None
            } else {
                delta.old_file().path_bytes().map(<[u8]>::to_vec)
            };
            let new = if file.status == DiffFileStatus::Deleted {
                None
            } else {
                delta.new_file().path_bytes().map(<[u8]>::to_vec)
            };
            crate::diff_context::attach_context_for_file(repo, file, target, old, new)
        }
        (None, None) => crate::diff_context::attach_context(repo, diff, files, target),
    }
}

fn attach_working_blobs(
    repo: &Repository,
    diff: &Diff<'_>,
    files: &mut [DiffFile],
    target: &DiffTarget,
    selected: Option<usize>,
    retained_paths: Option<&HashSet<Vec<u8>>>,
    snapshot_batch: &mut crate::image_blob::SnapshotBatch<'_>,
) -> Result<(), Error> {
    for (position, file) in files.iter_mut().enumerate() {
        let delta = match selected {
            Some(index) => diff.get_delta(index),
            None => diff.get_delta(position),
        }
        .ok_or_else(missing_diff_file)?;
        if !matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. })
            || file.status == DiffFileStatus::Deleted
        {
            continue;
        }
        let path = delta.new_file().path_bytes().ok_or_else(missing_diff_file)?;
        if retained_paths.is_some_and(|paths| !paths.contains(path)) {
            continue;
        }
        let Some(metadata) = existing_repo_file_metadata_raw(repo, path)? else {
            continue;
        };
        let mut size = metadata.len();
        let snapshot_limit = if crate::image_blob::is_image_path(path) {
            Some(crate::image_blob::MAX_IMAGE_BLOB_BYTES)
        } else {
            None
        };
        let oid = match snapshot_limit {
            Some(limit) if size <= limit as u64 => {
                let name = file.new_path.as_deref().ok_or_else(missing_diff_file)?;
                match crate::working_file::snapshot_working_blob(repo, name, snapshot_batch, limit)?
                {
                    crate::working_file::WorkingImageHash::Ready { oid, size: actual } => {
                        size = actual;
                        Some(oid)
                    }
                    crate::working_file::WorkingImageHash::TooLarge { size: actual } => {
                        size = actual;
                        None
                    }
                }
            }
            Some(_) => None,
            None => file.new_blob.as_ref().and_then(|blob| blob.oid.clone()),
        };
        file.new_blob = Some(DiffBlob {
            working: file.new_path.clone().filter(|_| read_from_working_tree(path)).map(|path| {
                WorkingBlob { path, modified: (metadata.mtime(), metadata.mtime_nsec()) }
            }),
            oid,
            bytes: size,
            lfs: None,
        });
    }
    Ok(())
}

fn read_from_working_tree(path: &[u8]) -> bool {
    crate::uasset::is_uasset_path(path)
        || crate::sound::is_sound_path(path)
        || std::str::from_utf8(path)
            .is_ok_and(|path| crate::text_table::table_format(path).is_some())
}

pub(crate) fn augment_lfs_status(
    repo: &Repository,
    files: &mut [DiffFile],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    for file in files.iter_mut() {
        checkpoint()?;
        let mut tracked = false;
        for blob in [&mut file.old_blob, &mut file.new_blob].into_iter().flatten() {
            blob.lfs = lfs_blob_status(repo, blob)?;
            tracked |= blob.lfs.is_some();
        }
        if tracked {
            file.binary = true;
            file.hunks.clear();
        }
    }
    Ok(())
}

const MAX_LFS_TEXT_REWRITES_PER_DIFF: usize = 50;

pub(crate) fn augment_lfs_metadata(
    repo: &Repository,
    files: &mut [DiffFile],
    working: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    augment_lfs_status(repo, files, checkpoint)?;
    let root = if working { crate::working_file::working_root_or_none(repo)? } else { None };
    let mut rewritten = 0;
    for file in files.iter_mut() {
        checkpoint()?;
        if rewritten >= MAX_LFS_TEXT_REWRITES_PER_DIFF {
            break;
        }
        if lfs_text_eligible(file) && !file.has_provider_line_numbers() {
            rewritten += 1;
        }
        rewrite_lfs_text_hunks_for(repo, root.as_deref(), file, working, checkpoint)?;
    }
    Ok(())
}

const LFS_TEXT_PATCH_MAX_BYTES: usize = 4 * 1024 * 1024;
const LFS_REWRITTEN_CONTEXT_REASON: &str =
    "Unchanged context is unavailable for rewritten Git LFS content.";

pub fn is_lfs_text_pointer_change(file: &DiffFile) -> bool {
    lfs_text_eligible(file) && is_lfs_pointer_change(file)
}

pub fn is_lfs_pointer_change(file: &DiffFile) -> bool {
    [(file.old_path.as_ref(), true), (file.new_path.as_ref(), false)]
        .into_iter()
        .all(|(path, old)| path.is_none() || pointer_patch_side(file, old))
}

fn pointer_patch_side(file: &DiffFile, old: bool) -> bool {
    let mut bytes = Vec::new();
    let mut next = 1;
    for line in file.hunks.iter().flat_map(|hunk| &hunk.lines) {
        let number = if old { line.old_lineno } else { line.new_lineno };
        let Some(number) = number else { continue };
        if number != next
            || bytes.len() + line.raw_content.len() > crate::lfs_pointer::LFS_POINTER_MAX_BYTES
        {
            return false;
        }
        bytes.extend_from_slice(&line.raw_content);
        next += 1;
    }
    crate::lfs_pointer::parse_lfs_pointer(&bytes).is_some()
}

fn lfs_text_eligible(file: &DiffFile) -> bool {
    let Some(path) = file.new_path.as_deref().or(file.old_path.as_deref()) else {
        return false;
    };
    let bytes = path.as_bytes();
    !crate::image_blob::is_image_path(bytes)
        && !crate::image_blob::is_drawing_path(bytes)
        && !crate::uasset::is_uasset_path(bytes)
        && !crate::sound::is_sound_path(bytes)
}

fn working_lfs_text(root: &Path, path: &str) -> Result<Option<Vec<u8>>, Error> {
    match crate::working_file::inspect_working_blob_at(root, path, LFS_TEXT_PATCH_MAX_BYTES) {
        Ok(crate::working_file::WorkingImageInspection::Ready(inspection))
            if crate::lfs_pointer::parse_lfs_pointer(&inspection.bytes).is_none() =>
        {
            Ok(Some(inspection.bytes))
        }
        Ok(_) | Err(Error::WorkingFileStale { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn committed_lfs_text(repo: &Repository, blob: &mut DiffBlob) -> Result<Option<Vec<u8>>, Error> {
    let Some(oid) = &blob.oid else { return Ok(None) };
    if matches!(blob.lfs, Some(status) if !matches!(status, shared_types::LfsBlobStatus::Found { .. }))
        || blob.bytes > LFS_TEXT_PATCH_MAX_BYTES as u64
    {
        return Ok(None);
    }
    let oid = validated_oid(oid)?;
    let found = match repo.find_blob(oid) {
        Ok(found) => found,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err("lfs_text_blob", error)),
    };
    if blob.lfs.is_none() {
        let content = found.content();
        return Ok((content.len() <= LFS_TEXT_PATCH_MAX_BYTES).then(|| content.to_vec()));
    }
    match crate::lfs_pointer::resolve_pointer_content(
        repo,
        found.content(),
        LFS_TEXT_PATCH_MAX_BYTES,
    )? {
        crate::lfs_pointer::PointerContent::Found { bytes } => Ok(Some(bytes)),
        crate::lfs_pointer::PointerContent::Damaged { size } => {
            blob.lfs = Some(shared_types::LfsBlobStatus::Damaged { size });
            Ok(None)
        }
        _ => Ok(None),
    }
}

fn rewrite_lfs_text_hunks_for(
    repo: &Repository,
    root: Option<&Path>,
    file: &mut DiffFile,
    working: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    if !lfs_text_eligible(file) || file.has_provider_line_numbers() {
        return Ok(());
    }
    let old_path = file.old_path.clone();
    let old_bytes = match (&mut file.old_blob, old_path) {
        (Some(blob), Some(_)) => match committed_lfs_text(repo, blob)? {
            Some(bytes) => bytes,
            None => return Ok(()),
        },
        _ => Vec::new(),
    };
    let new_path = file.new_path.clone();
    let new_bytes = match (&mut file.new_blob, new_path) {
        (Some(blob), Some(path)) => {
            let content = if working {
                let Some(root) = root else { return Ok(()) };
                working_lfs_text(root, &path)?
            } else {
                committed_lfs_text(repo, blob)?
            };
            match content {
                Some(bytes) => bytes,
                None => return Ok(()),
            }
        }
        _ => Vec::new(),
    };
    apply_lfs_text_patch(file, &old_bytes, &new_bytes, checkpoint)
}

fn apply_lfs_text_patch(
    file: &mut DiffFile,
    old_bytes: &[u8],
    new_bytes: &[u8],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let old_path = file.old_path.as_deref().map(Path::new);
    let new_path = file.new_path.as_deref().map(Path::new);
    let Some(hunks) = buffer_hunks((old_path, old_bytes), (new_path, new_bytes), checkpoint)?
    else {
        return Ok(());
    };
    file.hunks = hunks;
    file.binary = false;
    file.context = None;
    file.context_unavailable_reason = Some(LFS_REWRITTEN_CONTEXT_REASON.to_owned());
    Ok(())
}

pub fn buffer_hunks(
    (old_path, old_bytes): (Option<&Path>, &[u8]),
    (new_path, new_bytes): (Option<&Path>, &[u8]),
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<Vec<DiffHunk>>, Error> {
    let mut options = DiffOptions::new();
    let patch =
        git2::Patch::from_buffers(old_bytes, old_path, new_bytes, new_path, Some(&mut options))
            .map_err(|error| git_err("buffer_patch", error))?;
    let delta = patch.delta();
    if delta.old_file().is_binary() || delta.new_file().is_binary() {
        return Ok(None);
    }
    let mut hunks = Vec::with_capacity(patch.num_hunks());
    for hunk_index in 0..patch.num_hunks() {
        checkpoint()?;
        let (hunk, line_count) =
            patch.hunk(hunk_index).map_err(|error| git_err("buffer_hunk", error))?;
        let mut lines = Vec::with_capacity(line_count);
        for line_index in 0..line_count {
            checkpoint()?;
            let line = patch
                .line_in_hunk(hunk_index, line_index)
                .map_err(|error| git_err("buffer_line", error))?;
            if let Some(origin) = line_origin(line.origin()) {
                lines.push(DiffLine {
                    origin,
                    old_lineno: line.old_lineno(),
                    new_lineno: line.new_lineno(),
                    content: String::from_utf8_lossy(line.content()).into_owned(),
                    raw_content: line.content().to_vec(),
                });
            }
        }
        hunks.push(DiffHunk {
            selection: None,
            header: String::from_utf8_lossy(hunk.header()).into_owned(),
            old_start: hunk.old_start(),
            old_lines: hunk.old_lines(),
            new_start: hunk.new_start(),
            new_lines: hunk.new_lines(),
            lines,
        });
    }
    Ok(Some(hunks))
}

fn committed_lfs_pointer(
    repo: &Repository,
    blob: &DiffBlob,
) -> Result<Option<crate::lfs_pointer::LfsPointer>, Error> {
    let worktree_only = |working: &WorkingBlob| {
        let path = working.path.as_bytes();
        crate::uasset::is_uasset_path(path) || crate::sound::is_sound_path(path)
    };
    if blob.working.as_ref().is_some_and(worktree_only) {
        return Ok(None);
    }
    let Some(oid) = &blob.oid else { return Ok(None) };
    let oid = validated_oid(oid)?;
    let odb = repo.odb().map_err(|error| git_err("lfs_status_odb", error))?;
    crate::lfs_pointer::committed_pointer(&odb, oid)
}

fn lfs_blob_status(
    repo: &Repository,
    blob: &DiffBlob,
) -> Result<Option<shared_types::LfsBlobStatus>, Error> {
    let Some(pointer) = committed_lfs_pointer(repo, blob)? else { return Ok(None) };
    crate::lfs_pointer::probe_lfs_object(repo, &pointer).map(Some)
}

fn delta_modes_by_path(diff: &Diff<'_>) -> HashMap<Vec<u8>, (FileMode, FileMode)> {
    let mut modes = HashMap::new();
    for delta in diff.deltas() {
        let path = delta.new_file().path_bytes().or_else(|| delta.old_file().path_bytes());
        if let Some(path) = path {
            modes.insert(path.to_vec(), (delta.old_file().mode(), delta.new_file().mode()));
        }
    }
    modes
}

fn mark_unchanged_lfs_files(
    repo: &Repository,
    diff: &Diff<'_>,
    files: &mut [DiffFile],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let modes = delta_modes_by_path(diff);
    for file in files.iter_mut() {
        checkpoint()?;
        let mode_changed =
            match file.new_path.as_deref().and_then(|path| modes.get(path.as_bytes())) {
                Some((old_mode, new_mode)) => old_mode != new_mode,
                None => false,
            };
        if !mode_changed && unchanged_lfs_file(repo, file, checkpoint)? {
            file.content_unchanged = true;
            file.hunks.clear();
        }
    }
    Ok(())
}

fn unchanged_lfs_file(
    repo: &Repository,
    file: &DiffFile,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    if file.status != DiffFileStatus::Modified {
        return Ok(false);
    }
    let (Some(old_blob), Some(path)) = (&file.old_blob, &file.new_path) else {
        return Ok(false);
    };
    let Some(pointer) = committed_lfs_pointer(repo, old_blob)? else { return Ok(false) };
    crate::working_file::working_file_matches_lfs_pointer(
        repo,
        path,
        pointer.size,
        &pointer.oid,
        checkpoint,
    )
}

pub(crate) fn head_tree(repo: &Repository) -> Result<Option<Tree<'_>>, Error> {
    head_commit(repo)?
        .map(|commit| commit.tree().map_err(|err| git_err("head_commit_tree", err)))
        .transpose()
}

pub(crate) fn resolve_tree<'repo>(
    repo: &'repo Repository,
    sha: &str,
) -> Result<Tree<'repo>, Error> {
    let oid = validated_oid(sha)?;
    if sha == EMPTY_TREE_SHA {
        return repo.find_tree(oid).map_err(|err| git_err("find_empty_tree", err));
    }
    let commit = repo.find_commit(oid).map_err(|err| git_err("find_commit", err))?;
    commit.tree().map_err(|err| git_err("commit_tree", err))
}

#[derive(Default)]
struct DiffAccumulator {
    files: Vec<DiffFile>,
    error: Option<Error>,
}

impl DiffAccumulator {
    fn push_file(&mut self, delta: &DiffDelta<'_>) {
        let old_path = delta.old_file().path_bytes().map(crate::path_identity::encode);
        let new_path = delta.new_file().path_bytes().map(crate::path_identity::encode);
        let status = file_status(delta.status());

        self.files.push(DiffFile {
            old_path,
            new_path,
            status,
            binary: false,
            old_blob: (status != DiffFileStatus::Added).then(|| DiffBlob {
                working: None,
                oid: (!delta.old_file().id().is_zero()).then(|| delta.old_file().id().to_string()),
                bytes: delta.old_file().size(),
                lfs: None,
            }),
            new_blob: (status != DiffFileStatus::Deleted).then(|| DiffBlob {
                working: None,
                oid: (!delta.new_file().id().is_zero()).then(|| delta.new_file().id().to_string()),
                bytes: delta.new_file().size(),
                lfs: None,
            }),
            encoding: None,
            hunks: Vec::new(),
            context: None,
            context_unavailable_reason: None,
            content_unchanged: false,
        });
    }

    fn mark_binary(&mut self) {
        match self.files.last_mut() {
            Some(file) => file.binary = true,
            None => self.error = Some(unexpected_callback_order("binary")),
        }
    }

    fn push_hunk(&mut self, hunk: &GitDiffHunk<'_>) {
        let header = String::from_utf8_lossy(hunk.header()).into_owned();
        let new_hunk = DiffHunk {
            selection: None,
            header,
            old_start: hunk.old_start(),
            old_lines: hunk.old_lines(),
            new_start: hunk.new_start(),
            new_lines: hunk.new_lines(),
            lines: Vec::new(),
        };

        match self.files.last_mut() {
            Some(file) => file.hunks.push(new_hunk),
            None => self.error = Some(unexpected_callback_order("hunk")),
        }
    }

    fn push_line(&mut self, line: &GitDiffLine<'_>) {
        let Some(origin) = line_origin(line.origin()) else {
            return;
        };

        let content = String::from_utf8_lossy(line.content()).into_owned();
        let new_line = DiffLine {
            origin,
            old_lineno: line.old_lineno(),
            new_lineno: line.new_lineno(),
            content,
            raw_content: line.content().to_vec(),
        };

        match self.files.last_mut().and_then(|file| file.hunks.last_mut()) {
            Some(hunk) => hunk.lines.push(new_line),
            None => self.error = Some(unexpected_callback_order("line")),
        }
    }
}

fn unexpected_callback_order(callback: &'static str) -> Error {
    Error::Diff { detail: format!("git2 diff callback order violated at {callback} callback") }
}

pub(crate) fn file_status(status: Delta) -> DiffFileStatus {
    match status {
        Delta::Added | Delta::Untracked => DiffFileStatus::Added,
        Delta::Deleted => DiffFileStatus::Deleted,
        Delta::Renamed => DiffFileStatus::Renamed,
        Delta::Copied => DiffFileStatus::Copied,
        Delta::Typechange => DiffFileStatus::TypeChanged,
        Delta::Modified
        | Delta::Unmodified
        | Delta::Ignored
        | Delta::Unreadable
        | Delta::Conflicted => DiffFileStatus::Modified,
    }
}

fn line_origin(origin: char) -> Option<DiffLineOrigin> {
    match origin {
        ' ' => Some(DiffLineOrigin::Context),
        '+' => Some(DiffLineOrigin::Addition),
        '-' => Some(DiffLineOrigin::Deletion),
        _ => None,
    }
}

fn collect_diff_files(
    diff: &Diff<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    collect_diff_files_with_progress(diff, checkpoint, &|_, _| Ok(()))
}

fn collect_diff_files_with_progress(
    diff: &Diff<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    progress: &dyn Fn(u32, u32) -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    let total = u32::try_from(diff.deltas().len())
        .map_err(|_| Error::Diff { detail: "Diff file count exceeds progress range".to_owned() })?;
    progress(0, total)?;
    let mut completed = 0;
    let accumulator = RefCell::new(DiffAccumulator::default());

    let check = || {
        let mut state = accumulator.borrow_mut();
        if state.error.is_some() {
            return false;
        }
        if let Err(error) = checkpoint() {
            state.error = Some(error);
            return false;
        }
        true
    };
    let mut file_cb = |delta: DiffDelta<'_>, _progress: f32| -> bool {
        if !check() {
            return false;
        }
        if completed > 0
            && let Err(error) = progress(completed, total)
        {
            accumulator.borrow_mut().error = Some(error);
            return false;
        }
        accumulator.borrow_mut().push_file(&delta);
        completed += 1;
        true
    };
    let mut binary_cb = |_delta: DiffDelta<'_>, _binary: DiffBinary<'_>| -> bool {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().mark_binary();
        true
    };
    let mut hunk_cb = |_delta: DiffDelta<'_>, hunk: GitDiffHunk<'_>| -> bool {
        if !check() {
            return false;
        }
        accumulator.borrow_mut().push_hunk(&hunk);
        true
    };
    let mut line_cb =
        |_delta: DiffDelta<'_>, _hunk: Option<GitDiffHunk<'_>>, line: GitDiffLine<'_>| -> bool {
            if !check() {
                return false;
            }
            accumulator.borrow_mut().push_line(&line);
            true
        };

    let traversal =
        diff.foreach(&mut file_cb, Some(&mut binary_cb), Some(&mut hunk_cb), Some(&mut line_cb));

    let DiffAccumulator { files, error } = accumulator.into_inner();
    match error {
        Some(err) => Err(err),
        None => {
            traversal.map_err(|err| git_err("diff_foreach", err))?;
            if completed > 0 {
                progress(completed, total)?;
            }
            Ok(files)
        }
    }
}

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use git2::{
    AttrCheckFlags, AttrValue, Delta, Diff, DiffBinary, DiffDelta, DiffFindOptions,
    DiffHunk as GitDiffHunk, DiffLine as GitDiffLine,
};
use git2::{DiffOptions, FileMode, ObjectType, Oid, Repository, Tree};
use shared_errors::Error;
use shared_types::{
    DiffFile, DiffFileStatus, DiffFileSummary, DiffHunk, DiffLine, DiffLineOrigin, DiffTarget,
};

use crate::{
    repository::{git_err, open_repository, with_read_repository},
    validation::{existing_repo_file_metadata_raw, validated_diff_path, validated_oid},
};

const TREE_TO_WORKDIR_OPERATION: &str = "diff_tree_to_workdir_with_index";
const MAX_TARGET_REF_BYTES: usize = 4096;
const CONTENT_ATTRIBUTES: [&str; 7] = ["text", "eol", "crlf", "diff", "binary", "filter", "ident"];
const CONTENT_CONFIG: [&str; 2] = ["core.autocrlf", "core.eol"];
const RENAME_CACHE_REPOSITORIES: usize = 32;

type WorkdirRenameCache = HashMap<(String, String), HashMap<String, CachedRename>>;

type FileStamp = (u64, i64, i64, i64, i64, i64);

#[derive(Clone, PartialEq, Eq)]
struct RenameStamp {
    config: Vec<Option<String>>,
    index: Option<FileStamp>,
    directory: Option<FileStamp>,
    selected: Option<FileStamp>,
    partner: Option<FileStamp>,
}

#[derive(Clone)]
struct CachedRename {
    partner: Option<String>,
    stamp: RenameStamp,
}

static WORKDIR_RENAME_CACHE: OnceLock<Mutex<WorkdirRenameCache>> = OnceLock::new();

fn rename_cache() -> &'static Mutex<WorkdirRenameCache> {
    WORKDIR_RENAME_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rename_cache_error() -> Error {
    Error::Diff { detail: "Rename cache is unavailable".to_string() }
}

fn cache_rename_paths<'cache>(
    cache: &'cache mut WorkdirRenameCache,
    repo_path: &str,
    sha: &str,
) -> Result<&'cache mut HashMap<String, CachedRename>, Error> {
    let key = (repo_path.to_string(), sha.to_string());
    if !cache.contains_key(&key) && cache.len() >= RENAME_CACHE_REPOSITORIES {
        let expired = cache.keys().next().cloned().ok_or_else(rename_cache_error)?;
        cache.remove(&expired);
    }
    Ok(cache.entry(key).or_default())
}

fn rename_metadata(path: &std::path::Path) -> Result<Option<FileStamp>, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some((
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino() as i64,
            metadata.ctime(),
            metadata.ctime_nsec(),
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(Error::Diff { detail: format!("Rename metadata is unavailable: {error}") })
        }
    }
}

fn rename_stamp(
    repo: &Repository,
    path: &str,
    partner: Option<&str>,
) -> Result<RenameStamp, Error> {
    let selected = crate::validation::validated_index_entry_path(repo, path)?;
    let parent = selected.parent().ok_or_else(missing_diff_file)?;
    let index = repo.index().map_err(|error| git_err("rename_index", error))?;
    let index_path = index.path().ok_or_else(missing_diff_file)?;
    let config = repo.config().map_err(|error| git_err("diff_rename_config", error))?;
    let settings = RENAME_CONFIG
        .iter()
        .map(|key| config_identity_value(&config, key))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RenameStamp {
        config: settings,
        index: rename_metadata(index_path)?,
        directory: rename_metadata(parent)?,
        selected: rename_metadata(&selected)?,
        partner: partner
            .map(|path| crate::validation::validated_index_entry_path(repo, path))
            .transpose()?
            .map(|path| rename_metadata(&path))
            .transpose()?
            .flatten(),
    })
}

fn cache_workdir_renames(
    repo: &Repository,
    repo_path: &str,
    sha: &str,
    diff: &Diff<'_>,
) -> Result<(), Error> {
    let mut paths = HashMap::new();
    for delta in diff.deltas() {
        match delta.status() {
            Delta::Renamed => {
                let old = delta.old_file().path_bytes().ok_or_else(missing_diff_file)?;
                let new = delta.new_file().path_bytes().ok_or_else(missing_diff_file)?;
                let old = crate::path_identity::encode(old);
                let new = crate::path_identity::encode(new);
                paths.insert(
                    old.clone(),
                    CachedRename {
                        partner: Some(new.clone()),
                        stamp: rename_stamp(repo, &old, Some(&new))?,
                    },
                );
                paths.insert(
                    new.clone(),
                    CachedRename {
                        partner: Some(old.clone()),
                        stamp: rename_stamp(repo, &new, Some(&old))?,
                    },
                );
            }
            Delta::Added | Delta::Deleted => {
                let path = delta.new_file().path_bytes().or_else(|| delta.old_file().path_bytes());
                let path = path.ok_or_else(missing_diff_file)?;
                let path = crate::path_identity::encode(path);
                paths.insert(
                    path.clone(),
                    CachedRename { partner: None, stamp: rename_stamp(repo, &path, None)? },
                );
            }
            _ => {}
        }
    }
    let mut cache = rename_cache().lock().map_err(|_| rename_cache_error())?;
    *cache_rename_paths(&mut cache, repo_path, sha)? = paths;
    Ok(())
}

fn cached_rename_partner(
    repo: &Repository,
    repo_path: &str,
    sha: &str,
    path: &str,
) -> Result<Option<Option<String>>, Error> {
    let cache = rename_cache().lock().map_err(|_| rename_cache_error())?;
    let cached = cache
        .get(&(repo_path.to_string(), sha.to_string()))
        .and_then(|paths| paths.get(path).cloned());
    match cached {
        Some(cached) if cached.stamp == rename_stamp(repo, path, cached.partner.as_deref())? => {
            Ok(Some(cached.partner))
        }
        _ => Ok(None),
    }
}

fn cache_selected_rename(
    repo: &Repository,
    repo_path: &str,
    sha: &str,
    path: &str,
    partner: Option<&str>,
) -> Result<(), Error> {
    let mut cache = rename_cache().lock().map_err(|_| rename_cache_error())?;
    let paths = cache_rename_paths(&mut cache, repo_path, sha)?;
    paths.insert(
        path.to_string(),
        CachedRename {
            partner: partner.map(str::to_string),
            stamp: rename_stamp(repo, path, partner)?,
        },
    );
    if let Some(partner) = partner {
        paths.insert(
            partner.to_string(),
            CachedRename {
                partner: Some(path.to_string()),
                stamp: rename_stamp(repo, partner, Some(path))?,
            },
        );
    }
    Ok(())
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

const RENAME_CONFIG: [&str; 2] = ["diff.renames", "diff.renameLimit"];
const RENAME_CACHE_CAPACITY: usize = 8;

struct RenameCacheEntry {
    repository: PathBuf,
    target: String,
    state: Vec<Oid>,
    config: Vec<Option<String>>,
    pairs: Vec<(String, String)>,
}

static RENAME_CACHE: OnceLock<Mutex<VecDeque<RenameCacheEntry>>> = OnceLock::new();

fn detect_similar(diff: &mut Diff<'_>) -> Result<(), Error> {
    let mut options = DiffFindOptions::new();
    options.by_config();
    diff.find_similar(Some(&mut options)).map_err(|err| git_err("diff_find_similar", err))
}

pub(crate) fn detect_tree_renames(diff: &mut Diff<'_>) -> Result<(), Error> {
    let mut options = DiffFindOptions::new();
    options.renames(true);
    diff.find_similar(Some(&mut options)).map_err(|err| git_err("diff_find_similar", err))
}

pub fn diff_workdir_to_index(repo_path: &str) -> Result<Vec<DiffFile>, Error> {
    selectable_diff(repo_path, false, &|| Ok(()))
}

pub fn diff_index_to_head(repo_path: &str) -> Result<Vec<DiffFile>, Error> {
    selectable_diff(repo_path, true, &|| Ok(()))
}

fn selectable_diff(
    repo_path: &str,
    staged: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let snapshot = crate::staging::snapshot(&repo)?;
        let diff = live_diff(&repo, staged, false)?;
        let mut files = collect_diff_files(&diff, checkpoint)?;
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
        let target = if staged { DiffTarget::IndexToHead } else { DiffTarget::WorkdirToIndex };
        checkpoint()?;
        attach_selected_context(&repo, &diff, &mut files, &target, None, None)?;
        checkpoint()?;
        if snapshot != crate::staging::snapshot(&repo)? {
            return Err(crate::staging::selection_error());
        }
        Ok(files)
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
    let mut options = DiffOptions::new();
    options.reverse(reverse).disable_pathspec_match(true).show_binary(true);
    let mut diff = if staged {
        let tree = head_tree(repo)?;
        repo.diff_tree_to_index(tree.as_ref(), None, Some(&mut options))
            .map_err(|err| git_err("diff_tree_to_index", err))?
    } else {
        if include_untracked {
            options
                .include_untracked(true)
                .recurse_untracked_dirs(true)
                .show_untracked_content(true);
        }
        repo.diff_index_to_workdir(None, Some(&mut options))
            .map_err(|err| git_err("diff_index_to_workdir", err))?
    };
    detect_similar(&mut diff)?;
    Ok(diff)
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
    tree_diff_files(repo_path, Some(old_sha), new_sha, &|| Ok(()))
}

pub(crate) fn tree_diff<'repo>(
    repo: &'repo Repository,
    old_sha: Option<&str>,
    new_sha: &str,
) -> Result<Diff<'repo>, Error> {
    let old_tree = old_sha.map(|sha| resolve_tree(repo, sha)).transpose()?;
    let new_tree = resolve_tree(repo, new_sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true);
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
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let diff = tree_diff(&repo, old_sha, new_sha)?;
        let mut files = collect_diff_files(&diff, checkpoint)?;
        let target = match old_sha {
            Some(old_sha) => DiffTarget::TreeToTree {
                old_sha: old_sha.to_string(),
                new_sha: new_sha.to_string(),
            },
            None => DiffTarget::EmptyTreeToTree { new_sha: new_sha.to_string() },
        };
        checkpoint()?;
        attach_selected_context(&repo, &diff, &mut files, &target, None, None)?;
        checkpoint()?;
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
    let tree = resolve_tree(repo, sha)?;
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true);
    if include_untracked {
        options.include_untracked(true).recurse_untracked_dirs(true).show_untracked_content(true);
    }
    let mut diff = repo
        .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
        .map_err(|err| git_err(TREE_TO_WORKDIR_OPERATION, err))?;
    detect_similar(&mut diff)?;
    Ok(diff)
}

fn workdir_diff_files(
    repo_path: &str,
    sha: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    with_read_repository(repo_path, |repo| {
        let diff = workdir_diff(&repo, sha)?;
        cache_workdir_renames(&repo, repo_path, sha, &diff)?;
        let mut files = collect_diff_files(&diff, checkpoint)?;
        let target = DiffTarget::TreeToWorkdir { sha: sha.to_string() };
        checkpoint()?;
        attach_selected_context(&repo, &diff, &mut files, &target, None, None)?;
        checkpoint()?;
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
    let mut files = collect_diff_files(&diff, checkpoint)?;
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
        .recurse_ignored_dirs(true);
    for delta in diff.deltas() {
        checkpoint()?;
        let path = match delta.status() {
            Delta::Deleted => delta.old_file().path_bytes(),
            _ => delta.new_file().path_bytes(),
        }
        .ok_or_else(|| Error::Diff { detail: "WIP diff entry has no path".to_string() })?;
        options.pathspec(path.to_vec());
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
    crate::diff_context::attach_context(
        &repo,
        &diff,
        &mut files,
        &DiffTarget::TreeToWorkdir { sha: base.to_string() },
    )?;
    let mut retained = Vec::with_capacity(files.len());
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
    }
    checkpoint()?;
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
    match target {
        DiffTarget::WorkdirToIndex => selectable_diff(repo_path, false, checkpoint),
        DiffTarget::IndexToHead => selectable_diff(repo_path, true, checkpoint),
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            tree_diff_files(repo_path, Some(old_sha), new_sha, checkpoint)
        }
        DiffTarget::EmptyTreeToTree { new_sha } => {
            tree_diff_files(repo_path, None, new_sha, checkpoint)
        }
        DiffTarget::TreeToWorkdir { sha } => workdir_diff_files(repo_path, sha, checkpoint),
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
    with_read_repository(repo_path, |repo| {
        let diff = match target {
            DiffTarget::WorkdirToIndex => {
                live_diff_with_untracked(&repo, false, false, !tracked_only)?
            }
            DiffTarget::IndexToHead => live_diff(&repo, true, false)?,
            DiffTarget::TreeToTree { old_sha, new_sha } => {
                tree_diff(&repo, Some(old_sha), new_sha)?
            }
            DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(&repo, None, new_sha)?,
            DiffTarget::TreeToWorkdir { sha } => workdir_diff(&repo, sha)?,
        };
        if let DiffTarget::TreeToWorkdir { sha } = target {
            cache_workdir_renames(&repo, repo_path, sha, &diff)?;
        }
        checkpoint()?;
        diff.deltas()
            .map(|delta| {
                checkpoint()?;
                Ok(DiffFileSummary {
                    old_path: delta.old_file().path_bytes().map(crate::path_identity::encode),
                    new_path: delta.new_file().path_bytes().map(crate::path_identity::encode),
                    status: file_status(delta.status()),
                    identity: summary_identity(&repo, target, &delta)?,
                })
            })
            .collect()
    })
}

fn summary_identity(
    repo: &Repository,
    target: &DiffTarget,
    delta: &DiffDelta<'_>,
) -> Result<Option<String>, Error> {
    let old = delta.old_file();
    let new = delta.new_file();
    let old_id = if !old.exists() {
        Some(Oid::ZERO_SHA1)
    } else if old.is_valid_id() {
        Some(old.id())
    } else {
        None
    };
    let new_identity = if !new.exists() {
        Some(Oid::ZERO_SHA1.to_string())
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
            None => Some(Oid::ZERO_SHA1.to_string()),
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

fn config_identity_value(config: &git2::Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_entry(key) {
        Ok(entry) => Ok(Some(
            entry.value().map_err(|error| git_err("diff_summary_config", error))?.to_string(),
        )),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err("diff_summary_config", error)),
    }
}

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
    let files = get_diff_path_validated(repo_path, target, path, checkpoint)?;
    files
        .into_iter()
        .find(|file| {
            file.old_path.as_deref() == Some(path) || file.new_path.as_deref() == Some(path)
        })
        .ok_or_else(missing_diff_file)
}

pub fn get_diff_path_with_checkpoint(
    repo_path: &str,
    target: &DiffTarget,
    path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    validated_diff_path(path)?;
    get_diff_path_validated(repo_path, target, path, checkpoint)
}

fn get_diff_path_validated(
    repo_path: &str,
    target: &DiffTarget,
    path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFile>, Error> {
    checkpoint()?;
    let requested = validated_diff_path(path)?;
    with_read_repository(repo_path, |repo| {
        let staged = matches!(target, DiffTarget::IndexToHead);
        let live = matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead);
        let snapshot = if live { Some(crate::staging::snapshot(&repo)?) } else { None };
        let mut diff = pathspec_diff(&repo, target, &[path])?;
        if !path.ends_with('/')
            && let DiffTarget::TreeToWorkdir { sha } = target
            && let Some(index) = selected_delta_index(&diff, Some(path))?
        {
            let delta = diff.get_delta(index).ok_or_else(missing_diff_file)?;
            if matches!(delta.status(), Delta::Added | Delta::Deleted) {
                let partner = match cached_rename_partner(&repo, repo_path, sha, path)? {
                    Some(partner) => partner,
                    None => {
                        let mut partner = None;
                        for cross_directory in [false, true] {
                            let candidates = workdir_rename_candidates(
                                &repo,
                                sha,
                                path,
                                delta.status(),
                                cross_directory,
                                checkpoint,
                            )?;
                            let mut paths = Vec::with_capacity(candidates.len() + 1);
                            paths.push(path);
                            paths.extend(candidates.iter().map(String::as_str));
                            let candidate_diff = pathspec_diff(&repo, target, &paths)?;
                            let candidate_index =
                                selected_delta_index(&candidate_diff, Some(path))?;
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
                        cache_selected_rename(&repo, repo_path, sha, path, partner.as_deref())?;
                        partner
                    }
                };
                if let Some(partner) = partner {
                    diff = pathspec_diff(&repo, target, &[path, &partner])?;
                }
            }
        }
        if (!matches!(target, DiffTarget::TreeToWorkdir { .. }) || path.ends_with('/'))
            && diff.deltas().any(|delta| matches!(delta.status(), Delta::Added | Delta::Deleted))
        {
            checkpoint()?;
            let pairs = rename_pairs(&repo, target, snapshot, checkpoint)?;
            let mut paths = vec![path.to_owned()];
            for (old, new) in pairs {
                checkpoint()?;
                if path_component_matches(&old, &requested, path.ends_with('/'))?
                    || path_component_matches(&new, &requested, path.ends_with('/'))?
                {
                    paths.push(old);
                    paths.push(new);
                }
            }
            if paths.len() > 1 {
                diff = pathspec_diff(
                    &repo,
                    target,
                    &paths.iter().map(String::as_str).collect::<Vec<_>>(),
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
            if snapshot != crate::staging::snapshot(&repo)? {
                return Err(crate::staging::selection_error());
            }
        }
        checkpoint()?;
        attach_selected_context(&repo, &diff, &mut files, target, None, selected)?;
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
        DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead => {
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
        DiffTarget::TreeToTree { old_sha, new_sha } => tree_diff(repo, Some(old_sha), new_sha)?,
        DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(repo, None, new_sha)?,
        DiffTarget::TreeToWorkdir { sha } => workdir_diff(repo, sha)?,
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
) -> Result<Diff<'repo>, Error> {
    let mut options = DiffOptions::new();
    options.disable_pathspec_match(true).show_binary(true);
    for path in paths {
        options.pathspec(crate::path_identity::decode(path)?);
    }
    let mut diff = match target {
        DiffTarget::WorkdirToIndex => {
            options
                .include_untracked(true)
                .recurse_untracked_dirs(true)
                .show_untracked_content(true);
            repo.diff_index_to_workdir(None, Some(&mut options))
                .map_err(|err| git_err("diff_index_to_workdir", err))?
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
            repo.diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
                .map_err(|err| git_err(TREE_TO_WORKDIR_OPERATION, err))?
        }
    };
    if matches!(target, DiffTarget::TreeToTree { .. } | DiffTarget::EmptyTreeToTree { .. }) {
        detect_tree_renames(&mut diff)?;
    } else {
        detect_similar(&mut diff)?;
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
) -> Result<(), Error> {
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

pub(crate) fn head_tree(repo: &Repository) -> Result<Option<Tree<'_>>, Error> {
    match repo.head() {
        Ok(reference) => {
            let commit =
                reference.peel_to_commit().map_err(|err| git_err("head_peel_to_commit", err))?;
            let tree = commit.tree().map_err(|err| git_err("head_commit_tree", err))?;
            Ok(Some(tree))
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

pub(crate) fn resolve_tree<'repo>(
    repo: &'repo Repository,
    sha: &str,
) -> Result<Tree<'repo>, Error> {
    let oid = validated_oid(sha)?;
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
            hunks: Vec::new(),
            context: None,
            context_unavailable_reason: None,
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
        Delta::Modified
        | Delta::Typechange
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
        accumulator.borrow_mut().push_file(&delta);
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
            Ok(files)
        }
    }
}

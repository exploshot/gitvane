use std::collections::HashSet;
use std::path::{Component, Path};

use git2::{Delta, Diff, DiffFile, ErrorCode, FileMode, Odb, Patch, Repository};
use rustix::fs::{open, openat, statat, AtFlags, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffTarget};

use crate::diff::{
    live_diff, live_diff_with_untracked, tree_diff, validate_single_file, workdir_diff,
};
use crate::repository::{git_err, open_repository};
use crate::review_diff::{MAX_REVIEW_DIFF_FILES, MAX_REVIEW_DIFF_PATCH_BYTES};
use crate::validation::validated_path;

pub const MAX_STATS_PATHS: usize = 32;
const COUNT_OVERFLOW: &str = "Diff line counts exceed the supported range";
const MISSING_STATS_PATH: &str = "Diff entry has no path";
const STATS_COUNT_OVERFLOW: &str = "Diff file count exceeds the supported range";
const OP_DIFF_OBJECT_SIZE: &str = "diff_count_object_size";
const OP_DIFF_WORKDIR_SIZE: &str = "diff_count_workdir_size";
const NON_RELATIVE_STATS_PATH: &str = "Diff path is not relative to the repository root";
const MISSING_WORKDIR: &str = "Repository has no working directory";
const INVALID_STATS_ANCESTOR: &str =
    "Diff path has a symlinked or non-directory working directory ancestor";
const WORKDIR_SIZE_OVERFLOW: &str = "Diff working directory size exceeds the supported range";
const OP_DIFF_CONFIG: &str = "diff_count_config";
const CORE_SYMLINKS_KEY: &str = "core.symlinks";

fn core_symlinks_enabled(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(OP_DIFF_CONFIG, error))?;
    match config.get_bool(CORE_SYMLINKS_KEY) {
        Ok(enabled) => Ok(enabled),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(OP_DIFF_CONFIG, error)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WorkdirEntryIdentity {
    device: u64,
    inode: u64,
    is_symlink: bool,
}

struct DeltaStatsOptions<'a> {
    workdir_new: bool,
    core_symlinks: bool,
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
}

fn workdir_entry_metadata(repo: &Repository, relative: &Path) -> Result<Stat, Error> {
    let root = repo.workdir().ok_or_else(|| Error::Diff { detail: MISSING_WORKDIR.to_string() })?;
    let file_name = relative
        .file_name()
        .ok_or_else(|| Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() })?;
    let parent = relative
        .parent()
        .ok_or_else(|| Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() })?;
    let directory_flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
    let mut path = root.to_path_buf();
    let mut directory =
        open(root, directory_flags, Mode::empty()).map_err(|error| Error::Repo {
            operation: OP_DIFF_WORKDIR_SIZE,
            path: Some(path.clone()),
            detail: error.to_string(),
        })?;
    for component in parent.components() {
        path.push(component.as_os_str());
        directory = openat(&directory, component.as_os_str(), directory_flags, Mode::empty())
            .map_err(|error| match error {
                Errno::LOOP | Errno::NOTDIR => {
                    Error::Validation { reason: INVALID_STATS_ANCESTOR.to_string() }
                }
                _ => Error::Repo {
                    operation: OP_DIFF_WORKDIR_SIZE,
                    path: Some(path.clone()),
                    detail: error.to_string(),
                },
            })?;
    }
    path.push(file_name);
    statat(&directory, file_name, AtFlags::SYMLINK_NOFOLLOW).map_err(|error| Error::Repo {
        operation: OP_DIFF_WORKDIR_SIZE,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn verify_workdir_entry_unchanged(
    repo: &Repository,
    relative: &Path,
    before: WorkdirEntryIdentity,
) -> Result<(), Error> {
    let metadata = workdir_entry_metadata(repo, relative)?;
    let after = WorkdirEntryIdentity {
        device: metadata.st_dev,
        inode: metadata.st_ino,
        is_symlink: FileType::from_raw_mode(metadata.st_mode).is_symlink(),
    };
    if after != before {
        return Err(Error::WorkdirFileReplaced { path: relative.to_string_lossy().into_owned() });
    }
    Ok(())
}

pub fn get_diff_file_stats(
    repo_path: &str,
    target: &DiffTarget,
    paths: &[String],
) -> Result<Vec<DiffFileStats>, Error> {
    get_diff_file_stats_with_checkpoint(repo_path, target, paths, false, &|| Ok(()))
}

pub fn get_diff_file_stats_with_checkpoint(
    repo_path: &str,
    target: &DiffTarget,
    paths: &[String],
    tracked_only: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<DiffFileStats>, Error> {
    checkpoint()?;
    if paths.len() > MAX_STATS_PATHS || paths.iter().collect::<HashSet<_>>().len() != paths.len() {
        return Err(Error::Validation {
            reason: format!(
                "Diff count requests accept at most {MAX_STATS_PATHS} unique file paths"
            ),
        });
    }
    for path in paths {
        validated_path(path)?;
    }
    let repo = open_repository(repo_path)?;
    let core_symlinks = core_symlinks_enabled(&repo)?;
    let workdir_new =
        matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. });
    if paths.is_empty() {
        let diff = match target {
            DiffTarget::WorkdirToIndex => {
                live_diff_with_untracked(&repo, false, false, None, !tracked_only)?
            }
            DiffTarget::IndexToHead => live_diff(&repo, true, false, None)?,
            DiffTarget::TreeToTree { old_sha, new_sha } => {
                tree_diff(&repo, Some(old_sha), new_sha, None)?
            }
            DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(&repo, None, new_sha, None)?,
            DiffTarget::TreeToWorkdir { sha } => workdir_diff(&repo, sha, None)?,
        };
        let odb = repo.odb().map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
        let options = DeltaStatsOptions { workdir_new, core_symlinks, checkpoint };
        let total = diff.deltas().len();
        let mut stats = Vec::new();
        let mut bytes = 0u64;
        for (index, delta) in diff.deltas().enumerate() {
            checkpoint()?;
            if index >= MAX_REVIEW_DIFF_FILES {
                stats.push(truncated_stats(stats.len(), total)?);
                break;
            }
            let (old_bytes, _) =
                file_bytes(&repo, &odb, delta.old_file(), false, options.core_symlinks)?;
            let (new_bytes, _) = file_bytes(
                &repo,
                &odb,
                delta.new_file(),
                options.workdir_new && delta.status() != Delta::Deleted,
                options.core_symlinks,
            )?;
            let next_bytes =
                bytes.checked_add(old_bytes).and_then(|size| size.checked_add(new_bytes));
            let Some(next_bytes) =
                next_bytes.filter(|size| *size <= MAX_REVIEW_DIFF_PATCH_BYTES as u64)
            else {
                stats.push(truncated_stats(stats.len(), total)?);
                break;
            };
            bytes = next_bytes;
            let path = delta
                .new_file()
                .path()
                .or_else(|| delta.old_file().path())
                .ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?
                .to_string_lossy()
                .into_owned();
            stats.push(stat_for_delta(&repo, &odb, &diff, index, path, &options)?);
            checkpoint()?;
        }
        return Ok(stats);
    }
    paths
        .iter()
        .map(|path| {
            checkpoint()?;
            let stats = match file_stats(&repo, target, path, core_symlinks, checkpoint) {
                Ok(stats) => stats,
                Err(error) => {
                    DiffFileStats::Unavailable { path: path.clone(), reason: error.to_string() }
                }
            };
            checkpoint()?;
            Ok(stats)
        })
        .collect()
}

fn file_bytes(
    repo: &Repository,
    odb: &Odb<'_>,
    file: DiffFile<'_>,
    workdir_side: bool,
    core_symlinks: bool,
) -> Result<(u64, Option<WorkdirEntryIdentity>), Error> {
    if file.mode() == FileMode::Commit {
        return Ok((0, None));
    }
    if workdir_side {
        let relative =
            file.path().ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?;
        if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
            return Err(Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() });
        }
        let metadata = workdir_entry_metadata(repo, relative)?;
        let entry_is_symlink = FileType::from_raw_mode(metadata.st_mode).is_symlink();
        let expected_symlink = file.mode() == FileMode::Link;
        let symlink_state_unsafe =
            if expected_symlink { entry_is_symlink != core_symlinks } else { entry_is_symlink };
        if symlink_state_unsafe {
            return Err(Error::WorkdirFileReplaced {
                path: relative.to_string_lossy().into_owned(),
            });
        }
        let bytes = u64::try_from(metadata.st_size)
            .map_err(|_| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
        let identity = WorkdirEntryIdentity {
            device: metadata.st_dev,
            inode: metadata.st_ino,
            is_symlink: entry_is_symlink,
        };
        return Ok((bytes, Some(identity)));
    }
    if file.id().is_zero() {
        return Ok((0, None));
    }
    let (bytes, _) =
        odb.read_header(file.id()).map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
    let bytes =
        u64::try_from(bytes).map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })?;
    Ok((bytes, None))
}

fn truncated_stats(shown: usize, total: usize) -> Result<DiffFileStats, Error> {
    Ok(DiffFileStats::Truncated {
        shown: u32::try_from(shown)
            .map_err(|_| Error::Diff { detail: STATS_COUNT_OVERFLOW.to_string() })?,
        total: u32::try_from(total)
            .map_err(|_| Error::Diff { detail: STATS_COUNT_OVERFLOW.to_string() })?,
    })
}

fn file_stats(
    repo: &Repository,
    target: &DiffTarget,
    path: &str,
    core_symlinks: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<DiffFileStats, Error> {
    let diff = match target {
        DiffTarget::WorkdirToIndex => live_diff(repo, false, false, Some(path))?,
        DiffTarget::IndexToHead => live_diff(repo, true, false, Some(path))?,
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            tree_diff(repo, Some(old_sha), new_sha, Some(path))?
        }
        DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(repo, None, new_sha, Some(path))?,
        DiffTarget::TreeToWorkdir { sha } => workdir_diff(repo, sha, Some(path))?,
    };
    validate_single_file(&diff, Some(path))?;
    let odb = repo.odb().map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
    let workdir_new =
        matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. });
    let options = DeltaStatsOptions { workdir_new, core_symlinks, checkpoint };
    stat_for_delta(repo, &odb, &diff, 0, path.to_string(), &options)
}

fn stat_for_delta(
    repo: &Repository,
    odb: &Odb<'_>,
    diff: &Diff<'_>,
    index: usize,
    path: String,
    options: &DeltaStatsOptions<'_>,
) -> Result<DiffFileStats, Error> {
    let delta = diff.get_delta(index).ok_or_else(|| Error::Diff {
        detail: "The selected changed file is no longer available".to_string(),
    })?;
    let (old_bytes, _) = file_bytes(repo, odb, delta.old_file(), false, options.core_symlinks)?;
    let workdir_side = options.workdir_new && delta.status() != Delta::Deleted;
    let (new_bytes, new_identity) =
        file_bytes(repo, odb, delta.new_file(), workdir_side, options.core_symlinks)?;
    (options.checkpoint)()?;
    if let Some(identity) = new_identity {
        let relative = delta
            .new_file()
            .path()
            .ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?;
        verify_workdir_entry_unchanged(repo, relative, identity)?;
    }
    let patch =
        Patch::from_diff(diff, index).map_err(|error| git_err("diff_count_patch", error))?;
    let binary = delta.old_file().is_binary() || delta.new_file().is_binary();
    let (additions, deletions) = match patch {
        Some(patch) => {
            let (_, additions, deletions) =
                patch.line_stats().map_err(|error| git_err("diff_count_lines", error))?;
            (additions, deletions)
        }
        None => (0, 0),
    };
    Ok(DiffFileStats::Ready {
        path,
        additions: u32::try_from(additions)
            .map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })?,
        deletions: u32::try_from(deletions)
            .map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })?,
        binary,
        old_bytes,
        new_bytes,
    })
}

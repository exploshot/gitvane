use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use git2::{
    AttrCheckFlags, AttrValue, Delta, Diff, DiffFile, DiffOptions, ErrorCode, FileMode, Odb, Patch,
    Repository,
};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, Stat, fstat, open, openat, readlinkat_raw, statat,
};
use rustix::io::Errno;
use shared_errors::Error;
use shared_types::agent_run_changes::{
    AgentRunChangedFile, MAX_CHANGED_FILES, MAX_CHANGED_PATHS_BYTES,
};
use shared_types::text_safety::escape_control;
use shared_types::{DiffFileStats, DiffTarget, LfsBlobStatus};

use crate::diff::{
    file_status, live_diff, live_diff_restricted, live_diff_with_untracked, tree_diff,
    tree_to_index_diff, workdir_diff,
};
use crate::repository::{core_symlinks_enabled, git_err, open_repository};
use crate::review_diff::MAX_REVIEW_DIFF_PATCH_BYTES;
use crate::validation::validated_diff_path;

pub const MAX_STATS_PATHS: usize = 32;
const MISSING_SELECTED_FILE: &str = "The selected changed file is no longer available";
const AMBIGUOUS_SELECTED_FILE: &str =
    "The selected changed file is no longer available. Refresh the file list.";
const COUNT_OVERFLOW: &str = "Diff line counts exceed the supported range";
const MISSING_STATS_PATH: &str = "Diff entry has no path";
const STATS_COUNT_OVERFLOW: &str = "Diff file count exceeds the supported range";
const OP_DIFF_OBJECT_SIZE: &str = "diff_count_object_size";
const OP_DIFF_WORKDIR_SIZE: &str = "diff_count_workdir_size";
const NON_RELATIVE_STATS_PATH: &str = "Diff path is not relative to the repository root";
const INVALID_STATS_ANCESTOR: &str =
    "Diff path has a symlinked or non-directory working directory ancestor";
const WORKDIR_SIZE_OVERFLOW: &str = "Diff working directory size exceeds the supported range";
const OP_DIFF_CONFIG: &str = "diff_count_config";
const DIFF_ATTRIBUTE: &str = "diff";

fn buffer_diff_options(repo: &Repository, path: &Path) -> Result<DiffOptions, Error> {
    let attribute = repo
        .get_attr_bytes(path, DIFF_ATTRIBUTE, AttrCheckFlags::FILE_THEN_INDEX)
        .map_err(|error| git_err(OP_DIFF_CONFIG, error))?;
    let mut options = DiffOptions::new();
    match AttrValue::from_bytes(attribute) {
        AttrValue::False => {
            options.force_binary(true);
        }
        AttrValue::True => {
            options.force_text(true);
        }
        AttrValue::String(driver) => {
            let config = repo.config().map_err(|error| git_err(OP_DIFF_CONFIG, error))?;
            let key = format!("diff.{driver}.binary");
            let entry = match config.get_entry(&key) {
                Ok(entry) => Some(entry),
                Err(error) if error.code() == ErrorCode::NotFound => None,
                Err(error) => return Err(git_err(OP_DIFF_CONFIG, error)),
            };
            let configured = entry
                .as_ref()
                .map(|entry| entry.value())
                .transpose()
                .map_err(|error| git_err(OP_DIFF_CONFIG, error))?;
            let binary = configured
                .map(git2::Config::parse_bool)
                .transpose()
                .map_err(|error| git_err(OP_DIFF_CONFIG, error))?;
            match binary {
                Some(true) => {
                    options.force_binary(true);
                }
                Some(false) => {
                    options.force_text(true);
                }
                None => {}
            }
        }
        AttrValue::Unspecified | AttrValue::Bytes(_) => {}
    }
    Ok(options)
}

struct DeltaStatsOptions<'a> {
    workdir_new: bool,
    core_symlinks: bool,
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
}

#[derive(Clone, Copy)]
enum SelectedDelta {
    Missing,
    One(usize),
    Ambiguous,
}

fn select_delta(selection: &mut SelectedDelta, index: usize) {
    *selection = match selection {
        SelectedDelta::Missing => SelectedDelta::One(index),
        SelectedDelta::One(_) | SelectedDelta::Ambiguous => SelectedDelta::Ambiguous,
    };
}

fn unavailable_stats(paths: &[String], reason: String) -> Vec<DiffFileStats> {
    paths
        .iter()
        .map(|path| DiffFileStats::Unavailable { path: path.clone(), reason: reason.clone() })
        .collect()
}

fn entry_replaced(relative: &Path) -> Error {
    Error::WorkdirFileReplaced { path: relative.to_string_lossy().into_owned() }
}

fn entry_errno(relative: &Path, path: &Path, error: Errno) -> Error {
    match error {
        Errno::LOOP | Errno::NOTDIR | Errno::NOENT | Errno::INVAL => entry_replaced(relative),
        _ => Error::Repo {
            operation: OP_DIFF_WORKDIR_SIZE,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        },
    }
}

fn workdir_entry_parent(
    repo: &Repository,
    relative: &Path,
) -> Result<(std::os::fd::OwnedFd, std::path::PathBuf), Error> {
    if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
        return Err(Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() });
    }
    let root = repo.workdir().ok_or_else(|| Error::Diff {
        detail: shared_errors::BARE_REPOSITORY_SENTENCE.to_string(),
    })?;
    if !root.is_absolute() {
        return Err(Error::Validation { reason: INVALID_STATS_ANCESTOR.to_string() });
    }
    let file_name = relative
        .file_name()
        .ok_or_else(|| Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() })?;
    let parent = relative
        .parent()
        .ok_or_else(|| Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() })?;
    let directory_flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
    let mut path = std::path::PathBuf::from("/");
    let mut directory =
        open(&path, directory_flags, Mode::empty()).map_err(|error| Error::Repo {
            operation: OP_DIFF_WORKDIR_SIZE,
            path: Some(path.clone()),
            detail: error.to_string(),
        })?;
    let walk = root
        .components()
        .map(|component| (component, true))
        .chain(parent.components().map(|component| (component, false)));
    for (component, in_root) in walk {
        if component == Component::RootDir {
            continue;
        }
        let Component::Normal(name) = component else {
            return Err(Error::Validation { reason: INVALID_STATS_ANCESTOR.to_string() });
        };
        path.push(name);
        directory =
            openat(&directory, name, directory_flags, Mode::empty()).map_err(
                |error| match error {
                    Errno::LOOP | Errno::NOTDIR if in_root => {
                        Error::Validation { reason: INVALID_STATS_ANCESTOR.to_string() }
                    }
                    Errno::LOOP | Errno::NOTDIR | Errno::NOENT if !in_root => {
                        entry_replaced(relative)
                    }
                    _ => Error::Repo {
                        operation: OP_DIFF_WORKDIR_SIZE,
                        path: Some(path.clone()),
                        detail: error.to_string(),
                    },
                },
            )?;
    }
    path.push(file_name);
    Ok((directory, path))
}

fn workdir_entry_metadata(repo: &Repository, relative: &Path) -> Result<Stat, Error> {
    let (directory, path) = workdir_entry_parent(repo, relative)?;
    let file_name = relative
        .file_name()
        .ok_or_else(|| Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() })?;
    statat(&directory, file_name, AtFlags::SYMLINK_NOFOLLOW)
        .map_err(|error| entry_errno(relative, &path, error))
}

fn workdir_entry_content(
    repo: &Repository,
    relative: &Path,
    expected_symlink: bool,
    core_symlinks: bool,
    max_bytes: usize,
) -> Result<Vec<u8>, Error> {
    let (directory, path) = workdir_entry_parent(repo, relative)?;
    let file_name = relative
        .file_name()
        .ok_or_else(|| Error::Validation { reason: NON_RELATIVE_STATS_PATH.to_string() })?;
    let replaced = || entry_replaced(relative);
    if expected_symlink && core_symlinks {
        let metadata = statat(&directory, file_name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| entry_errno(relative, &path, error))?;
        if !FileType::from_raw_mode(metadata.st_mode).is_symlink() {
            return Err(replaced());
        }
        let size = usize::try_from(metadata.st_size)
            .map_err(|_| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
        if size > max_bytes {
            return Err(Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() });
        }
        let mut buffer = vec![0; size.saturating_add(1)];
        let length = readlinkat_raw(&directory, file_name, buffer.as_mut_slice())
            .map_err(|error| entry_errno(relative, &path, error))?;
        if length > size {
            return Err(replaced());
        }
        buffer.truncate(length);
        return Ok(buffer);
    }
    let descriptor = openat(
        &directory,
        file_name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| entry_errno(relative, &path, error))?;
    let metadata = fstat(&descriptor).map_err(|error| Error::Repo {
        operation: OP_DIFF_WORKDIR_SIZE,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    if !FileType::from_raw_mode(metadata.st_mode).is_file() {
        return Err(replaced());
    }
    let size = usize::try_from(metadata.st_size)
        .map_err(|_| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
    if size > max_bytes {
        return Err(Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() });
    }
    let mut content = Vec::with_capacity(size);
    std::fs::File::from(descriptor)
        .take((max_bytes as u64) + 1)
        .read_to_end(&mut content)
        .map_err(|error| Error::Repo {
            operation: OP_DIFF_WORKDIR_SIZE,
            path: Some(path),
            detail: error.to_string(),
        })?;
    if content.len() > max_bytes {
        return Err(Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() });
    }
    Ok(content)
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
        validated_diff_path(path)?;
    }
    let repo = open_repository(repo_path)?;
    let core_symlinks = core_symlinks_enabled(&repo, OP_DIFF_CONFIG, OP_DIFF_CONFIG)?;
    let workdir_new =
        matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. });
    if paths.is_empty() {
        let diff = match target {
            DiffTarget::WorkdirToIndex => {
                live_diff_with_untracked(&repo, false, false, !tracked_only)?
            }
            DiffTarget::IndexToHead => live_diff(&repo, true, false)?,
            DiffTarget::TreeToTree { old_sha, new_sha } => {
                tree_diff(&repo, Some(old_sha), new_sha, true)?
            }
            DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(&repo, None, new_sha, true)?,
            DiffTarget::TreeToWorkdir { sha } => workdir_diff(&repo, sha)?,
            DiffTarget::TreeToIndex { old_sha } => tree_to_index_diff(&repo, old_sha)?,
        };
        let odb = repo.odb().map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
        let options = DeltaStatsOptions { workdir_new, core_symlinks, checkpoint };
        let total = diff.deltas().len();
        let mut stats = Vec::new();
        let mut bytes = 0u64;
        for (index, delta) in diff.deltas().enumerate() {
            checkpoint()?;
            let path = delta
                .new_file()
                .path_bytes()
                .or_else(|| delta.old_file().path_bytes())
                .ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?
                .to_owned();
            let path = crate::path_identity::encode(&path);
            let sizes = file_bytes(&repo, &odb, delta.old_file(), false, options.core_symlinks)
                .and_then(|old_bytes| {
                    let new_bytes = file_bytes(
                        &repo,
                        &odb,
                        delta.new_file(),
                        options.workdir_new && delta.status() != Delta::Deleted,
                        options.core_symlinks,
                    )?;
                    Ok((old_bytes, new_bytes))
                });
            let (old_bytes, new_bytes) = match sizes {
                Ok(sizes) => sizes,
                Err(error @ Error::WorkdirFileReplaced { .. }) => {
                    stats.push(DiffFileStats::Unavailable { path, reason: error.to_string() });
                    continue;
                }
                Err(error) => return Err(error),
            };
            let next_bytes =
                bytes.checked_add(old_bytes).and_then(|size| size.checked_add(new_bytes));
            let Some(next_bytes) =
                next_bytes.filter(|size| *size <= MAX_REVIEW_DIFF_PATCH_BYTES as u64)
            else {
                stats.push(truncated_stats(stats.len(), total)?);
                break;
            };
            bytes = next_bytes;
            match stat_for_delta(&repo, &odb, &diff, index, path.clone(), &options) {
                Ok(entry) => stats.push(entry),
                Err(error @ Error::WorkdirFileReplaced { .. }) => {
                    stats.push(DiffFileStats::Unavailable { path, reason: error.to_string() });
                }
                Err(error) => return Err(error),
            }
            checkpoint()?;
        }
        return Ok(stats);
    }
    let diff = match target {
        DiffTarget::WorkdirToIndex => match present_tracked_names(&repo, paths)? {
            Some(names) => live_diff_restricted(&repo, false, false, true, &names),
            None => live_diff(&repo, false, false),
        },
        DiffTarget::IndexToHead => live_diff(&repo, true, false),
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            tree_diff(&repo, Some(old_sha), new_sha, true)
        }
        DiffTarget::EmptyTreeToTree { new_sha } => tree_diff(&repo, None, new_sha, true),
        DiffTarget::TreeToWorkdir { sha } => workdir_diff(&repo, sha),
        DiffTarget::TreeToIndex { old_sha } => tree_to_index_diff(&repo, old_sha),
    };
    let diff = match diff {
        Ok(diff) => diff,
        Err(error) => return Ok(unavailable_stats(paths, error.to_string())),
    };
    let odb = match repo.odb() {
        Ok(odb) => odb,
        Err(error) => {
            return Ok(unavailable_stats(paths, git_err(OP_DIFF_OBJECT_SIZE, error).to_string()));
        }
    };
    let options = DeltaStatsOptions { workdir_new, core_symlinks, checkpoint };
    let mut selected: HashMap<PathBuf, SelectedDelta> = paths
        .iter()
        .map(|path| Ok((validated_diff_path(path)?, SelectedDelta::Missing)))
        .collect::<Result<_, Error>>()?;
    for (index, delta) in diff.deltas().enumerate() {
        if (index + 1) % MAX_STATS_PATHS == 0 {
            checkpoint()?;
        }
        let old_path = delta.old_file().path();
        let new_path = delta.new_file().path();
        if let Some(path) = old_path
            && let Some(selection) = selected.get_mut(path)
        {
            select_delta(selection, index);
        }
        if let Some(path) = new_path.filter(|path| Some(*path) != old_path)
            && let Some(selection) = selected.get_mut(path)
        {
            select_delta(selection, index);
        }
    }
    paths
        .iter()
        .map(|path| {
            checkpoint()?;
            let relative = validated_diff_path(path)?;
            let result = match selected.get(&relative) {
                Some(SelectedDelta::One(index)) => {
                    stat_for_delta(&repo, &odb, &diff, *index, path.clone(), &options)
                }
                Some(SelectedDelta::Ambiguous) => {
                    Err(Error::Diff { detail: AMBIGUOUS_SELECTED_FILE.to_string() })
                }
                Some(SelectedDelta::Missing) | None => {
                    Err(Error::Diff { detail: MISSING_SELECTED_FILE.to_string() })
                }
            };
            let stats = match result {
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

pub(crate) fn changed_files(
    repo: &Repository,
    diff: &Diff<'_>,
    workdir_new: bool,
    skipped: &dyn Fn(&[u8]) -> bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Vec<AgentRunChangedFile>, u64), Error> {
    let core_symlinks = core_symlinks_enabled(repo, OP_DIFF_CONFIG, OP_DIFF_CONFIG)?;
    let odb = repo.odb().map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
    let options = DeltaStatsOptions { workdir_new, core_symlinks, checkpoint };
    let mut files = Vec::new();
    let (mut total, mut path_bytes, mut content_bytes) = (0u64, 0usize, 0u64);
    for (index, delta) in diff.deltas().enumerate() {
        checkpoint()?;
        let raw = delta
            .new_file()
            .path_bytes()
            .or_else(|| delta.old_file().path_bytes())
            .ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?;
        if skipped(raw) {
            continue;
        }
        total += 1;
        let encoded = crate::path_identity::encode(raw);
        let path = escape_control(&encoded);
        path_bytes = path_bytes.saturating_add(path.len());
        if files.len() >= MAX_CHANGED_FILES || path_bytes > MAX_CHANGED_PATHS_BYTES {
            continue;
        }
        let new_side = workdir_new && delta.status() != Delta::Deleted;
        let sized =
            file_bytes(repo, &odb, delta.old_file(), false, core_symlinks).and_then(|old| {
                let new = file_bytes(repo, &odb, delta.new_file(), new_side, core_symlinks)?;
                Ok(old.saturating_add(new))
            });
        let counted = match sized {
            Ok(size)
                if content_bytes.saturating_add(size) <= MAX_REVIEW_DIFF_PATCH_BYTES as u64 =>
            {
                content_bytes += size;
                stat_for_delta(repo, &odb, diff, index, encoded, &options).map(Some)
            }
            Ok(_) => Ok(None),
            Err(error) => Err(error),
        };
        checkpoint()?;
        let (added, removed, binary) = match counted {
            Ok(Some(DiffFileStats::Ready { additions, deletions, binary, .. })) => {
                ((!binary).then_some(additions), (!binary).then_some(deletions), binary)
            }
            Ok(Some(DiffFileStats::Lfs { .. })) => (None, None, true),
            Ok(_) | Err(Error::WorkdirFileReplaced { .. } | Error::Diff { .. }) => {
                (None, None, false)
            }
            Err(error) => return Err(error),
        };
        files.push(AgentRunChangedFile {
            path,
            status: file_status(delta.status()),
            added,
            removed,
            binary,
        });
    }
    Ok((files, total))
}

fn present_tracked_names(
    repo: &Repository,
    paths: &[String],
) -> Result<Option<Vec<Vec<u8>>>, Error> {
    let index = repo.index().map_err(|error| git_err(OP_DIFF_CONFIG, error))?;
    let mut names = Vec::with_capacity(paths.len());
    for path in paths {
        let relative = validated_diff_path(path)?;
        let tracked = index.get_path(&relative, 0).is_some()
            && repo.workdir().is_some_and(|root| root.join(&relative).symlink_metadata().is_ok());
        if !tracked {
            return Ok(None);
        }
        names.push(crate::path_identity::decode(path)?);
    }
    Ok(Some(names))
}

fn file_bytes(
    repo: &Repository,
    odb: &Odb<'_>,
    file: DiffFile<'_>,
    workdir_side: bool,
    core_symlinks: bool,
) -> Result<u64, Error> {
    if matches!(file.mode(), FileMode::Commit | FileMode::Tree) {
        return Ok(0);
    }
    if workdir_side {
        let relative =
            file.path().ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?;
        let metadata = workdir_entry_metadata(repo, relative)?;
        let file_type = FileType::from_raw_mode(metadata.st_mode);
        let entry_is_symlink = file_type.is_symlink();
        let expected_symlink = file.mode() == FileMode::Link;
        let symlink_state_unsafe =
            if expected_symlink { entry_is_symlink != core_symlinks } else { !file_type.is_file() };
        if symlink_state_unsafe {
            return Err(Error::WorkdirFileReplaced {
                path: relative.to_string_lossy().into_owned(),
            });
        }
        let bytes = u64::try_from(metadata.st_size)
            .map_err(|_| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
        return Ok(bytes);
    }
    if file.id().is_zero() {
        return Ok(0);
    }
    let (bytes, _) =
        odb.read_header(file.id()).map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
    let bytes =
        u64::try_from(bytes).map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })?;
    Ok(bytes)
}

fn truncated_stats(shown: usize, total: usize) -> Result<DiffFileStats, Error> {
    Ok(DiffFileStats::Truncated {
        shown: u32::try_from(shown)
            .map_err(|_| Error::Diff { detail: STATS_COUNT_OVERFLOW.to_string() })?,
        total: u32::try_from(total)
            .map_err(|_| Error::Diff { detail: STATS_COUNT_OVERFLOW.to_string() })?,
    })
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
    let workdir_side = options.workdir_new
        && delta.status() != Delta::Deleted
        && !matches!(delta.new_file().mode(), FileMode::Commit | FileMode::Tree);
    let current = if workdir_side {
        None
    } else {
        crate::lfs_pointer::committed_pointer(odb, delta.new_file().id())?
    };
    if let Some(pointer) = current {
        let status = crate::lfs_pointer::probe_lfs_object(repo, &pointer)?;
        return Ok(DiffFileStats::Lfs { path, status });
    }
    if let Some(pointer) = crate::lfs_pointer::committed_pointer(odb, delta.old_file().id())? {
        let status = if delta.status() == Delta::Deleted {
            crate::lfs_pointer::probe_lfs_object(repo, &pointer)?
        } else {
            let new_file = delta.new_file();
            let size = file_bytes(repo, odb, new_file, workdir_side, options.core_symlinks)?;
            LfsBlobStatus::Found { size }
        };
        return Ok(DiffFileStats::Lfs { path, status });
    }
    let old_bytes = file_bytes(repo, odb, delta.old_file(), false, options.core_symlinks)?;
    let mut new_bytes =
        file_bytes(repo, odb, delta.new_file(), workdir_side, options.core_symlinks)?;
    (options.checkpoint)()?;
    let (additions, deletions, binary) = if workdir_side {
        let remaining_bytes = (MAX_REVIEW_DIFF_PATCH_BYTES as u64)
            .checked_sub(old_bytes)
            .ok_or_else(|| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
        let remaining_bytes = usize::try_from(remaining_bytes)
            .map_err(|_| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
        let relative = delta
            .new_file()
            .path()
            .ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_string() })?;
        let new_content = workdir_entry_content(
            repo,
            relative,
            delta.new_file().mode() == FileMode::Link,
            options.core_symlinks,
            remaining_bytes,
        )?;
        new_bytes = u64::try_from(new_content.len())
            .map_err(|_| Error::Diff { detail: WORKDIR_SIZE_OVERFLOW.to_string() })?;
        let new_content = if delta.new_file().mode() == FileMode::Link {
            new_content
        } else {
            repo.filter_to_odb(relative, &new_content)
                .map_err(|error| git_err("diff_count_filter", error))?
        };
        let old_content = if delta.old_file().id().is_zero() {
            Vec::new()
        } else {
            odb.read(delta.old_file().id())
                .map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?
                .data()
                .to_vec()
        };
        let mut diff_options = buffer_diff_options(repo, relative)?;
        let patch = Patch::from_buffers(
            &old_content,
            delta.old_file().path(),
            &new_content,
            delta.new_file().path(),
            Some(&mut diff_options),
        )
        .map_err(|error| git_err("diff_count_patch", error))?;
        let (_, additions, deletions) =
            patch.line_stats().map_err(|error| git_err("diff_count_lines", error))?;
        let patch_delta = patch.delta();
        let binary = patch_delta.old_file().is_binary() || patch_delta.new_file().is_binary();
        (additions, deletions, binary)
    } else {
        let patch =
            Patch::from_diff(diff, index).map_err(|error| git_err("diff_count_patch", error))?;
        match patch {
            Some(patch) => {
                let (_, additions, deletions) =
                    patch.line_stats().map_err(|error| git_err("diff_count_lines", error))?;
                let binary = delta.old_file().is_binary() || delta.new_file().is_binary();
                (additions, deletions, binary)
            }
            None => {
                let binary = delta.old_file().is_binary() || delta.new_file().is_binary();
                (0, 0, binary)
            }
        }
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

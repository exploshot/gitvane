use std::collections::HashSet;

use git2::{Diff, DiffFile, FileMode, Odb, Patch, Repository};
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
        let total = diff.deltas().len();
        let mut stats = Vec::new();
        let mut bytes = 0u64;
        for (index, delta) in diff.deltas().enumerate() {
            checkpoint()?;
            if index >= MAX_REVIEW_DIFF_FILES {
                stats.push(truncated_stats(stats.len(), total)?);
                break;
            }
            let old_bytes = object_bytes(&odb, delta.old_file())?;
            let new_bytes = object_bytes(&odb, delta.new_file())?;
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
            stats.push(stat_for_delta(&diff, index, path)?);
            checkpoint()?;
        }
        return Ok(stats);
    }
    paths
        .iter()
        .map(|path| {
            checkpoint()?;
            let stats = match file_stats(&repo, target, path) {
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

fn object_bytes(odb: &Odb<'_>, file: DiffFile<'_>) -> Result<u64, Error> {
    if file.id().is_zero() || file.mode() == FileMode::Commit {
        return Ok(0);
    }
    let (bytes, _) =
        odb.read_header(file.id()).map_err(|error| git_err(OP_DIFF_OBJECT_SIZE, error))?;
    u64::try_from(bytes).map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })
}

fn truncated_stats(shown: usize, total: usize) -> Result<DiffFileStats, Error> {
    Ok(DiffFileStats::Truncated {
        shown: u32::try_from(shown)
            .map_err(|_| Error::Diff { detail: STATS_COUNT_OVERFLOW.to_string() })?,
        total: u32::try_from(total)
            .map_err(|_| Error::Diff { detail: STATS_COUNT_OVERFLOW.to_string() })?,
    })
}

fn file_stats(repo: &Repository, target: &DiffTarget, path: &str) -> Result<DiffFileStats, Error> {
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
    stat_for_delta(&diff, 0, path.to_string())
}

fn stat_for_delta(diff: &Diff<'_>, index: usize, path: String) -> Result<DiffFileStats, Error> {
    let patch =
        Patch::from_diff(diff, index).map_err(|error| git_err("diff_count_patch", error))?;
    let delta = diff.get_delta(index).ok_or_else(|| Error::Diff {
        detail: "The selected changed file is no longer available".to_string(),
    })?;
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
        old_bytes: delta.old_file().size(),
        new_bytes: delta.new_file().size(),
    })
}

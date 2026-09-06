use std::collections::HashSet;

use git2::{DiffOptions, Patch, Repository};
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffTarget};

use crate::diff::{live_diff, resolve_tree, validate_single_file};
use crate::repository::{git_err, open_repository};
use crate::validation::validated_path;

const MAX_STATS_PATHS: usize = 32;
const INVALID_STATS_BATCH: &str = "Diff count requests require 1 to 32 unique file paths";
const COUNT_OVERFLOW: &str = "Diff line counts exceed the supported range";

pub fn get_diff_file_stats(
    repo_path: &str,
    target: &DiffTarget,
    paths: &[String],
) -> Result<Vec<DiffFileStats>, Error> {
    if paths.is_empty()
        || paths.len() > MAX_STATS_PATHS
        || paths.iter().collect::<HashSet<_>>().len() != paths.len()
    {
        return Err(Error::Validation { reason: INVALID_STATS_BATCH.to_string() });
    }
    for path in paths {
        validated_path(path)?;
    }
    let repo = open_repository(repo_path)?;
    Ok(paths
        .iter()
        .map(|path| match file_stats(&repo, target, path) {
            Ok(stats) => stats,
            Err(error) => {
                DiffFileStats::Unavailable { path: path.clone(), reason: error.to_string() }
            }
        })
        .collect())
}

fn file_stats(repo: &Repository, target: &DiffTarget, path: &str) -> Result<DiffFileStats, Error> {
    let diff = match target {
        DiffTarget::WorkdirToIndex => live_diff(repo, false, false, Some(path))?,
        DiffTarget::IndexToHead => live_diff(repo, true, false, Some(path))?,
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            let old_tree = resolve_tree(repo, old_sha)?;
            let new_tree = resolve_tree(repo, new_sha)?;
            let mut options = DiffOptions::new();
            options.disable_pathspec_match(true).pathspec(path);
            repo.diff_tree_to_tree(Some(&old_tree), Some(&new_tree), Some(&mut options))
                .map_err(|error| git_err("diff_count_tree_to_tree", error))?
        }
    };
    validate_single_file(&diff, Some(path))?;
    let patch = Patch::from_diff(&diff, 0).map_err(|error| git_err("diff_count_patch", error))?;
    let delta = diff.get_delta(0).ok_or_else(|| Error::Diff {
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
        path: path.to_string(),
        additions: u32::try_from(additions)
            .map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })?,
        deletions: u32::try_from(deletions)
            .map_err(|_| Error::Diff { detail: COUNT_OVERFLOW.to_string() })?,
        binary,
    })
}

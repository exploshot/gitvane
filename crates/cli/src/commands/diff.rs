use crate::commands::revision::resolve_revision;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use git_engine::MAX_STATS_PATHS;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffFileSummary, DiffTarget};
use std::path::Path;
use workspace_runtime::hunk_id::{list_hunks, HunkEntry};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "diff";
const RANGE_SEPARATOR: &str = "..";
const THREE_DOT_SEPARATOR: &str = "...";
const MALFORMED_RANGE: &str = "range must be formatted as OLD..NEW";
const MULTIPLE_PATHS_UNSUPPORTED: &str =
    "an explicit path filter accepts at most one path outside --stat";
const HUNKS_OPERATION: &str = "diffHunks";
const MISSING_STATS_PATH: &str = "Diff entry has no path";

#[derive(Serialize)]
struct HunkListing {
    operation: &'static str,
    data: Vec<HunkEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRange {
    pub old: String,
    pub new: String,
}

pub fn parse_range(value: &str) -> Result<DiffRange, Error> {
    let (old, new) = value
        .split_once(RANGE_SEPARATOR)
        .ok_or_else(|| Error::Validation { reason: MALFORMED_RANGE.to_owned() })?;
    if old.is_empty()
        || new.is_empty()
        || value.contains(THREE_DOT_SEPARATOR)
        || new.contains(RANGE_SEPARATOR)
    {
        return Err(Error::Validation { reason: MALFORMED_RANGE.to_owned() });
    }
    Ok(DiffRange { old: crate::parse_text(old)?, new: crate::parse_text(new)? })
}

#[expect(clippy::too_many_arguments, reason = "each argument is a distinct diff flag")]
pub async fn run(
    target: &Target,
    staged: bool,
    commit: Option<String>,
    range: Option<DiffRange>,
    stat: bool,
    name_only: bool,
    mut paths: Vec<String>,
    literal_first_path: bool,
) -> Result<Output, Failure> {
    let range = if range.is_none() && !staged && commit.is_none() && !literal_first_path {
        match paths.first() {
            Some(first) if first.contains(RANGE_SEPARATOR) => {
                let parsed = parse_range(first)?;
                paths.remove(0);
                Some(parsed)
            }
            _ => range,
        }
    } else {
        range
    };
    let paths =
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?;
    let diff_target = target_selector(target, staged, commit, range).await?;
    if stat {
        return stats(target, diff_target, paths).await;
    }
    if name_only {
        return files(target, diff_target, paths).await;
    }
    let mut requested = paths.into_iter();
    match (requested.next(), requested.next()) {
        (None, _) => full(target, diff_target).await,
        (Some(path), None) => single_file(target, diff_target, path).await,
        (Some(_), Some(_)) => {
            Err(Error::Validation { reason: MULTIPLE_PATHS_UNSUPPORTED.to_owned() }.into())
        }
    }
}

pub async fn hunks(
    target: &Target,
    staged: bool,
    commit: Option<String>,
    range: Option<DiffRange>,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let paths =
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?;
    let diff_target = target_selector(target, staged, commit, range).await?;
    let mut requested = paths.into_iter();
    let (files, filtered) = match (requested.next(), requested.next()) {
        (None, _) => match target.read(ReadOperation::Diff { target: diff_target }).await? {
            ReadResult::Diff(files) => (files, false),
            _ => return Err(result_mismatch(COMMAND)),
        },
        (Some(path), None) => {
            match target.read(ReadOperation::DiffPath { target: diff_target, path }).await? {
                ReadResult::DiffPath(files) => (files, true),
                _ => return Err(result_mismatch(COMMAND)),
            }
        }
        (Some(_), Some(_)) => {
            return Err(Error::Validation { reason: MULTIPLE_PATHS_UNSUPPORTED.to_owned() }.into());
        }
    };
    let entries = list_hunks(&files)?;
    let text =
        if filtered && files.is_empty() { String::new() } else { views::diff_hunks(&entries) };
    Output::new(COMMAND, &HunkListing { operation: HUNKS_OPERATION, data: entries }, text)
}

async fn target_selector(
    target: &Target,
    staged: bool,
    commit: Option<String>,
    range: Option<DiffRange>,
) -> Result<DiffTarget, Failure> {
    if staged {
        return Ok(DiffTarget::IndexToHead);
    }
    if let Some(revision) = commit {
        let sha = resolve_revision(target, COMMAND, &revision).await?;
        return Ok(DiffTarget::TreeToWorkdir { sha });
    }
    if let Some(range) = range {
        let old_sha = resolve_revision(target, COMMAND, &range.old).await?;
        let new_sha = resolve_revision(target, COMMAND, &range.new).await?;
        return Ok(DiffTarget::TreeToTree { old_sha, new_sha });
    }
    Ok(DiffTarget::WorkdirToIndex)
}

async fn full(target: &Target, diff_target: DiffTarget) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Diff { target: diff_target }).await?;
    let ReadResult::Diff(files) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    Output::new(COMMAND, &result, views::diff_patch(files))
}

async fn single_file(
    target: &Target,
    diff_target: DiffTarget,
    path: String,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::DiffPath { target: diff_target, path }).await?;
    let ReadResult::DiffPath(mut files) = result else {
        return Err(result_mismatch(COMMAND));
    };
    if files.is_empty() {
        return Output::new(COMMAND, &ReadResult::Diff(files), String::new());
    }
    let file = files.remove(0);
    let text = views::diff_patch(std::slice::from_ref(&file));
    Output::new(COMMAND, &ReadResult::DiffFile(file), text)
}

async fn files(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let result =
        target.read(ReadOperation::DiffFiles { target: diff_target, tracked_only: true }).await?;
    let ReadResult::DiffFiles(files) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let selected: Vec<_> = files.into_iter().filter(|file| matches_path(file, &paths)).collect();
    let text = if selected.is_empty() && !paths.is_empty() {
        String::new()
    } else {
        views::diff_names(&selected)
    };
    Output::new(COMMAND, &ReadResult::DiffFiles(selected), text)
}

fn matches_path(file: &DiffFileSummary, paths: &[String]) -> bool {
    paths.is_empty() || paths.iter().any(|path| path_entry_matches(file, path))
}

async fn stats(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    if paths.is_empty() {
        let stats = stat_entries(target, diff_target, Vec::new()).await?;
        let text = views::diff_stats(&stats);
        return Output::new(COMMAND, &ReadResult::DiffStats(stats), text);
    }
    let listed = target
        .read(ReadOperation::DiffFiles { target: diff_target.clone(), tracked_only: true })
        .await?;
    let ReadResult::DiffFiles(files) = listed else {
        return Err(result_mismatch(COMMAND));
    };
    let selected: Vec<_> = files
        .iter()
        .filter(|file| matches_path(file, &paths))
        .map(|file| {
            file.new_path
                .as_ref()
                .or(file.old_path.as_ref())
                .cloned()
                .ok_or_else(|| Error::Diff { detail: MISSING_STATS_PATH.to_owned() })
        })
        .collect::<Result<_, _>>()?;
    if selected.is_empty() {
        return Output::new(COMMAND, &ReadResult::DiffStats(Vec::new()), String::new());
    }
    let mut stats = Vec::new();
    for batch in selected.chunks(MAX_STATS_PATHS) {
        stats.extend(stat_entries(target, diff_target.clone(), batch.to_vec()).await?);
    }
    let text = views::diff_stats(&stats);
    Output::new(COMMAND, &ReadResult::DiffStats(stats), text)
}

fn path_entry_matches(file: &DiffFileSummary, path: &str) -> bool {
    let requested = Path::new(path);
    file.old_path.as_deref().is_some_and(|old| Path::new(old).starts_with(requested))
        || file.new_path.as_deref().is_some_and(|new| Path::new(new).starts_with(requested))
}

async fn stat_entries(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Vec<DiffFileStats>, Failure> {
    let result = target
        .read(ReadOperation::DiffStats { target: diff_target, paths, tracked_only: true })
        .await?;
    let ReadResult::DiffStats(stats) = result else {
        return Err(result_mismatch(COMMAND));
    };
    Ok(stats)
}

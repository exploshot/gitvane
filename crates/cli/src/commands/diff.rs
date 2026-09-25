use crate::commands::revision::resolve_revision;
use crate::reply::{result_mismatch, Failure, Output};
use crate::target::Target;
use crate::views;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{DiffFileSummary, DiffTarget};
use workspace_runtime::hunk_id::{list_hunks, HunkEntry};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "diff";
const RANGE_SEPARATOR: &str = "..";
const THREE_DOT_SEPARATOR: &str = "...";
const MALFORMED_RANGE: &str = "range must be formatted as OLD..NEW";
const MULTIPLE_PATHS_UNSUPPORTED: &str =
    "an explicit path filter accepts at most one path outside --stat";
const HUNKS_OPERATION: &str = "diffHunks";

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

pub async fn run(
    target: &Target,
    staged: bool,
    commit: Option<String>,
    range: Option<DiffRange>,
    stat: bool,
    name_only: bool,
    paths: Vec<String>,
) -> Result<Output, Failure> {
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
    let result = target.read(ReadOperation::DiffFiles { target: diff_target }).await?;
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
    if !paths.is_empty() {
        let listed = target.read(ReadOperation::DiffFiles { target: diff_target.clone() }).await?;
        let ReadResult::DiffFiles(files) = listed else {
            return Err(result_mismatch(COMMAND));
        };
        let paths: Vec<_> = paths
            .into_iter()
            .filter(|path| files.iter().any(|file| path_entry_matches(file, path)))
            .collect();
        if paths.is_empty() {
            return Output::new(COMMAND, &ReadResult::DiffStats(Vec::new()), String::new());
        }
        return stats_read(target, diff_target, paths).await;
    }
    stats_read(target, diff_target, paths).await
}

fn path_entry_matches(file: &DiffFileSummary, path: &str) -> bool {
    file.old_path.as_deref() == Some(path) || file.new_path.as_deref() == Some(path)
}

async fn stats_read(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::DiffStats { target: diff_target, paths }).await?;
    let ReadResult::DiffStats(stats) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    Output::new(COMMAND, &result, views::diff_stats(stats))
}

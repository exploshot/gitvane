use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use git_engine::MAX_STATS_PATHS;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{DiffFile, DiffFileStats, DiffFileSummary, DiffTarget};
use std::collections::HashSet;
use workspace_runtime::hunk_id::{HunkEntry, list_hunks};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "diff";
const RANGE_SEPARATOR: &str = "..";
const THREE_DOT_SEPARATOR: &str = "...";
const MALFORMED_RANGE: &str = "range must be formatted as OLD..NEW";
const MULTIPLE_PATHS_UNSUPPORTED: &str = "--hunks accepts at most one explicit path filter";
const HUNKS_OPERATION: &str = "diffHunks";
const MISSING_STATS_PATH: &str = "Diff entry has no path";
const INCLUDE_UNTRACKED_REQUIRES_LISTING: &str =
    "--include-untracked requires --name-only or --stat";
const INCLUDE_UNTRACKED_REQUIRES_WORKDIR: &str = "--include-untracked requires a working tree diff";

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

pub struct DiffOptions {
    pub staged: bool,
    pub commit: Option<String>,
    pub range: Option<DiffRange>,
    pub stat: bool,
    pub name_only: bool,
    pub include_untracked: bool,
    pub paths: Vec<String>,
    pub literal_first_path: bool,
}

pub async fn run(target: &Target, options: DiffOptions) -> Result<Output, Failure> {
    let DiffOptions {
        staged,
        commit,
        range,
        stat,
        name_only,
        include_untracked,
        paths,
        literal_first_path,
    } = options;
    if include_untracked && !stat && !name_only {
        return Err(
            Error::Validation { reason: INCLUDE_UNTRACKED_REQUIRES_LISTING.to_owned() }.into()
        );
    }
    let mut paths = paths;
    let range =
        positional_range(staged, commit.as_ref(), range, &mut paths, literal_first_path, false)?;
    if include_untracked && range.is_some() {
        return Err(
            Error::Validation { reason: INCLUDE_UNTRACKED_REQUIRES_WORKDIR.to_owned() }.into()
        );
    }
    let normalized =
        paths.iter().map(|path| diff_path_argument(target, path)).collect::<Result<Vec<_>, _>>()?;
    let root_filter = normalized.iter().any(String::is_empty);
    let paths = normalized.into_iter().filter(|path| !path.is_empty()).collect::<Vec<_>>();
    let diff_target = target_selector(target, staged, commit, range).await?;
    if stat {
        return stats(target, diff_target, paths, include_untracked).await;
    }
    if name_only {
        return files(target, diff_target, paths, include_untracked).await;
    }
    if root_filter {
        return full(target, diff_target, false).await;
    }
    match paths.as_slice() {
        [] => full(target, diff_target, true).await,
        [path] => single_file(target, diff_target, path.clone()).await,
        _ => multiple_files(target, diff_target, paths).await,
    }
}

pub async fn hunks(
    target: &Target,
    staged: bool,
    commit: Option<String>,
    range: Option<DiffRange>,
    paths: Vec<String>,
    literal_first_path: bool,
) -> Result<Output, Failure> {
    let mut paths = paths;
    let range =
        positional_range(staged, commit.as_ref(), range, &mut paths, literal_first_path, true)?;
    let paths = paths
        .iter()
        .map(|path| diff_path_argument(target, path))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|path| !path.is_empty())
        .collect::<Vec<_>>();
    let diff_target = target_selector(target, staged, commit, range).await?;
    let mut requested = paths.into_iter();
    let (files, filtered) = match (requested.next(), requested.next()) {
        (None, _) => match target.read(ReadOperation::Diff { target: diff_target }).await? {
            ReadResult::Diff(files) => (files, false),
            _ => return Err(result_mismatch(COMMAND)),
        },
        (Some(path), None) => (selected_files(target, diff_target, &path).await?, true),
        (Some(_), Some(_)) => {
            return Err(Error::Validation { reason: MULTIPLE_PATHS_UNSUPPORTED.to_owned() }.into());
        }
    };
    let entries = list_hunks(&files)?;
    let text =
        if filtered && files.is_empty() { String::new() } else { views::diff_hunks(&entries) };
    Output::new(COMMAND, &HunkListing { operation: HUNKS_OPERATION, data: entries }, text)
}

fn positional_range(
    staged: bool,
    commit: Option<&String>,
    range: Option<DiffRange>,
    paths: &mut Vec<String>,
    literal_first_path: bool,
    pair_is_range: bool,
) -> Result<Option<DiffRange>, Error> {
    if range.is_some() || staged || commit.is_some() || literal_first_path {
        return Ok(range);
    }
    match paths.as_slice() {
        [first, ..] if first.contains(RANGE_SEPARATOR) => {
            let selected = parse_range(first)?;
            paths.remove(0);
            Ok(Some(selected))
        }
        [first, second] if pair_is_range => {
            let selected = DiffRange { old: first.clone(), new: second.clone() };
            paths.clear();
            Ok(Some(selected))
        }
        _ => Ok(range),
    }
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

async fn full(
    target: &Target,
    diff_target: DiffTarget,
    show_empty_message: bool,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Diff { target: diff_target.clone() }).await?;
    let ReadResult::Diff(mut files) = result else {
        return Err(result_mismatch(COMMAND));
    };
    if !show_empty_message {
        let tracked = tracked_paths(target, diff_target).await?;
        retain_tracked(&mut files, &tracked);
    }
    let text = if files.is_empty() && !show_empty_message {
        String::new()
    } else {
        views::diff_patch(&files)
    };
    Output::new(COMMAND, &ReadResult::Diff(files), text)
}

async fn single_file(
    target: &Target,
    diff_target: DiffTarget,
    path: String,
) -> Result<Output, Failure> {
    let mut files = selected_files(target, diff_target, &path).await?;
    if files.is_empty() {
        return Output::new(COMMAND, &ReadResult::Diff(files), String::new());
    }
    if files.len() != 1 || !diff_file_exactly_matches(&files[0], &path) {
        let text = views::diff_patch(&files);
        return Output::new(COMMAND, &ReadResult::Diff(files), text);
    }
    let file = files.remove(0);
    let text = views::diff_patch(std::slice::from_ref(&file));
    Output::new(COMMAND, &ReadResult::DiffFile(file), text)
}

async fn multiple_files(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        for file in selected_files(target, diff_target.clone(), &path).await? {
            if seen.insert((file.old_path.clone(), file.new_path.clone())) {
                files.push(file);
            }
        }
    }
    files.sort_by(|left, right| {
        left.new_path
            .as_deref()
            .or(left.old_path.as_deref())
            .cmp(&right.new_path.as_deref().or(right.old_path.as_deref()))
    });
    let text = if files.is_empty() { String::new() } else { views::diff_patch(&files) };
    Output::new(COMMAND, &ReadResult::Diff(files), text)
}

async fn selected_files(
    target: &Target,
    diff_target: DiffTarget,
    path: &str,
) -> Result<Vec<DiffFile>, Failure> {
    let result = target
        .read(ReadOperation::DiffPath { target: diff_target.clone(), path: path.to_owned() })
        .await?;
    let ReadResult::DiffPath(files) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let mut selected: Vec<_> =
        files.into_iter().filter(|file| diff_file_matches(file, path)).collect();
    if selected.is_empty() {
        return Ok(selected);
    }
    if !matches!(diff_target, DiffTarget::WorkdirToIndex)
        && !path.ends_with('/')
        && selected.iter().any(|file| diff_file_exactly_matches(file, path))
    {
        return Ok(selected);
    }
    let tracked = tracked_paths(target, diff_target).await?;
    retain_tracked(&mut selected, &tracked);
    Ok(selected)
}

async fn tracked_paths(
    target: &Target,
    diff_target: DiffTarget,
) -> Result<HashSet<String>, Failure> {
    let result =
        target.read(ReadOperation::DiffFiles { target: diff_target, tracked_only: true }).await?;
    let ReadResult::DiffFiles(summaries) = result else {
        return Err(result_mismatch(COMMAND));
    };
    Ok(summaries.into_iter().flat_map(|file| [file.old_path, file.new_path]).flatten().collect())
}

fn retain_tracked(files: &mut Vec<DiffFile>, tracked: &HashSet<String>) {
    files.retain(|file| {
        file.old_path.as_ref().is_some_and(|old| tracked.contains(old))
            || file.new_path.as_ref().is_some_and(|new| tracked.contains(new))
    });
}

async fn files(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
    include_untracked: bool,
) -> Result<Output, Failure> {
    let result = target
        .read(ReadOperation::DiffFiles { target: diff_target, tracked_only: !include_untracked })
        .await?;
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
    include_untracked: bool,
) -> Result<Output, Failure> {
    if paths.is_empty() {
        let stats = stat_entries(target, diff_target, Vec::new(), include_untracked).await?;
        let text = views::diff_stats(&stats);
        return Output::new(COMMAND, &ReadResult::DiffStats(stats), text);
    }
    let listed = target
        .read(ReadOperation::DiffFiles {
            target: diff_target.clone(),
            tracked_only: !include_untracked,
        })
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
        stats.extend(
            stat_entries(target, diff_target.clone(), batch.to_vec(), include_untracked).await?,
        );
    }
    let text = views::diff_stats(&stats);
    Output::new(COMMAND, &ReadResult::DiffStats(stats), text)
}

fn path_entry_matches(file: &DiffFileSummary, path: &str) -> bool {
    path_matches(file.old_path.as_deref(), file.new_path.as_deref(), path)
}

fn diff_file_matches(file: &DiffFile, path: &str) -> bool {
    path_matches(file.old_path.as_deref(), file.new_path.as_deref(), path)
}

fn diff_file_exactly_matches(file: &DiffFile, path: &str) -> bool {
    file.old_path.as_deref() == Some(path) || file.new_path.as_deref() == Some(path)
}

fn path_matches(old: Option<&str>, new: Option<&str>, path: &str) -> bool {
    let requested = path.trim_end_matches('/');
    let descendant = |candidate: &str| {
        candidate.strip_prefix(requested).is_some_and(|suffix| suffix.starts_with('/'))
    };
    old.is_some_and(|old| descendant(old) || (!path.ends_with('/') && old == requested))
        || new.is_some_and(|new| descendant(new) || (!path.ends_with('/') && new == requested))
}

fn diff_path_argument(target: &Target, path: &str) -> Result<String, Failure> {
    let mut relative = target.path_argument(path)?;
    if path.ends_with('/') && !relative.is_empty() {
        relative.push('/');
    }
    Ok(relative)
}

async fn stat_entries(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
    include_untracked: bool,
) -> Result<Vec<DiffFileStats>, Failure> {
    let result = target
        .read(ReadOperation::DiffStats {
            target: diff_target,
            paths,
            tracked_only: !include_untracked,
        })
        .await?;
    let ReadResult::DiffStats(stats) = result else {
        return Err(result_mismatch(COMMAND));
    };
    Ok(stats)
}

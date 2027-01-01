use crate::commands::revision::resolve_revision;
use crate::commands::uasset;
use crate::reply::{Failure, OperationResult, Output, expect_read, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Args;
use engine_git::MAX_STATS_PATHS;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{DiffFile, DiffFileStats, DiffFileSummary, DiffTarget};
use std::collections::HashSet;
use workspace_runtime::commit_diff::diff_path_matches;
use workspace_runtime::hunk_id::list_hunks;
use workspace_runtime::reads::{ReadOperation, ReadResult};

pub(super) const COMMAND: &str = "diff";
const OUTPUT_LIMIT_CODE: &str = "output_limit_exceeded";
const REVISION_PAIR_LEN: usize = 2;
const RANGE_SEPARATOR: &str = "..";
const THREE_DOT_SEPARATOR: &str = "...";
const HUNKS_OPERATION: &str = "diffHunks";
const HEAD_REVISION: &str = "HEAD";
pub(super) const MISSING_STATS_PATH: &str = "Diff entry has no path";
pub(super) const INCLUDE_UNTRACKED_REQUIRES_LISTING: &str =
    "--include-untracked requires --name-only, --name-status or --stat";
const INCLUDE_UNTRACKED_REQUIRES_WORKDIR: &str = "--include-untracked requires a working tree diff";
const UNKNOWN_PATH: &str = "path '{path}' was not found; use --range <old>..<new> for revisions";
const AMBIGUOUS_REVISION_PATH: &str =
    "'{path}' is both a revision and a path; use -- to separate paths";
const REVISION_NOT_FOUND_CODE: &str = "revision_not_found";
const REVISION_NOT_COMMIT_CODE: &str = "revision_not_commit";
const REVISION_INVALID_CODE: &str = "revision_invalid";
const DIFF_COMMIT_HELP: &str = "Diff the working tree against this commit";
const DIFF_HUNKS_HELP: &str = "List addressable hunks and their ids";
const DIFF_INCLUDE_UNTRACKED_HELP: &str = "Include untracked files in names or stats";
const DIFF_NAME_ONLY_HELP: &str = "Show only the changed paths";
const DIFF_NAME_STATUS_HELP: &str = "Show the changed paths with an A, M, D, R or C status letter";
const DIFF_PATH_HELP: &str = "Limit the diff to this path relative to the current directory";
const DIFF_RANGE_HELP: &str = "Diff OLD..NEW commits";
const DIFF_STAGED_HELP: &str = "Diff the index against HEAD";
const DIFF_STAT_HELP: &str = "Show line counts for the selected changes or paths";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct DiffOptions {
    #[arg(skip)]
    pub literal_path_count: usize,
    #[arg(long, visible_alias = "cached", help = DIFF_STAGED_HELP, conflicts_with_all = ["commit", "range"])]
    pub staged: bool,
    #[arg(
        long,
        value_name = "SHA",
        help = DIFF_COMMIT_HELP,
        value_parser = crate::parse_text,
        conflicts_with = "range"
    )]
    pub commit: Option<String>,
    #[arg(
        long,
        value_name = "OLD..NEW",
        help = DIFF_RANGE_HELP,
        value_parser = parse_range
    )]
    pub range: Option<DiffRange>,
    #[arg(long, help = DIFF_STAT_HELP, conflicts_with_all = ["name_only", "name_status"])]
    pub stat: bool,
    #[arg(long = "name-only", help = DIFF_NAME_ONLY_HELP, conflicts_with = "name_status")]
    pub name_only: bool,
    #[arg(long = "name-status", help = DIFF_NAME_STATUS_HELP)]
    pub name_status: bool,
    #[arg(long, help = DIFF_INCLUDE_UNTRACKED_HELP, conflicts_with_all = ["hunks", "staged", "commit", "range"])]
    pub include_untracked: bool,
    #[arg(long, help = DIFF_HUNKS_HELP, conflicts_with_all = ["stat", "name_only", "name_status"])]
    pub hunks: bool,
    #[arg(value_name = "PATH", help = DIFF_PATH_HELP)]
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRange {
    pub old: String,
    pub new: String,
}

pub fn parse_range(value: &str) -> Result<DiffRange, Error> {
    let (old, new) = value.split_once(RANGE_SEPARATOR).ok_or(Error::DiffRangeMalformed)?;
    if old.is_empty()
        || new.is_empty()
        || value.contains(THREE_DOT_SEPARATOR)
        || new.contains(RANGE_SEPARATOR)
    {
        return Err(Error::DiffRangeMalformed);
    }
    Ok(DiffRange { old: crate::parse_text(old)?, new: crate::parse_text(new)? })
}

pub async fn run(target: &Target, options: DiffOptions) -> Result<Output, Failure> {
    let DiffOptions {
        staged,
        commit,
        range,
        stat,
        name_only,
        name_status,
        include_untracked,
        hunks,
        paths,
        literal_path_count,
    } = options;
    if hunks {
        return list_diff_hunks(target, staged, commit, range, paths, literal_path_count).await;
    }
    if include_untracked && !stat && !name_only && !name_status {
        return Err(
            Error::Validation { reason: INCLUDE_UNTRACKED_REQUIRES_LISTING.to_owned() }.into()
        );
    }
    let mut paths = paths;
    let range =
        positional_range(target, staged, commit.as_ref(), range, &mut paths, literal_path_count)
            .await?;
    if include_untracked && range.is_some() {
        return Err(
            Error::Validation { reason: INCLUDE_UNTRACKED_REQUIRES_WORKDIR.to_owned() }.into()
        );
    }
    let normalized =
        paths.iter().map(|path| diff_path_argument(target, path)).collect::<Result<Vec<_>, _>>()?;
    let diff_target = target_selector(target, staged, commit, range).await?;
    validate_paths(target, &diff_target, &normalized, literal_path_count).await?;
    let root_filter = normalized.iter().any(String::is_empty);
    let paths = normalized.into_iter().filter(|path| !path.is_empty()).collect::<Vec<_>>();
    if stat {
        return stats(target, diff_target, paths, include_untracked).await;
    }
    if name_only || name_status {
        return files(target, diff_target, paths, include_untracked, name_status).await;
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

async fn validate_paths(
    target: &Target,
    diff_target: &DiffTarget,
    paths: &[String],
    literal_path_count: usize,
) -> Result<(), Failure> {
    if paths.is_empty() {
        return Ok(());
    }
    let revision_path_count = paths.len() - literal_path_count;
    for (index, path) in paths.iter().enumerate() {
        if path.is_empty() {
            continue;
        }
        let known = path_is_known(target, diff_target, path).await?;
        if index < revision_path_count && known && classify_revision(target, path).await?.is_some()
        {
            return Err(ambiguous_revision_path(path));
        }
        if !known {
            return Err(Error::Validation { reason: UNKNOWN_PATH.replace("{path}", path) }.into());
        }
    }
    Ok(())
}

async fn list_diff_hunks(
    target: &Target,
    staged: bool,
    commit: Option<String>,
    range: Option<DiffRange>,
    paths: Vec<String>,
    literal_path_count: usize,
) -> Result<Output, Failure> {
    let mut paths = paths;
    let range =
        positional_range(target, staged, commit.as_ref(), range, &mut paths, literal_path_count)
            .await?;
    let normalized =
        paths.iter().map(|path| diff_path_argument(target, path)).collect::<Result<Vec<_>, _>>()?;
    let diff_target = target_selector(target, staged, commit, range).await?;
    validate_paths(target, &diff_target, &normalized, literal_path_count).await?;
    let root_filter = normalized.iter().any(String::is_empty);
    let paths = normalized.into_iter().filter(|path| !path.is_empty()).collect::<Vec<_>>();
    let filtered = !root_filter && !paths.is_empty();
    let files = if filtered {
        selected_files_for_paths(target, diff_target, paths).await?
    } else {
        match target.read_diff_with_progress(ReadOperation::Diff { target: diff_target }).await? {
            ReadResult::Diff(files) => files,
            _ => return Err(result_mismatch(COMMAND)),
        }
    };
    let entries = list_hunks(&files)?;
    let text =
        if filtered && files.is_empty() { String::new() } else { views::diff_hunks(&entries) };
    Output::new(COMMAND, &OperationResult { operation: HUNKS_OPERATION, data: entries }, text)
}

async fn positional_range(
    target: &Target,
    staged: bool,
    commit: Option<&String>,
    range: Option<DiffRange>,
    paths: &mut Vec<String>,
    literal_path_count: usize,
) -> Result<Option<DiffRange>, Failure> {
    if range.is_some() || staged || commit.is_some() {
        return Ok(range);
    }
    let positional_count = paths.len() - literal_path_count;
    if positional_count == 0 {
        return Ok(None);
    }
    let first = &paths[0];
    if first.contains(RANGE_SEPARATOR) {
        let normalized = diff_path_argument(target, first)?;
        let known_path = path_is_known(target, &DiffTarget::WorkdirToIndex, &normalized).await?;
        let selected = match parse_range(first) {
            Ok(selected) => selected,
            Err(error @ Error::DiffRangeMalformed) => {
                if known_path {
                    return Ok(None);
                }
                return Err(error.into());
            }
            Err(error) => return Err(error.into()),
        };
        if let (Some(old_sha), Some(new_sha)) = (
            classify_revision(target, &selected.old).await?,
            classify_revision(target, &selected.new).await?,
        ) {
            let diff_target = DiffTarget::TreeToTree { old_sha, new_sha };
            reject_range_path_ambiguity(target, &diff_target, std::slice::from_ref(first)).await?;
            paths.remove(0);
            return Ok(Some(selected));
        }
        return Ok(None);
    }
    if positional_count >= REVISION_PAIR_LEN
        && let (Some(old_sha), Some(new_sha)) = (
            classify_revision(target, &paths[0]).await?,
            classify_revision(target, &paths[1]).await?,
        )
    {
        let selected = DiffRange { old: paths[0].clone(), new: paths[1].clone() };
        let diff_target = DiffTarget::TreeToTree { old_sha, new_sha };
        reject_range_path_ambiguity(target, &diff_target, &paths[..REVISION_PAIR_LEN]).await?;
        paths.drain(..REVISION_PAIR_LEN);
        return Ok(Some(selected));
    }
    Ok(None)
}

fn ambiguous_revision_path(path: &str) -> Failure {
    Error::Validation { reason: AMBIGUOUS_REVISION_PATH.replace("{path}", path) }.into()
}

async fn reject_range_path_ambiguity(
    target: &Target,
    diff_target: &DiffTarget,
    arguments: &[String],
) -> Result<(), Failure> {
    for argument in arguments {
        let normalized = diff_path_argument(target, argument)?;
        if path_is_known(target, diff_target, &normalized).await? {
            return Err(ambiguous_revision_path(argument));
        }
    }
    Ok(())
}

async fn tree_path_is_known(target: &Target, sha: &str, path: &str) -> Result<bool, Failure> {
    let result = target
        .read(ReadOperation::DiffFiles {
            target: DiffTarget::EmptyTreeToTree { new_sha: sha.to_owned() },
            tracked_only: true,
        })
        .await?;
    expect_read!(result, DiffFiles(files), COMMAND);
    Ok(files.iter().any(|file| path_entry_matches(file, path)))
}

async fn path_is_known(
    target: &Target,
    diff_target: &DiffTarget,
    path: &str,
) -> Result<bool, Failure> {
    let in_compared_tree = match diff_target {
        DiffTarget::TreeToTree { old_sha, new_sha } => {
            if tree_path_is_known(target, old_sha, path).await? {
                return Ok(true);
            }
            tree_path_is_known(target, new_sha, path).await?
        }
        DiffTarget::EmptyTreeToTree { new_sha } => {
            tree_path_is_known(target, new_sha, path).await?
        }
        DiffTarget::TreeToWorkdir { sha } => tree_path_is_known(target, sha, path).await?,
        DiffTarget::TreeToIndex { old_sha } => tree_path_is_known(target, old_sha, path).await?,
        DiffTarget::WorkdirToIndex | DiffTarget::IndexToHead => false,
    };
    if in_compared_tree {
        return Ok(true);
    }
    worktree_path_is_known(target, path).await
}

async fn worktree_path_is_known(target: &Target, path: &str) -> Result<bool, Failure> {
    let status = target.read(ReadOperation::Status {}).await?;
    expect_read!(status, Status(status), COMMAND);
    if status.entries.iter().any(|entry| {
        !matches!(
            entry.worktree_status,
            shared_types::WorkingTreeStatus::Untracked | shared_types::WorkingTreeStatus::Ignored
        ) && diff_path_matches(Some(&entry.path), entry.orig_path.as_deref(), path)
    }) {
        return Ok(true);
    }
    for diff_target in [DiffTarget::WorkdirToIndex, DiffTarget::IndexToHead] {
        let result = target
            .read(ReadOperation::DiffFiles { target: diff_target, tracked_only: true })
            .await?;
        expect_read!(result, DiffFiles(files), COMMAND);
        if files.iter().any(|file| path_entry_matches(file, path)) {
            return Ok(true);
        }
    }
    target.path_exists(path).await
}

async fn classify_revision(target: &Target, revision: &str) -> Result<Option<String>, Failure> {
    match resolve_revision(target, COMMAND, revision).await {
        Ok(sha) => Ok(Some(sha)),
        Err(failure)
            if matches!(
                failure.code(),
                REVISION_NOT_FOUND_CODE | REVISION_NOT_COMMIT_CODE | REVISION_INVALID_CODE
            ) =>
        {
            Ok(None)
        }
        Err(failure) => Err(failure),
    }
}

pub(crate) async fn target_selector(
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
    let mut files = all_files(target, COMMAND, diff_target.clone()).await?;
    if !show_empty_message {
        let tracked = tracked_paths(target, diff_target).await?;
        retain_tracked(&mut files, &tracked);
    }
    patched(target, ReadResult::Diff(files), show_empty_message).await
}

#[derive(Serialize)]
struct Patched {
    #[serde(flatten)]
    result: ReadResult,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    uassets: Vec<uasset::Comparison>,
}

async fn patched(
    target: &Target,
    result: ReadResult,
    show_empty_message: bool,
) -> Result<Output, Failure> {
    let files = match &result {
        ReadResult::Diff(files) => files.as_slice(),
        ReadResult::DiffFile(file) => std::slice::from_ref(file),
        _ => return Err(result_mismatch(COMMAND)),
    };
    let mut uassets = Vec::new();
    let mut details = Vec::new();
    for file in files {
        let comparison = uasset::compare(target, file).await?;
        details.push(comparison.as_ref().map(uasset::comparison_text));
        uassets.extend(comparison);
    }
    let text = if files.is_empty() && !show_empty_message {
        String::new()
    } else {
        views::diff_described(files, true, &details)
    };
    Output::new(COMMAND, &Patched { result, uassets }, text)
}

pub(crate) async fn all_files(
    target: &Target,
    command: &'static str,
    diff_target: DiffTarget,
) -> Result<Vec<DiffFile>, Failure> {
    let operation = ReadOperation::Diff { target: diff_target.clone() };
    match target.read_diff_with_progress(operation).await {
        Ok(ReadResult::Diff(files)) => Ok(files),
        Ok(_) => Err(result_mismatch(command)),
        Err(failure) if failure.code() == OUTPUT_LIMIT_CODE => {
            let tracked_only = !matches!(
                diff_target,
                DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. }
            );
            let listed = target
                .read(ReadOperation::DiffFiles { target: diff_target.clone(), tracked_only })
                .await?;
            expect_read!(listed, DiffFiles(summaries), command);
            let paths = summaries
                .iter()
                .filter_map(|file| file.new_path.as_ref().or(file.old_path.as_ref()).cloned())
                .collect();
            let listed = summary_paths(summaries);
            let committed = match &diff_target {
                DiffTarget::TreeToWorkdir { sha } => CommittedChanges::read(target, sha).await?,
                _ => None,
            };
            listed_files_for_paths(target, diff_target, paths, &listed, committed).await
        }
        Err(failure) => Err(failure),
    }
}

async fn single_file(
    target: &Target,
    diff_target: DiffTarget,
    path: String,
) -> Result<Output, Failure> {
    let mut files = selected_files(target, diff_target, &path, None).await?;
    if files.len() != 1 || !diff_file_exactly_matches(&files[0], &path) {
        return patched(target, ReadResult::Diff(files), false).await;
    }
    let file = files.remove(0);
    patched(target, ReadResult::DiffFile(file), false).await
}

async fn multiple_files(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let files = selected_files_for_paths(target, diff_target, paths).await?;
    patched(target, ReadResult::Diff(files), false).await
}

async fn selected_files_for_paths(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
) -> Result<Vec<DiffFile>, Failure> {
    let tracked = tracked_paths(target, diff_target.clone()).await?;
    listed_files_for_paths(target, diff_target, paths, &tracked, None).await
}

async fn listed_files_for_paths(
    target: &Target,
    diff_target: DiffTarget,
    paths: Vec<String>,
    listed: &HashSet<String>,
    committed: Option<CommittedChanges>,
) -> Result<Vec<DiffFile>, Failure> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        let source = if let Some(committed) = &committed
            && committed.holds(&path)
        {
            &committed.target
        } else {
            &diff_target
        };
        for file in selected_files(target, source.clone(), &path, Some(listed)).await? {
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
    Ok(files)
}

struct CommittedChanges {
    target: DiffTarget,
    files: Vec<DiffFileSummary>,
    uncommitted: Vec<(String, Option<String>)>,
}

impl CommittedChanges {
    async fn read(target: &Target, sha: &str) -> Result<Option<Self>, Failure> {
        let Some(head) = classify_revision(target, HEAD_REVISION).await? else {
            return Ok(None);
        };
        let committed = DiffTarget::TreeToTree { old_sha: sha.to_owned(), new_sha: head };
        let listed = target
            .read(ReadOperation::DiffFiles { target: committed.clone(), tracked_only: true })
            .await?;
        expect_read!(listed, DiffFiles(files), COMMAND);
        let status = target.read(ReadOperation::Status {}).await?;
        expect_read!(status, Status(status), COMMAND);
        let uncommitted = status
            .entries
            .into_iter()
            .filter(|entry| {
                !matches!(entry.worktree_status, shared_types::WorkingTreeStatus::Ignored)
            })
            .map(|entry| (entry.path, entry.orig_path))
            .collect();
        Ok(Some(Self { target: committed, files, uncommitted }))
    }

    fn holds(&self, path: &str) -> bool {
        let edited = |candidate: &str| {
            self.uncommitted.iter().any(|(current, original)| {
                diff_path_matches(original.as_deref(), Some(current), candidate)
            })
        };
        let mut changed =
            self.files.iter().filter(|file| path_entry_matches(file, path)).peekable();
        changed.peek().is_some()
            && !edited(path)
            && !changed.any(|file| {
                [&file.old_path, &file.new_path].into_iter().flatten().any(|side| edited(side))
            })
    }
}

async fn selected_files(
    target: &Target,
    diff_target: DiffTarget,
    path: &str,
    listed: Option<&HashSet<String>>,
) -> Result<Vec<DiffFile>, Failure> {
    let result = target
        .read(ReadOperation::DiffPath {
            target: diff_target.clone(),
            path: path.to_owned(),
            ignore_whitespace: false,
        })
        .await?;
    expect_read!(result, DiffPath(files), COMMAND);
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
    match listed {
        Some(listed) => retain_tracked(&mut selected, listed),
        None => retain_tracked(&mut selected, &tracked_paths(target, diff_target).await?),
    }
    Ok(selected)
}

async fn tracked_paths(
    target: &Target,
    diff_target: DiffTarget,
) -> Result<HashSet<String>, Failure> {
    let result =
        target.read(ReadOperation::DiffFiles { target: diff_target, tracked_only: true }).await?;
    expect_read!(result, DiffFiles(summaries), COMMAND);
    Ok(summary_paths(summaries))
}

fn summary_paths(summaries: Vec<DiffFileSummary>) -> HashSet<String> {
    summaries.into_iter().flat_map(|file| [file.old_path, file.new_path]).flatten().collect()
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
    with_status: bool,
) -> Result<Output, Failure> {
    let result = target
        .read(ReadOperation::DiffFiles { target: diff_target, tracked_only: !include_untracked })
        .await?;
    expect_read!(result, DiffFiles(files), COMMAND);
    let selected: Vec<_> = files.into_iter().filter(|file| matches_path(file, &paths)).collect();
    let text = if selected.is_empty() && !paths.is_empty() {
        String::new()
    } else {
        views::diff_names(&selected, with_status)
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
        let stats =
            stat_entries(target, COMMAND, diff_target, Vec::new(), include_untracked).await?;
        let text = views::diff_stats(&stats);
        return Output::new(COMMAND, &ReadResult::DiffStats(stats), text);
    }
    let listed = target
        .read(ReadOperation::DiffFiles {
            target: diff_target.clone(),
            tracked_only: !include_untracked,
        })
        .await?;
    expect_read!(listed, DiffFiles(files), COMMAND);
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
            stat_entries(target, COMMAND, diff_target.clone(), batch.to_vec(), include_untracked)
                .await?,
        );
    }
    let text = views::diff_stats(&stats);
    Output::new(COMMAND, &ReadResult::DiffStats(stats), text)
}

pub(super) fn path_entry_matches(file: &DiffFileSummary, path: &str) -> bool {
    diff_path_matches(file.old_path.as_deref(), file.new_path.as_deref(), path)
}

fn diff_file_matches(file: &DiffFile, path: &str) -> bool {
    diff_path_matches(file.old_path.as_deref(), file.new_path.as_deref(), path)
}

fn diff_file_exactly_matches(file: &DiffFile, path: &str) -> bool {
    file.old_path.as_deref() == Some(path) || file.new_path.as_deref() == Some(path)
}

fn diff_path_argument(target: &Target, path: &str) -> Result<String, Failure> {
    let mut relative = match target {
        Target::Local(_) => target.path_argument(path)?,
        Target::Remote(_) => target.repository_tree_path_argument(path)?,
    };
    if path.ends_with('/') && !relative.is_empty() {
        relative.push('/');
    }
    Ok(relative)
}

pub(crate) async fn stat_entries(
    target: &Target,
    command: &'static str,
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
    expect_read!(result, DiffStats(stats), command);
    Ok(stats)
}

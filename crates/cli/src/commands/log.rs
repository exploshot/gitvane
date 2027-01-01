use crate::commands::pretty::{self, Pretty};
use crate::commands::revision::resolve_revision;
use crate::commands::show;
use crate::copy;
use crate::reply::{
    Failure, OperationResult, Output, expect_read, expect_variant, result_mismatch,
};
use crate::target::Target;
use crate::views::{self, short_sha};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::Args;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    CommitNode, DiffFile, GraphCursor, GraphPage, GraphPageRequest, GraphSeedFilter,
    GraphTruncation, HistorySearchMode, HistorySearchRequest,
};
use std::collections::HashMap;
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_operation::RepositoryOperation;

const COMMAND: &str = "log";
const PATCH_OPERATION: &str = "logPatch";
const MAX_PATCH_COMMITS: usize = 500;
const PATCH_SELECTION: &str = "-p cannot be combined with --graph or paths";
const PATCH_BOUND: &str = "-p shows at most 500 commits; narrow with -n or a range";
pub const DEFAULT_LIMIT: u32 = 50;
const BLAME_COMMAND: &str = "blame";
const LOG_FOLLOW_OPTIONS_ERROR: &str =
    "file history does not accept graph, page, filter or ref options";
const PICKAXE_OPTIONS_ERROR: &str =
    "pickaxe search cannot be combined with log filters or pagination";
const LOG_AUTHOR_HELP: &str = "Select commits whose author matches this Git pattern";
const LOG_CURSOR_HELP: &str = "Continue a previous page (SNAPSHOT:POSITION)";
const LOG_EVERY_PARENT_HELP: &str = "With -p, show a merge's patch against every parent";
const LOG_FOLLOW_HELP: &str = "Show commits affecting a file across renames";
const LOG_GRAPH_HELP: &str = "Show ASCII graph lanes";
const LOG_LIMIT_HELP: &str = "Maximum number of commits in this page; enables cursor paging";
const LOG_FORMAT_OPERATION: &str = "logFormat";
const TEMPLATE_ONLY: &str = "--date and --reverse need a format template";
const LOG_REVERSE_HELP: &str = "With --format, print the selected commits oldest first";
const LOG_ONELINE_HELP: &str = "Show abbreviated commit ids and subjects";
const LOG_PATCH_HELP: &str = "Show each commit's patch; merges show none without -m";
const LOG_PATHS_HELP: &str = "Show commits that changed these paths";
const LOG_PATH_HELP: &str = "Follow a file, or filter -S and -G search to this file or directory";
const LOG_PICKAXE_REGEX_HELP: &str = "Select commits with added or removed lines matching REGEX";
const LOG_PICKAXE_STRING_HELP: &str = "Select commits that change the number of STRING occurrences";
const LOG_REF_HELP: &str =
    "A revision to start from, '^revision' to hide it, or FROM..TO for a range";
const LOG_SINCE_HELP: &str = "Select commits newer than this Git date";
const LOG_UNTIL_HELP: &str = "Select commits older than this Git date";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct LogArgs {
    #[arg(short = 'S', value_name = "STRING", help = LOG_PICKAXE_STRING_HELP, conflicts_with = "pickaxe_regex", value_parser = crate::parse_text)]
    pub pickaxe_string: Option<String>,
    #[arg(short = 'G', value_name = "REGEX", help = LOG_PICKAXE_REGEX_HELP, conflicts_with = "pickaxe_string", value_parser = crate::parse_text)]
    pub pickaxe_regex: Option<String>,
    #[arg(long, value_name = "PATH", help = LOG_PATH_HELP, conflicts_with = "follow", value_parser = crate::parse_text)]
    pub path: Option<String>,
    #[arg(
        short = 'n',
        long,
        value_name = "N",
        help = LOG_LIMIT_HELP,
        value_parser = parse_limit
    )]
    pub limit: Option<u32>,
    #[arg(
        long,
        value_name = "SNAPSHOT:POSITION",
        help = LOG_CURSOR_HELP,
        value_parser = parse_cursor
    )]
    pub cursor: Option<GraphCursor>,
    #[arg(long, help = LOG_GRAPH_HELP)]
    pub graph: bool,
    #[arg(long, value_name = "PATTERN", help = LOG_AUTHOR_HELP, value_parser = crate::parse_text)]
    pub author: Option<String>,
    #[arg(long, value_name = "DATE", help = LOG_SINCE_HELP, value_parser = crate::parse_text)]
    pub since: Option<String>,
    #[arg(long, value_name = "DATE", help = LOG_UNTIL_HELP, value_parser = crate::parse_text)]
    pub until: Option<String>,
    #[arg(long, help = LOG_ONELINE_HELP)]
    pub oneline: bool,
    #[arg(
        short = 'p',
        long,
        help = LOG_PATCH_HELP,
        conflicts_with_all = ["graph", "follow", "path", "paths", "pickaxe_string", "pickaxe_regex"]
    )]
    pub patch: bool,
    #[arg(short = 'm', help = LOG_EVERY_PARENT_HELP, requires = "patch")]
    pub every_parent: bool,
    #[arg(long, value_name = "PATH", help = LOG_FOLLOW_HELP, value_parser = crate::parse_text)]
    pub follow: Option<String>,
    #[arg(
        long,
        alias = "pretty",
        value_name = "FORMAT",
        help = pretty::FORMAT_HELP,
        value_parser = pretty::parse,
        conflicts_with_all =
            ["oneline", "graph", "follow", "path", "patch", "pickaxe_string", "pickaxe_regex"]
    )]
    pub format: Option<Pretty>,
    #[arg(long, value_name = "STYLE", help = pretty::DATE_HELP, requires = "format", value_parser = crate::parse_text)]
    pub date: Option<String>,
    #[arg(long, help = LOG_REVERSE_HELP, requires = "format")]
    pub reverse: bool,
    #[arg(value_name = "REF", help = LOG_REF_HELP)]
    pub refs: Vec<String>,
    #[arg(value_name = "PATH", help = LOG_PATHS_HELP, last = true, num_args = 1.., value_parser = crate::parse_text)]
    pub paths: Vec<String>,
}

pub async fn dispatch(target: &Target, args: LogArgs) -> Result<Output, Failure> {
    let LogArgs {
        pickaxe_string,
        pickaxe_regex,
        path,
        limit,
        cursor,
        graph,
        author,
        since,
        until,
        oneline,
        patch,
        every_parent,
        follow: followed,
        format,
        date,
        reverse,
        refs,
        paths,
    } = args;
    let selects = limit.is_some()
        || cursor.is_some()
        || graph
        || author.is_some()
        || since.is_some()
        || until.is_some()
        || !refs.is_empty()
        || !paths.is_empty();
    let mode = match &pickaxe_regex {
        Some(_) => HistorySearchMode::ChangedLines,
        None => HistorySearchMode::Occurrences,
    };
    if let Some(pattern) = pickaxe_string.or(pickaxe_regex) {
        if selects || followed.is_some() {
            return Err(validation(PICKAXE_OPTIONS_ERROR).into());
        }
        return search(target, HistorySearchRequest { mode, pattern, path }, oneline).await;
    }
    if let Some(path) = followed.or(path) {
        if selects || oneline {
            return Err(validation(LOG_FOLLOW_OPTIONS_ERROR).into());
        }
        return follow(target, &path).await;
    }
    let filter = git_engine::LogFilter { author, since, until, ..git_engine::LogFilter::default() };
    let request = LogRequest { limit, cursor, graph, filter, oneline, refs, paths };
    if patch {
        return patches(target, request, every_parent).await;
    }
    match format {
        Some(Pretty::Template { template, separated }) => {
            let form = Form { template, separated, date, reverse };
            return formatted(target, request, form).await;
        }
        Some(Pretty::Medium) | None if date.is_some() || reverse => {
            return Err(validation(TEMPLATE_ONLY).into());
        }
        Some(Pretty::Medium) | None => {}
    }
    run(target, request).await
}

async fn follow(target: &Target, path: &str) -> Result<Output, Failure> {
    let path = target.path_argument(path)?;
    let result = target.read(ReadOperation::FileHistory { path, revision: None }).await?;
    expect_read!(result, FileHistory(entries), COMMAND);
    let text = entries
        .iter()
        .map(|entry| {
            views::sanitized_line([
                &short_sha(&entry.sha),
                &entry.author,
                &entry.path,
                &entry.summary,
            ])
        })
        .collect::<String>();
    Output::new(COMMAND, &ReadResult::FileHistory(entries), text)
}

pub async fn blame(target: &Target, path: &str, revision: Option<&str>) -> Result<Output, Failure> {
    let path = target.path_argument(path)?;
    let result = target
        .read(ReadOperation::FileBlame { path, revision: revision.map(str::to_owned) })
        .await?;
    expect_read!(result, FileBlame(blame), BLAME_COMMAND);
    let text = blame
        .lines
        .iter()
        .map(|line| {
            let author = if line.before_history {
                copy::BLAME_BEFORE_HISTORY.as_str()
            } else {
                &line.author
            };
            views::sanitized_line([
                &short_sha(&line.sha),
                author,
                &line.number.to_string(),
                &line.content,
            ])
        })
        .collect::<String>();
    Output::new(BLAME_COMMAND, &ReadResult::FileBlame(blame), text)
}
const CURSOR_SEPARATOR: char = ':';
const SELECTION_SEPARATOR: char = '~';
const HIDDEN_REF_PREFIX: char = '^';
const RANGE_SEPARATOR: &str = "..";
const SYMMETRIC_RANGE_SEPARATOR: &str = "...";
const RANGE_DEFAULT_REVISION: &str = "HEAD";
const RANGE_SIDE_HIDDEN: &str = "range sides must be plain revisions, not ^revision";
const SYMMETRIC_RANGE_UNSUPPORTED: &str = "symmetric A...B ranges are not supported; use A..B";
const LIMIT_NOT_A_NUMBER: &str = "limit must be a positive integer";
const LIMIT_OUT_OF_RANGE: &str = "limit must be between 1 and the page bound";
const MALFORMED_CURSOR: &str = "cursor must be formatted as SNAPSHOT:POSITION";
const EMPTY_HIDDEN_REF: &str = "hidden ref filter must not be empty after '^'";
const MALFORMED_SELECTION: &str = "malformed log selection";
const PATH_CURSOR_KIND: &str = "path-history";
const PATH_HISTORY_OPERATION: &str = "log";
const PATH_CURSOR_INVALID: &str = "path history cursor is invalid";
const PATH_CURSOR_MALFORMED: &str = "path history cursor is malformed";
const PATH_CURSOR_INPUT_BOUND: &str = "path history cursor exceeds the input bound";
const PATH_CURSOR_SELECTION_CHANGED: &str = "path history selection changed";
const PATH_CURSOR_HISTORY_CHANGED: &str = "path history or repository changed";
const PATH_CURSOR_POSITION_INVALID: &str = "path history cursor position is invalid";
const PATH_CURSOR_OUT_OF_RANGE: &str = "path history cursor is out of range";
const PATH_CURSOR_SERIALIZATION_FAILED: &str = "path history cursor serialization failed";
const REVISION_FILE_NOT_FOUND_CODE: &str = "revision_file_not_found";
const REFS_DIGEST_HEX_BYTES: usize = 64;
const GRAPH_SNAPSHOT_ID_HEX_BYTES: usize = 32;
const LOG_REMOTE_ENVELOPE_BUDGET_BYTES: usize = shared_types::remote_protocol::MIN_FRAME_BYTES;

fn cursor_rejected(snapshot_id: &str, detail: &str) -> Error {
    Error::GraphCursorRejected { snapshot_id: snapshot_id.to_owned(), detail: detail.to_owned() }
}

fn validation(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn encode_json(value: &(impl Serialize + ?Sized), failure: &str) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(value).map_err(|error| validation(&format!("{failure}: {error}")))
}

fn expand_ranges(refs: Vec<String>) -> Result<Vec<String>, Error> {
    let mut expanded = Vec::with_capacity(refs.len());
    for reference in refs {
        if reference.starts_with(HIDDEN_REF_PREFIX) {
            expanded.push(reference);
            continue;
        }
        if reference.contains(SYMMETRIC_RANGE_SEPARATOR) {
            return Err(validation(SYMMETRIC_RANGE_UNSUPPORTED));
        }
        match reference.split_once(RANGE_SEPARATOR) {
            Some((from, to)) => {
                if from.starts_with(HIDDEN_REF_PREFIX) || to.starts_with(HIDDEN_REF_PREFIX) {
                    return Err(validation(RANGE_SIDE_HIDDEN));
                }
                let from = if from.is_empty() { RANGE_DEFAULT_REVISION } else { from };
                let to = if to.is_empty() { RANGE_DEFAULT_REVISION } else { to };
                expanded.push(format!("{HIDDEN_REF_PREFIX}{from}"));
                expanded.push(to.to_owned());
            }
            None => expanded.push(reference),
        }
    }
    Ok(expanded)
}

fn commit_sha(sha: &str, oneline: bool) -> String {
    if oneline { short_sha(sha) } else { sha.to_owned() }
}

async fn search(
    target: &Target,
    request: HistorySearchRequest,
    oneline: bool,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::HistorySearch { request }).await?;
    expect_read!(&result, HistorySearch(outcome), COMMAND);
    let mut text = outcome
        .hits
        .iter()
        .map(|hit| views::sanitized_line([&commit_sha(&hit.sha, oneline), &hit.summary]))
        .collect::<String>();
    if outcome.truncated {
        text.push_str(&format!("{}\n", copy::LOG_SEARCH_TRUNCATED));
    }
    if outcome.unread > 0 {
        let unread = copy::log_unread(outcome.unread, git_engine::MAX_HISTORY_SEARCH_COMMITS);
        text.push_str(&format!("{unread}\n"));
    }
    if outcome.older_absent {
        text.push_str(&format!("{}\n", copy::LOG_OLDER_ABSENT));
    }
    Output::new(COMMAND, &result, text)
}

struct LogSelection {
    refs_digest: String,
    seed_filter: Option<GraphSeedFilter>,
    positive_refs: Vec<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PathLogSelection {
    refs: Vec<String>,
    paths: Vec<String>,
    history_digest: String,
}

#[derive(Serialize)]
struct PathLogRequest<'a> {
    refs: &'a [String],
    paths: &'a [String],
    limit: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PathLogData<'a> {
    request: PathLogRequest<'a>,
    commits: &'a [shared_types::FileHistoryEntry],
    next_cursor: Option<GraphCursor>,
}

struct WalkOptions {
    limit: Option<u32>,
    cursor: Option<GraphCursor>,
    graph: bool,
    filter: git_engine::LogFilter,
    oneline: bool,
    refs: Vec<String>,
    render_text: bool,
}

pub fn parse_limit(value: &str) -> Result<u32, Error> {
    let limit: u32 = value.parse().map_err(|_| validation(LIMIT_NOT_A_NUMBER))?;
    let bound = git_engine::GraphPageLimits::default().max_page_nodes;
    if limit == 0 || limit > bound {
        return Err(Error::Validation { reason: format!("{LIMIT_OUT_OF_RANGE} (1..={bound})") });
    }
    Ok(limit)
}

pub fn parse_cursor(value: &str) -> Result<GraphCursor, Error> {
    let (snapshot_id, position) =
        value.split_once(CURSOR_SEPARATOR).ok_or_else(|| validation(MALFORMED_CURSOR))?;
    if snapshot_id.is_empty() || position.is_empty() {
        return Err(validation(MALFORMED_CURSOR));
    }
    Ok(GraphCursor { snapshot_id: snapshot_id.to_owned(), position: position.to_owned() })
}

struct LogRequest {
    limit: Option<u32>,
    cursor: Option<GraphCursor>,
    graph: bool,
    filter: git_engine::LogFilter,
    oneline: bool,
    refs: Vec<String>,
    paths: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PatchLogEntry {
    commit: CommitNode,
    parent: Option<String>,
    files: Vec<DiffFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PatchLogData {
    entries: Vec<PatchLogEntry>,
    next_cursor: Option<GraphCursor>,
}

async fn patches(
    target: &Target,
    request: LogRequest,
    every_parent: bool,
) -> Result<Output, Failure> {
    let LogRequest { limit, cursor, graph, filter, oneline, refs, paths } = request;
    if graph || !paths.is_empty() {
        return Err(validation(PATCH_SELECTION).into());
    }
    let mut commits = Vec::new();
    let mut next_cursor = None;
    let options = WalkOptions { limit, cursor, graph, filter, oneline, refs, render_text: false };
    walk(target, options, |page, _| {
        if commits.len() + page.nodes.len() > MAX_PATCH_COMMITS {
            return Err(validation(PATCH_BOUND).into());
        }
        commits.extend(page.nodes);
        next_cursor = page.next_cursor;
        Ok(())
    })
    .await?;
    let mut entries = Vec::new();
    let mut text = String::new();
    for commit in commits {
        let merge = commit.parents.len() > 1;
        let shown = if every_parent { commit.parents.len().max(1) } else { 1 };
        for index in 0..shown {
            let parent = commit.parents.get(index).cloned();
            let (files, patch) = if merge && !every_parent {
                (Vec::new(), String::new())
            } else {
                let diff_target = show::against(parent.as_ref(), commit.sha.clone());
                show::commit_patch(target, COMMAND, diff_target).await?
            };
            if oneline {
                text.push_str(&views::sanitized_line([&short_sha(&commit.sha), &commit.summary]));
            } else {
                text.push_str(&show::header(&commit));
                text.push_str("\n\n");
            }
            text.push_str(&patch);
            entries.push(PatchLogEntry { commit: commit.clone(), parent, files });
        }
    }
    let more = next_cursor.is_some();
    let output = Output::new(
        COMMAND,
        &OperationResult {
            operation: PATCH_OPERATION,
            data: PatchLogData { entries, next_cursor },
        },
        text,
    )?;
    if more {
        return Ok(output.with_stderr(format!("{}\n", copy::LOG_MORE)));
    }
    Ok(output)
}

struct Form {
    template: String,
    separated: bool,
    date: Option<String>,
    reverse: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FormatLogData {
    entries: Vec<pretty::Formatted>,
    next_cursor: Option<GraphCursor>,
}

fn tree_paths(target: &Target, paths: &[String]) -> Result<Vec<String>, Failure> {
    paths
        .iter()
        .map(|path| target.repository_tree_path_argument(path).map_err(Failure::from))
        .collect()
}

struct Selected {
    shas: Vec<String>,
    next_cursor: Option<GraphCursor>,
    notice: String,
}

async fn selected(target: &Target, options: WalkOptions) -> Result<Selected, Failure> {
    let limit = options.limit;
    let mut shas = Vec::new();
    let mut next_cursor = None;
    let mut notice = String::new();
    walk(target, options, |page, _| {
        shas.extend(page.nodes.into_iter().map(|node| node.sha));
        if let Some(reason) = page.truncation
            && (limit.is_some() || page.next_cursor.is_none())
        {
            append_truncation(&mut notice, reason);
        }
        next_cursor = page.next_cursor;
        Ok(())
    })
    .await?;
    Ok(Selected { shas, next_cursor, notice })
}

async fn formatted(target: &Target, request: LogRequest, form: Form) -> Result<Output, Failure> {
    let LogRequest { limit, cursor, graph, mut filter, oneline, refs, paths } = request;
    filter.paths = tree_paths(target, &paths)?;
    let options = WalkOptions { limit, cursor, graph, filter, oneline, refs, render_text: false };
    let Selected { mut shas, next_cursor, notice } = selected(target, options).await?;
    if form.reverse {
        shas.reverse();
    }
    let entries =
        pretty::render(target, COMMAND, &shas, &form.template, form.date.as_deref()).await?;
    let text = pretty::joined(&entries, form.separated);
    let output = pretty::exact(Output::new(
        COMMAND,
        &OperationResult {
            operation: LOG_FORMAT_OPERATION,
            data: FormatLogData { entries, next_cursor },
        },
        text,
    )?);
    if notice.is_empty() {
        return Ok(output);
    }
    Ok(output.with_stderr(notice))
}

async fn run(target: &Target, request: LogRequest) -> Result<Output, Failure> {
    let LogRequest { limit, cursor, graph, mut filter, oneline, refs, paths } = request;
    if !paths.is_empty() {
        if graph || filter.author.is_some() || filter.since.is_some() || filter.until.is_some() {
            filter.paths = tree_paths(target, &paths)?;
        } else {
            return path_history(target, limit, cursor, oneline, refs, paths).await;
        }
    }
    let path_probe = (!paths.is_empty()).then(|| (refs.clone(), paths.clone()));
    let complete_history = limit.is_none() && cursor.is_none();
    let mut combined: Option<GraphPage> = None;
    let mut text = String::new();
    let options = WalkOptions { limit, cursor, graph, filter, oneline, refs, render_text: true };
    walk(target, options, |page, rendered| {
        text.push_str(&rendered);
        if complete_history {
            match &mut combined {
                Some(all) => {
                    all.nodes.extend(page.nodes);
                    all.layout.extend(page.layout);
                    all.next_cursor = page.next_cursor;
                    all.has_more = page.has_more;
                    all.truncation = page.truncation;
                }
                None => combined = Some(page),
            }
        } else {
            combined = Some(page);
        }
        Ok(())
    })
    .await?;
    let page = combined.ok_or_else(|| result_mismatch(COMMAND))?;
    if page.nodes.is_empty()
        && let Some((refs, paths)) = path_probe
    {
        path_history(target, Some(1), None, oneline, refs, paths).await?;
    }
    let has_more = page.next_cursor.is_some();
    let output = Output::new(COMMAND, &ReadResult::GraphPage(page), text)?;
    if has_more && (graph || oneline) && !complete_history {
        return Ok(output.with_stderr(format!("{}\n", copy::LOG_MORE)));
    }
    Ok(output)
}

async fn path_history(
    target: &Target,
    limit: Option<u32>,
    cursor: Option<GraphCursor>,
    oneline: bool,
    refs: Vec<String>,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let refs = expand_ranges(refs)?;
    let mut positive = Vec::new();
    let mut hidden = Vec::new();
    for reference in &refs {
        if let Some(reference) = reference.strip_prefix(HIDDEN_REF_PREFIX) {
            if reference.is_empty() {
                return Err(validation(EMPTY_HIDDEN_REF).into());
            }
            hidden.push(resolve_revision(target, COMMAND, reference).await?);
        } else {
            positive.push(resolve_revision(target, COMMAND, reference).await?);
        }
    }
    if positive.is_empty() {
        if hidden.is_empty() {
            positive.push(resolve_revision(target, COMMAND, "HEAD").await?);
        } else {
            let result = target.read(ReadOperation::BranchRefs {}).await?;
            expect_read!(result, Branches(branches), COMMAND);
            positive.extend(branches.into_iter().map(|branch| branch.target_sha));
        }
    }
    let history = encode_json(
        &(target.repository_path()?, &positive, &hidden),
        PATH_CURSOR_SERIALIZATION_FAILED,
    )?;
    let selection = PathLogSelection {
        refs,
        paths: paths.clone(),
        history_digest: format!("{:x}", Sha256::digest(history)),
    };
    let offset = match cursor {
        Some(cursor) => {
            if cursor.snapshot_id != PATH_CURSOR_KIND {
                return Err(cursor_rejected(&cursor.snapshot_id, PATH_CURSOR_INVALID).into());
            }
            if cursor_hint(&cursor).len() > target.request_limit() {
                return Err(validation(PATH_CURSOR_INPUT_BOUND).into());
            }
            let (offset, encoded) = cursor
                .position
                .split_once(SELECTION_SEPARATOR)
                .ok_or_else(|| cursor_rejected(&cursor.snapshot_id, PATH_CURSOR_MALFORMED))?;
            let decoded = URL_SAFE_NO_PAD
                .decode(encoded)
                .map_err(|_| cursor_rejected(&cursor.snapshot_id, PATH_CURSOR_MALFORMED))?;
            let previous = serde_json::from_slice::<PathLogSelection>(&decoded)
                .map_err(|_| cursor_rejected(&cursor.snapshot_id, PATH_CURSOR_MALFORMED))?;
            if previous.refs != selection.refs || previous.paths != selection.paths {
                return Err(
                    cursor_rejected(&cursor.snapshot_id, PATH_CURSOR_SELECTION_CHANGED).into()
                );
            }
            if previous.history_digest != selection.history_digest {
                return Err(
                    cursor_rejected(&cursor.snapshot_id, PATH_CURSOR_HISTORY_CHANGED).into()
                );
            }
            offset
                .parse::<usize>()
                .map_err(|_| cursor_rejected(PATH_CURSOR_KIND, PATH_CURSOR_POSITION_INVALID))?
        }
        None => 0,
    };
    let mut known = histories_of(target, &positive, &paths).await?;
    if known.is_empty()
        && let (Some(revision), Some(path)) = (positive.first(), paths.first())
    {
        return Err(
            Error::RevisionFileNotFound { revision: revision.clone(), path: path.clone() }.into()
        );
    }
    let filter = git_engine::LogFilter {
        paths: tree_paths(target, &paths)?,
        ..git_engine::LogFilter::default()
    };
    let options = WalkOptions {
        limit: None,
        cursor: None,
        graph: false,
        filter,
        oneline,
        refs: selection.refs.clone(),
        render_text: false,
    };
    let Selected { shas, notice, .. } = selected(target, options).await?;
    let mut commits = Vec::with_capacity(shas.len());
    for sha in shas {
        commits.push(match known.remove(&sha) {
            Some(entry) => entry,
            None => entry_at(target, &paths, &sha).await?,
        });
    }
    if offset > commits.len() {
        return Err(cursor_rejected(PATH_CURSOR_KIND, PATH_CURSOR_OUT_OF_RANGE).into());
    }
    let end = limit
        .map_or(commits.len(), |value| offset.saturating_add(value as usize).min(commits.len()));
    let page = commits[offset..end].to_vec();
    let next_cursor = (end < commits.len())
        .then(|| {
            let bytes = encode_json(&selection, PATH_CURSOR_SERIALIZATION_FAILED)?;
            if bytes.len() > target.request_limit() {
                return Err(validation(PATH_CURSOR_INPUT_BOUND).into());
            }
            let position =
                format!("{}{}{}", end, SELECTION_SEPARATOR, URL_SAFE_NO_PAD.encode(bytes));
            let cursor = GraphCursor { snapshot_id: PATH_CURSOR_KIND.to_owned(), position };
            if cursor_hint(&cursor).len() > target.request_limit() {
                return Err(validation(PATH_CURSOR_INPUT_BOUND).into());
            }
            Ok::<_, Failure>(cursor)
        })
        .transpose()?;
    let text = page
        .iter()
        .map(|entry| views::sanitized_line([&commit_sha(&entry.sha, oneline), &entry.summary]))
        .collect::<String>();
    let has_more = next_cursor.is_some();
    let output = Output::new(
        COMMAND,
        &OperationResult {
            operation: PATH_HISTORY_OPERATION,
            data: PathLogData {
                request: PathLogRequest { refs: &selection.refs, paths: &selection.paths, limit },
                commits: &page,
                next_cursor,
            },
        },
        text,
    )?;
    let mut diagnostics = notice;
    if has_more {
        diagnostics.push_str(&format!("{}\n", copy::LOG_MORE));
    }
    if diagnostics.is_empty() {
        return Ok(output);
    }
    Ok(output.with_stderr(diagnostics))
}

async fn entry_at(
    target: &Target,
    paths: &[String],
    sha: &str,
) -> Result<shared_types::FileHistoryEntry, Failure> {
    for path in tree_paths(target, paths)? {
        let entries = path_history_entries(target, path, sha).await?;
        if let Some(entry) = entries.into_iter().find(|entry| entry.sha == sha) {
            return Ok(entry);
        }
    }
    Err(result_mismatch(COMMAND))
}

async fn histories_of(
    target: &Target,
    revisions: &[String],
    paths: &[String],
) -> Result<HashMap<String, shared_types::FileHistoryEntry>, Failure> {
    let mut commits = HashMap::new();
    for revision in revisions {
        for path in paths {
            let path = target.repository_tree_path_argument(path)?;
            for entry in path_history_entries(target, path, revision).await? {
                commits.entry(entry.sha.clone()).or_insert(entry);
            }
        }
    }
    Ok(commits)
}

async fn path_history_entries(
    target: &Target,
    path: String,
    revision: &str,
) -> Result<Vec<shared_types::FileHistoryEntry>, Failure> {
    match target
        .read(ReadOperation::FileHistory { path, revision: Some(revision.to_owned()) })
        .await
    {
        Ok(ReadResult::FileHistory(entries)) => Ok(entries),
        Ok(_) => Err(result_mismatch(COMMAND)),
        Err(Failure::Local(Error::RevisionFileNotFound { .. }))
        | Err(Failure::Remote { code: REVISION_FILE_NOT_FOUND_CODE, .. }) => Ok(Vec::new()),
        Err(Failure::Host { code, .. }) if code == REVISION_FILE_NOT_FOUND_CODE => Ok(Vec::new()),
        Err(failure) => Err(failure),
    }
}

pub async fn stream(
    target: &Target,
    graph: bool,
    filter: git_engine::LogFilter,
    oneline: bool,
    refs: Vec<String>,
    mut emit: impl FnMut(&str) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let options =
        WalkOptions { limit: None, cursor: None, graph, filter, oneline, refs, render_text: true };
    walk(target, options, |_, rendered| emit(&rendered)).await
}

pub async fn stream_json(
    target: &Target,
    graph: bool,
    filter: git_engine::LogFilter,
    oneline: bool,
    refs: Vec<String>,
    mut emit: impl FnMut(&Output) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let options =
        WalkOptions { limit: None, cursor: None, graph, filter, oneline, refs, render_text: false };
    walk(target, options, |page, _| {
        let output = Output::new(COMMAND, &ReadResult::GraphPage(page), String::new())?;
        emit(&output)
    })
    .await
}

async fn history_cut(target: &Target) -> Result<Vec<String>, Failure> {
    let result = target.read(ReadOperation::HistoryCut {}).await?;
    expect_read!(result, HistoryCut(cut), COMMAND);
    Ok(cut)
}

async fn walk(
    target: &Target,
    options: WalkOptions,
    mut emit: impl FnMut(GraphPage, String) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let WalkOptions { limit, cursor, graph, filter, oneline, refs, render_text } = options;
    let refs = expand_ranges(refs)?;
    let complete_history = limit.is_none() && cursor.is_none();
    let limit_requested = limit.is_some();
    let limit = match limit {
        Some(limit) => limit,
        None => DEFAULT_LIMIT,
    };
    let (mut selection, cursor) = if let Some(cursor) = cursor {
        let (selection, cursor) = decode_selection(cursor, target.request_limit())?;
        if selection.refs_digest != refs_digest(&refs)? {
            return Err(cursor_rejected(&cursor.snapshot_id, "log selection changed").into());
        }
        (selection, Some(cursor))
    } else {
        let (seed_filter, positive_refs) = seed_filter(target, &refs).await?;
        (LogSelection { refs_digest: refs_digest(&refs)?, seed_filter, positive_refs }, None)
    };
    let decorations =
        if !render_text || graph || oneline { None } else { Some(decorations(target).await?) };
    let cursor_budget_bytes =
        log_cursor_budget(target, &selection.refs_digest, limit, &filter, graph, oneline)?;
    let cut = if render_text { history_cut(target).await? } else { Vec::new() };
    let mut cursor = cursor;
    loop {
        let request = GraphPageRequest {
            seed_filter: selection.seed_filter.clone(),
            pinned_sha: None,
            cursor: cursor.clone(),
            limit,
        };
        let operation = checked_log_operation(
            target,
            request,
            &selection,
            &filter,
            graph,
            oneline,
            cursor_budget_bytes,
        )?;
        let result = target.read(operation).await?;
        expect_variant!(result, ReadResult::LogPage { mut page, text: stock_text }, COMMAND);
        if complete_history
            && (page.has_more != page.next_cursor.is_some()
                || page.has_more && page.nodes.is_empty())
        {
            return Err(result_mismatch(COMMAND));
        }
        let next = page.next_cursor.clone();
        let continuation = LogSelection {
            refs_digest: selection.refs_digest.clone(),
            seed_filter: None,
            positive_refs: Vec::new(),
        };
        page.next_cursor = page
            .next_cursor
            .as_ref()
            .map(|next| {
                let encoded = encode_selection(next, &continuation, target.request_limit())?;
                checked_log_operation(
                    target,
                    GraphPageRequest {
                        seed_filter: None,
                        pinned_sha: None,
                        cursor: Some(encoded.clone()),
                        limit,
                    },
                    &continuation,
                    &filter,
                    graph,
                    oneline,
                    cursor_budget_bytes,
                )?;
                Ok::<_, Failure>(encoded)
            })
            .transpose()?;
        let mut text = String::new();
        if render_text {
            if graph || oneline {
                let stock_text = stock_text.as_deref().ok_or_else(|| result_mismatch(COMMAND))?;
                text.push_str(
                    &stock_text.split('\n').map(views::sanitize).collect::<Vec<_>>().join("\n"),
                );
            } else {
                let decorations = decorations.as_ref().ok_or_else(|| result_mismatch(COMMAND))?;
                let has_more = page.next_cursor.is_some() && !complete_history && !limit_requested;
                text.push_str(&views::log(&page, decorations, has_more));
            }
            if page.nodes.iter().any(|node| cut.contains(&node.sha)) {
                text.push_str(&format!("{}\n", copy::LOG_HISTORY_CUT));
            }
            if let Some(reason) = page.truncation
                && (!complete_history || next.is_none())
            {
                append_truncation(&mut text, reason);
            }
        }
        emit(page, text)?;
        if !complete_history {
            return Ok(());
        }
        match next {
            Some(next) => {
                cursor = Some(next);
                selection = continuation;
            }
            None => return Ok(()),
        }
    }
}

fn checked_log_operation(
    target: &Target,
    request: GraphPageRequest,
    selection: &LogSelection,
    filter: &git_engine::LogFilter,
    graph: bool,
    oneline: bool,
    cursor_budget_bytes: usize,
) -> Result<ReadOperation, Failure> {
    let operation = ReadOperation::LogPage {
        request,
        positive_refs: selection.positive_refs.clone(),
        filter: filter.clone(),
        graph,
        oneline,
        cursor_budget_bytes,
    };
    let request = RepositoryOperation::Read(operation.clone());
    let (bytes, bound) = log_operation_size(target, &request)?;
    if bytes > bound {
        return Err(validation("log request exceeds the input bound").into());
    }
    Ok(operation)
}

fn log_operation_size(
    target: &Target,
    request: &RepositoryOperation,
) -> Result<(usize, usize), Failure> {
    let remote_bytes = target.request_frame_len(request)?;
    let (bytes, bound) = match remote_bytes {
        Some(bytes) => (bytes, target.request_limit()),
        None => {
            let bytes = encode_json(request, "log request serialization failed")?;
            (bytes.len(), target.request_limit() - LOG_REMOTE_ENVELOPE_BUDGET_BYTES)
        }
    };
    Ok((bytes, bound))
}

fn log_cursor_budget(
    target: &Target,
    refs_digest: &str,
    limit: u32,
    filter: &git_engine::LogFilter,
    graph: bool,
    oneline: bool,
) -> Result<usize, Failure> {
    let probe = ReadOperation::LogPage {
        request: GraphPageRequest {
            seed_filter: None,
            pinned_sha: None,
            cursor: Some(GraphCursor {
                snapshot_id: "0".repeat(GRAPH_SNAPSHOT_ID_HEX_BYTES),
                position: format!("{SELECTION_SEPARATOR}{refs_digest}"),
            }),
            limit,
        },
        positive_refs: Vec::new(),
        filter: filter.clone(),
        graph,
        oneline,
        cursor_budget_bytes: usize::MAX,
    };
    let (bytes, bound) = log_operation_size(target, &RepositoryOperation::Read(probe))?;
    let available = bound
        .checked_sub(bytes)
        .ok_or_else(|| validation("log request exceeds the input bound"))?;
    Ok(available.min(git_engine::MAX_STREAMED_LOG_CURSOR_BYTES))
}

pub(super) fn append_truncation(text: &mut String, reason: GraphTruncation) {
    let reason = match reason {
        GraphTruncation::NodeBudgetExhausted => copy::LOG_NODE_BUDGET,
        GraphTruncation::ResponseSizeBudgetExhausted => copy::LOG_SIZE_BUDGET,
    };
    text.push_str(&format!("{}\n", copy::log_truncated(reason)));
}

fn encode_selection(
    cursor: &GraphCursor,
    selection: &LogSelection,
    bound: usize,
) -> Result<GraphCursor, Failure> {
    let encoded = GraphCursor {
        snapshot_id: cursor.snapshot_id.clone(),
        position: format!("{}{SELECTION_SEPARATOR}{}", cursor.position, selection.refs_digest),
    };
    if cursor_hint(&encoded).len() > bound {
        return Err(validation("log cursor exceeds the input bound").into());
    }
    Ok(encoded)
}

fn decode_selection(
    cursor: GraphCursor,
    bound: usize,
) -> Result<(LogSelection, GraphCursor), Failure> {
    if cursor_hint(&cursor).len() > bound {
        return Err(
            cursor_rejected(&cursor.snapshot_id, "log selection exceeds the input bound").into()
        );
    }
    let (position, refs_digest) = cursor
        .position
        .rsplit_once(SELECTION_SEPARATOR)
        .ok_or_else(|| cursor_rejected(&cursor.snapshot_id, MALFORMED_SELECTION))?;
    let malformed = || cursor_rejected(&cursor.snapshot_id, MALFORMED_SELECTION);
    if position.is_empty()
        || refs_digest.len() != REFS_DIGEST_HEX_BYTES
        || !refs_digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(malformed().into());
    }
    let selection = LogSelection {
        refs_digest: refs_digest.to_owned(),
        seed_filter: None,
        positive_refs: Vec::new(),
    };
    Ok((selection, GraphCursor { snapshot_id: cursor.snapshot_id, position: position.to_owned() }))
}

fn refs_digest(refs: &[String]) -> Result<String, Failure> {
    let bytes = encode_json(refs, "log selection serialization failed")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) fn cursor_hint(cursor: &GraphCursor) -> String {
    format!("{}{CURSOR_SEPARATOR}{}", cursor.snapshot_id, cursor.position)
}

async fn seed_filter(
    target: &Target,
    refs: &[String],
) -> Result<(Option<GraphSeedFilter>, Vec<String>), Failure> {
    let mut hidden = Vec::new();
    let mut positive = Vec::new();
    for reference in refs {
        match reference.strip_prefix(HIDDEN_REF_PREFIX) {
            Some(rest) if !rest.is_empty() => {
                hidden.push(resolve_revision(target, COMMAND, rest).await?);
            }
            Some(_) => return Err(validation(EMPTY_HIDDEN_REF).into()),
            None => positive.push(resolve_revision(target, COMMAND, reference).await?),
        }
    }
    if positive.is_empty() && hidden.is_empty() {
        let result = target.read(ReadOperation::ResolveHeadCommit {}).await?;
        expect_read!(result, ResolveHeadCommit(head), COMMAND);
        match head {
            Some(oid) => positive.push(oid),
            None => return Ok((None, Vec::new())),
        }
    }
    Ok((Some(GraphSeedFilter { hidden_refs: hidden, solo_ref: None }), positive))
}

async fn decorations(target: &Target) -> Result<HashMap<String, Vec<String>>, Failure> {
    let result = target.read(ReadOperation::BranchRefs {}).await?;
    expect_read!(&result, Branches(branches), COMMAND);
    let ordered = views::ordered_by_kind(branches);
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for branch in ordered {
        map.entry(branch.target_sha.clone()).or_default().push(branch.decoration());
    }
    Ok(map)
}

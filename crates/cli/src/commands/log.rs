use crate::commands::revision::resolve_revision;
use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    BranchRef, GraphCursor, GraphPage, GraphPageRequest, GraphSeedFilter, GraphTruncation, RefKind,
};
use std::collections::{HashMap, HashSet};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_operation::RepositoryOperation;

const COMMAND: &str = "log";
pub const DEFAULT_LIMIT: u32 = 50;
const BLAME_COMMAND: &str = "blame";
const SHORT_FILE_SHA: usize = 8;

pub async fn follow(target: &Target, path: &str) -> Result<Output, Failure> {
    let path = target.path_argument(path)?;
    let result = target.read(ReadOperation::FileHistory { path, revision: None }).await?;
    let ReadResult::FileHistory(entries) = result else { return Err(result_mismatch(COMMAND)) };
    let mut text = String::new();
    for entry in &entries {
        text.push_str(&format!(
            "{} {} {}\n",
            entry.sha.chars().take(SHORT_FILE_SHA).collect::<String>(),
            views::sanitize(&entry.path),
            views::sanitize(&entry.summary)
        ));
    }
    Output::new(COMMAND, &ReadResult::FileHistory(entries), text)
}

pub async fn blame(target: &Target, path: &str, revision: Option<&str>) -> Result<Output, Failure> {
    let path = target.path_argument(path)?;
    let result = target
        .read(ReadOperation::FileBlame { path, revision: revision.map(str::to_owned) })
        .await?;
    let ReadResult::FileBlame(blame) = result else { return Err(result_mismatch(BLAME_COMMAND)) };
    let mut text = String::new();
    for line in &blame.lines {
        text.push_str(&format!(
            "{} {} {}\n",
            line.sha.chars().take(SHORT_FILE_SHA).collect::<String>(),
            line.number,
            views::sanitize(&line.content)
        ));
    }
    Output::new(BLAME_COMMAND, &ReadResult::FileBlame(blame), text)
}
const CURSOR_SEPARATOR: char = ':';
const SELECTION_SEPARATOR: char = '~';
const HIDDEN_REF_PREFIX: char = '^';
const LIMIT_NOT_A_NUMBER: &str = "limit must be a positive integer";
const LIMIT_OUT_OF_RANGE: &str = "limit must be between 1 and the page bound";
const MALFORMED_CURSOR: &str = "cursor must be formatted as SNAPSHOT:POSITION";
const EMPTY_HIDDEN_REF: &str = "hidden ref filter must not be empty after '^'";
const NEXT_PREFIX: &str = "next ";
const TRUNCATED_PREFIX: &str = "truncated: ";
const SEARCH_TRUNCATED: &str = "search stopped at its commit or hit bound\n";
const SEARCH_SHORT_SHA_CHARS: usize = 7;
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

pub async fn search(
    target: &Target,
    request: shared_types::HistorySearchRequest,
    oneline: bool,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::HistorySearch { request }).await?;
    let ReadResult::HistorySearch(outcome) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let mut text = String::new();
    for hit in &outcome.hits {
        let sha = if oneline {
            hit.sha.chars().take(SEARCH_SHORT_SHA_CHARS).collect::<String>()
        } else {
            hit.sha.clone()
        };
        text.push_str(&views::sanitize(&sha));
        text.push(' ');
        text.push_str(&views::sanitize(&hit.summary));
        text.push('\n');
    }
    if outcome.truncated {
        text.push_str(SEARCH_TRUNCATED);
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
struct PathLogPage<'a> {
    operation: &'static str,
    data: PathLogData<'a>,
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
    let limit: u32 =
        value.parse().map_err(|_| Error::Validation { reason: LIMIT_NOT_A_NUMBER.to_owned() })?;
    let bound = git_engine::GraphPageLimits::default().max_page_nodes;
    if limit == 0 || limit > bound {
        return Err(Error::Validation { reason: format!("{LIMIT_OUT_OF_RANGE} (1..={bound})") });
    }
    Ok(limit)
}

pub fn parse_cursor(value: &str) -> Result<GraphCursor, Error> {
    let (snapshot_id, position) = value
        .split_once(CURSOR_SEPARATOR)
        .ok_or_else(|| Error::Validation { reason: MALFORMED_CURSOR.to_owned() })?;
    if snapshot_id.is_empty() || position.is_empty() {
        return Err(Error::Validation { reason: MALFORMED_CURSOR.to_owned() });
    }
    Ok(GraphCursor { snapshot_id: snapshot_id.to_owned(), position: position.to_owned() })
}

pub struct LogRequest {
    pub limit: Option<u32>,
    pub cursor: Option<GraphCursor>,
    pub graph: bool,
    pub filter: git_engine::LogFilter,
    pub oneline: bool,
    pub refs: Vec<String>,
    pub paths: Vec<String>,
}

pub async fn run(target: &Target, request: LogRequest) -> Result<Output, Failure> {
    let LogRequest { limit, cursor, graph, mut filter, oneline, refs, paths } = request;
    if !paths.is_empty() {
        if graph || filter.author.is_some() || filter.since.is_some() || filter.until.is_some() {
            filter.paths = paths
                .iter()
                .map(|path| target.repository_tree_path_argument(path))
                .collect::<Result<Vec<_>, _>>()?;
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
    let cursor_line = page.next_cursor.as_ref().map(cursor_line);
    let output = Output::new(COMMAND, &ReadResult::GraphPage(page), text)?;
    match cursor_line {
        Some(line) if oneline && !complete_history => Ok(output.with_stderr(line)),
        _ => Ok(output),
    }
}

async fn path_history(
    target: &Target,
    limit: Option<u32>,
    cursor: Option<GraphCursor>,
    oneline: bool,
    refs: Vec<String>,
    paths: Vec<String>,
) -> Result<Output, Failure> {
    let mut positive = Vec::new();
    let mut hidden = Vec::new();
    for reference in &refs {
        if let Some(reference) = reference.strip_prefix(HIDDEN_REF_PREFIX) {
            if reference.is_empty() {
                return Err(Error::Validation { reason: EMPTY_HIDDEN_REF.to_owned() }.into());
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
            let ReadResult::Branches(branches) = result else {
                return Err(result_mismatch(COMMAND));
            };
            positive.extend(branches.into_iter().map(|branch| branch.target_sha));
        }
    }
    let history =
        serde_json::to_vec(&(target.repository_path()?, &positive, &hidden)).map_err(|error| {
            Error::Validation { reason: format!("{PATH_CURSOR_SERIALIZATION_FAILED}: {error}") }
        })?;
    let selection = PathLogSelection {
        refs,
        paths: paths.clone(),
        history_digest: format!("{:x}", Sha256::digest(history)),
    };
    let offset = match cursor {
        Some(cursor) => {
            if cursor.snapshot_id != PATH_CURSOR_KIND {
                return Err(Error::GraphCursorRejected {
                    snapshot_id: cursor.snapshot_id,
                    detail: PATH_CURSOR_INVALID.to_owned(),
                }
                .into());
            }
            if cursor_hint(&cursor).len() > target.request_limit() {
                return Err(Error::Validation { reason: PATH_CURSOR_INPUT_BOUND.to_owned() }.into());
            }
            let (offset, encoded) =
                cursor.position.split_once(SELECTION_SEPARATOR).ok_or_else(|| {
                    Error::GraphCursorRejected {
                        snapshot_id: cursor.snapshot_id.clone(),
                        detail: PATH_CURSOR_MALFORMED.to_owned(),
                    }
                })?;
            let decoded =
                URL_SAFE_NO_PAD.decode(encoded).map_err(|_| Error::GraphCursorRejected {
                    snapshot_id: cursor.snapshot_id.clone(),
                    detail: PATH_CURSOR_MALFORMED.to_owned(),
                })?;
            let previous = serde_json::from_slice::<PathLogSelection>(&decoded).map_err(|_| {
                Error::GraphCursorRejected {
                    snapshot_id: cursor.snapshot_id.clone(),
                    detail: PATH_CURSOR_MALFORMED.to_owned(),
                }
            })?;
            if previous.refs != selection.refs || previous.paths != selection.paths {
                return Err(Error::GraphCursorRejected {
                    snapshot_id: cursor.snapshot_id,
                    detail: PATH_CURSOR_SELECTION_CHANGED.to_owned(),
                }
                .into());
            }
            if previous.history_digest != selection.history_digest {
                return Err(Error::GraphCursorRejected {
                    snapshot_id: cursor.snapshot_id,
                    detail: PATH_CURSOR_HISTORY_CHANGED.to_owned(),
                }
                .into());
            }
            offset.parse::<usize>().map_err(|_| Error::GraphCursorRejected {
                snapshot_id: PATH_CURSOR_KIND.to_owned(),
                detail: PATH_CURSOR_POSITION_INVALID.to_owned(),
            })?
        }
        None => 0,
    };
    let mut commits = HashMap::new();
    for revision in &positive {
        for path in &paths {
            let path = target.repository_tree_path_argument(path)?;
            let entries = path_history_entries(target, path, revision).await?;
            for entry in entries {
                commits.entry(entry.sha.clone()).or_insert(entry);
            }
        }
    }
    if commits.is_empty()
        && let (Some(revision), Some(path)) = (positive.first(), paths.first())
    {
        return Err(
            Error::RevisionFileNotFound { revision: revision.clone(), path: path.clone() }.into()
        );
    }
    let mut excluded = HashSet::new();
    for revision in &hidden {
        for path in &paths {
            let path = target.repository_tree_path_argument(path)?;
            let entries = path_history_entries(target, path, revision).await?;
            excluded.extend(entries.into_iter().map(|entry| entry.sha));
        }
    }
    let mut commits = commits
        .into_iter()
        .filter_map(|(sha, entry)| (!excluded.contains(&sha)).then_some(entry))
        .collect::<Vec<_>>();
    commits.sort_by(|left, right| {
        right.timestamp.cmp(&left.timestamp).then_with(|| left.sha.cmp(&right.sha))
    });
    if offset > commits.len() {
        return Err(Error::GraphCursorRejected {
            snapshot_id: PATH_CURSOR_KIND.to_owned(),
            detail: PATH_CURSOR_OUT_OF_RANGE.to_owned(),
        }
        .into());
    }
    let end = limit
        .map_or(commits.len(), |value| offset.saturating_add(value as usize).min(commits.len()));
    let page = commits[offset..end].to_vec();
    let next_cursor = (end < commits.len())
        .then(|| {
            let bytes = serde_json::to_vec(&selection).map_err(|error| Error::Validation {
                reason: format!("{PATH_CURSOR_SERIALIZATION_FAILED}: {error}"),
            })?;
            if bytes.len() > target.request_limit() {
                return Err(Error::Validation { reason: PATH_CURSOR_INPUT_BOUND.to_owned() }.into());
            }
            let position =
                format!("{}{}{}", end, SELECTION_SEPARATOR, URL_SAFE_NO_PAD.encode(bytes));
            let cursor = GraphCursor { snapshot_id: PATH_CURSOR_KIND.to_owned(), position };
            if cursor_hint(&cursor).len() > target.request_limit() {
                return Err(Error::Validation { reason: PATH_CURSOR_INPUT_BOUND.to_owned() }.into());
            }
            Ok::<_, Failure>(cursor)
        })
        .transpose()?;
    let mut text = String::new();
    for entry in &page {
        let sha = if oneline {
            entry.sha.chars().take(SEARCH_SHORT_SHA_CHARS).collect::<String>()
        } else {
            entry.sha.clone()
        };
        text.push_str(&views::sanitize(&sha));
        text.push(' ');
        text.push_str(&views::sanitize(&entry.summary));
        text.push('\n');
    }
    let cursor_line = next_cursor.as_ref().map(cursor_line);
    if !oneline && let Some(line) = cursor_line.as_deref() {
        text.push_str(line);
    }
    let output = Output::new(
        COMMAND,
        &PathLogPage {
            operation: PATH_HISTORY_OPERATION,
            data: PathLogData {
                request: PathLogRequest { refs: &selection.refs, paths: &selection.paths, limit },
                commits: &page,
                next_cursor,
            },
        },
        text,
    )?;
    match cursor_line {
        Some(line) if oneline => Ok(output.with_stderr(line)),
        _ => Ok(output),
    }
}

fn cursor_line(cursor: &GraphCursor) -> String {
    format!("{NEXT_PREFIX}{}\n", views::sanitize(&cursor_hint(cursor)))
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

async fn walk(
    target: &Target,
    options: WalkOptions,
    mut emit: impl FnMut(GraphPage, String) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let WalkOptions { limit, cursor, graph, filter, oneline, refs, render_text } = options;
    let complete_history = limit.is_none() && cursor.is_none();
    let limit = match limit {
        Some(limit) => limit,
        None => DEFAULT_LIMIT,
    };
    let (mut selection, cursor) = if let Some(cursor) = cursor {
        let (selection, cursor) = decode_selection(cursor, target.request_limit())?;
        if selection.refs_digest != refs_digest(&refs)? {
            return Err(Error::GraphCursorRejected {
                snapshot_id: cursor.snapshot_id.clone(),
                detail: "log selection changed".to_owned(),
            }
            .into());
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
        let ReadResult::LogPage { mut page, text: stock_text } = result else {
            return Err(result_mismatch(COMMAND));
        };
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
        let hint = if complete_history { None } else { page.next_cursor.as_ref().map(cursor_hint) };
        let mut text = String::new();
        if render_text {
            if graph || oneline {
                let stock_text = stock_text.as_deref().ok_or_else(|| result_mismatch(COMMAND))?;
                text.push_str(
                    &stock_text.split('\n').map(views::sanitize).collect::<Vec<_>>().join("\n"),
                );
                if !oneline && let Some(cursor) = hint.as_deref() {
                    text.push_str(NEXT_PREFIX);
                    text.push_str(&views::sanitize(cursor));
                    text.push('\n');
                }
            } else {
                let decorations = decorations.as_ref().ok_or_else(|| result_mismatch(COMMAND))?;
                text.push_str(&views::log(&page, decorations, hint.as_deref()));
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
        return Err(
            Error::Validation { reason: "log request exceeds the input bound".to_owned() }.into()
        );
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
            let bytes = serde_json::to_vec(request).map_err(|error| Error::Validation {
                reason: format!("log request serialization failed: {error}"),
            })?;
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
    let available = bound.checked_sub(bytes).ok_or_else(|| Error::Validation {
        reason: "log request exceeds the input bound".to_owned(),
    })?;
    Ok(available.min(git_engine::MAX_STREAMED_LOG_CURSOR_BYTES))
}

fn append_truncation(text: &mut String, reason: GraphTruncation) {
    text.push_str(TRUNCATED_PREFIX);
    text.push_str(match reason {
        GraphTruncation::NodeBudgetExhausted => "node budget exhausted",
        GraphTruncation::ResponseSizeBudgetExhausted => "response size budget exhausted",
    });
    text.push('\n');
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
        return Err(
            Error::Validation { reason: "log cursor exceeds the input bound".to_owned() }.into()
        );
    }
    Ok(encoded)
}

fn decode_selection(
    cursor: GraphCursor,
    bound: usize,
) -> Result<(LogSelection, GraphCursor), Failure> {
    if cursor_hint(&cursor).len() > bound {
        return Err(Error::GraphCursorRejected {
            snapshot_id: cursor.snapshot_id,
            detail: "log selection exceeds the input bound".to_owned(),
        }
        .into());
    }
    let (position, refs_digest) =
        cursor.position.rsplit_once(SELECTION_SEPARATOR).ok_or_else(|| {
            Error::GraphCursorRejected {
                snapshot_id: cursor.snapshot_id.clone(),
                detail: "malformed log selection".to_owned(),
            }
        })?;
    let malformed = || Error::GraphCursorRejected {
        snapshot_id: cursor.snapshot_id.clone(),
        detail: "malformed log selection".to_owned(),
    };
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
    let bytes = serde_json::to_vec(refs).map_err(|error| Error::Validation {
        reason: format!("log selection serialization failed: {error}"),
    })?;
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
            Some(_) => return Err(Error::Validation { reason: EMPTY_HIDDEN_REF.to_owned() }.into()),
            None => positive.push(resolve_revision(target, COMMAND, reference).await?),
        }
    }
    if positive.is_empty() && hidden.is_empty() {
        let head = resolve_revision(target, COMMAND, "HEAD").await?;
        return Ok((None, vec![head]));
    }
    Ok((Some(GraphSeedFilter { hidden_refs: hidden, solo_ref: None }), positive))
}

async fn decorations(target: &Target) -> Result<HashMap<String, Vec<String>>, Failure> {
    let result = target.read(ReadOperation::BranchRefs {}).await?;
    let ReadResult::Branches(branches) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    let mut ordered: Vec<&BranchRef> = branches.iter().collect();
    ordered.sort_by(|left, right| {
        (kind_rank(left.kind), &left.name).cmp(&(kind_rank(right.kind), &right.name))
    });
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for branch in ordered {
        map.entry(branch.target_sha.clone()).or_default().push(label(branch));
    }
    Ok(map)
}

fn kind_rank(kind: RefKind) -> u8 {
    match kind {
        RefKind::LocalBranch => 0,
        RefKind::RemoteBranch => 1,
        RefKind::Tag => 2,
    }
}

fn label(branch: &BranchRef) -> String {
    match branch.kind {
        RefKind::Tag => format!("tag: {}", branch.name),
        RefKind::LocalBranch if branch.is_head => format!("HEAD -> {}", branch.name),
        RefKind::LocalBranch | RefKind::RemoteBranch => branch.name.clone(),
    }
}

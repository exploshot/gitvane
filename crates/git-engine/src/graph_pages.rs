use std::collections::{
    hash_map::{self, RandomState},
    BTreeMap, HashMap, HashSet,
};
use std::fs::File;
use std::hash::BuildHasher;
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use git2::{Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    CommitNode, GraphCursor, GraphLayoutRow, GraphPage, GraphPageRequest, GraphSeedFilter,
    GraphTruncation,
};

use crate::commit_graph::{
    capture_commit_graph_refs_for_log, commit_node, order_commit_window, CommitFrontier,
};
use crate::repository::{git_err, open_repository};
use crate::{capture_commit_graph_refs_filtered, CommitGraphRefSnapshot};

const MAX_NODES: usize = 200_000;
const MAX_SESSION_BYTES: usize = 128 * 1024 * 1024;
const MAX_STORE_BYTES: usize = 256 * 1024 * 1024;
const MAX_SESSIONS: usize = 4;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const REMOTE_RESPONSE_ENVELOPE_BYTES: usize = 1024 * 1024;
const MAX_JSON_BYTES_PER_TEXT_BYTE: usize = 6;
const MAX_RENDERED_LOG_BYTES: usize = (shared_types::remote_protocol::MAX_RESPONSE_BYTES
    - MAX_RESPONSE_BYTES
    - REMOTE_RESPONSE_ENVELOPE_BYTES)
    / MAX_JSON_BYTES_PER_TEXT_BYTE;
const MAX_GIT_LOG_ERROR_BYTES: u64 = 64 * 1024;
const MAX_PAGE_NODES: u32 = 5_000;
const MAX_SEED_TIPS: usize = 10_000;
const MAX_REVISION_BYTES: usize = 4096;
const RESPONSE_ENVELOPE_BYTES: usize = 1024;
const MAX_AGE: Duration = Duration::from_secs(600);
const CHECKPOINT_INTERVAL: usize = 256;
const TOKEN_PART_LENGTH: usize = 16;
const SNAPSHOT_TOKEN_LENGTH: usize = TOKEN_PART_LENGTH * 2;
const CURSOR_SEPARATOR: char = '-';
const PAGE_OPERATION: &str = "commit_graph_page";
const PORTABLE_CURSOR_VERSION: &[u8] = b"gv-log-v3";
const STREAMED_LOG_CURSOR_VERSION: &[u8] = b"gv-log-v8";
const MAX_FRONTIER_COMMITS: usize = MAX_SEED_TIPS;
const STREAMED_CURSOR_FIELDS: usize = 3;
const STREAMED_CURSOR_KEY_BYTES: usize = 32;
const STREAMED_CURSOR_MAC_BYTES: usize = 16;
const SHA256_BLOCK_BYTES: usize = 64;
const HMAC_INNER_PAD: u8 = 0x36;
const HMAC_OUTER_PAD: u8 = 0x5c;
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;
const STREAMED_CURSOR_KEY_FILE: &str = "gitvane-log-cursor-key";
const MIN_ABBREVIATED_OID_LENGTH: usize = 4;
const GRAPH_RAIL_CHARACTERS: &str = " |/\\_-.*";
const GRAPH_COMMIT_MARK: char = '*';
const MEDIUM_COMMIT_PREFIX: &str = "commit ";
const GRAPH_BODY_INDENT: &str = "    ";
const TOPO_ORDER_OPTION: &str = "--topo-order";
const NO_WALK_OPTION: &str = "--no-walk=unsorted";
const WALK_RECORD_FORMAT: &str = "--format=%H %ct %P";
const WALK_RECORD_SEPARATOR: char = ' ';
const LINE_TERMINATOR: u8 = b'\n';
const GIT_LOG_OPERATION: &str = "filter_log";
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogFilter {
    pub author: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamedLogPosition {
    index: usize,
    lanes: Vec<Option<String>>,
    frontier: Option<WalkFrontier>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WalkFrontier {
    queue: Vec<String>,
    seen: Vec<String>,
    watermark: i64,
}

pub struct LogPageSelection<'a> {
    pub positive_refs: &'a [String],
    pub filter: &'a LogFilter,
    pub graph: bool,
}

pub struct StockLogOptions<'a> {
    pub graph: bool,
    pub oneline: bool,
    pub skip: usize,
    pub commits: &'a [String],
}

struct LogWalk<'a> {
    repo: &'a Repository,
    starts: &'a [String],
    hidden: &'a [String],
    filter: &'a LogFilter,
    graph: bool,
}

struct StreamedPageBody {
    nodes: Vec<CommitNode>,
    layout: Vec<GraphLayoutRow>,
    lanes: Vec<Option<String>>,
    opening_rails: Vec<Option<usize>>,
    truncated: bool,
    has_more: bool,
    frontier: Option<WalkFrontier>,
}

struct CaptureSelection<'a> {
    seed_filter: Option<&'a GraphSeedFilter>,
    positive_refs: &'a [String],
    pinned_sha: Option<&'a str>,
    log_exclusions: bool,
    log_graph: bool,
    log_filter: &'a LogFilter,
}

#[derive(Debug, Clone)]
pub struct GraphPageLimits {
    pub max_nodes: usize,
    pub max_session_bytes: usize,
    pub max_store_bytes: usize,
    pub max_sessions: usize,
    pub max_response_bytes: usize,
    pub max_page_nodes: u32,
    pub max_age: Duration,
}

impl Default for GraphPageLimits {
    fn default() -> Self {
        Self {
            max_nodes: MAX_NODES,
            max_session_bytes: MAX_SESSION_BYTES,
            max_store_bytes: MAX_STORE_BYTES,
            max_sessions: MAX_SESSIONS,
            max_response_bytes: MAX_RESPONSE_BYTES,
            max_page_nodes: MAX_PAGE_NODES,
            max_age: MAX_AGE,
        }
    }
}

impl GraphPageLimits {
    fn validate(&self) -> Result<(), Error> {
        if self.max_nodes == 0
            || self.max_nodes > MAX_NODES
            || self.max_session_bytes == 0
            || self.max_session_bytes > MAX_SESSION_BYTES
            || self.max_store_bytes < self.max_session_bytes
            || self.max_store_bytes > MAX_STORE_BYTES
            || self.max_sessions == 0
            || self.max_sessions > MAX_SESSIONS
            || self.max_response_bytes <= RESPONSE_ENVELOPE_BYTES
            || self.max_response_bytes > MAX_RESPONSE_BYTES
            || self.max_page_nodes == 0
            || self.max_page_nodes > MAX_PAGE_NODES
            || self.max_age > MAX_AGE
        {
            return Err(invalid("invalid graph page limits"));
        }
        Ok(())
    }
}

pub struct GraphPageSession {
    snapshot: CommitGraphRefSnapshot,
    filter: Option<GraphSeedFilter>,
    positive_refs: Vec<String>,
    log_exclusions: bool,
    log_graph: bool,
    log_filter: LogFilter,
    pinned_sha: Option<String>,
    nodes: Vec<CommitNode>,
    node_bytes: Vec<usize>,
    layout: Vec<GraphLayoutRow>,
    layout_bytes: Vec<usize>,
    resident_bytes: usize,
    truncation: Option<GraphTruncation>,
    limits: GraphPageLimits,
}

impl GraphPageSession {
    pub fn capture_for_page<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        page_limit: u32,
        seed_filter: Option<&GraphSeedFilter>,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        Self::capture_for_page_pinned(repo_path, limits, page_limit, seed_filter, None, checkpoint)
    }

    pub fn capture_for_page_pinned<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        page_limit: u32,
        seed_filter: Option<&GraphSeedFilter>,
        pinned_sha: Option<&str>,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        if page_limit == 0 || page_limit > limits.max_page_nodes {
            return Err(invalid("graph page limit is outside the allowed range"));
        }
        Self::capture_filtered_pinned(
            repo_path,
            limits,
            CaptureSelection {
                seed_filter,
                positive_refs: &[],
                pinned_sha,
                log_exclusions: false,
                log_graph: false,
                log_filter: &LogFilter::default(),
            },
            checkpoint,
        )
    }

    pub fn capture_for_log<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        page_limit: u32,
        seed_filter: Option<&GraphSeedFilter>,
        selection: LogPageSelection<'_>,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        if page_limit == 0 || page_limit > limits.max_page_nodes {
            return Err(invalid("graph page limit is outside the allowed range"));
        }
        if seed_filter.is_some_and(|filter| filter.solo_ref.is_some()) {
            return Err(invalid("log page does not accept a solo graph seed"));
        }
        Self::capture_filtered_pinned(
            repo_path,
            limits,
            CaptureSelection {
                seed_filter,
                positive_refs: selection.positive_refs,
                pinned_sha: None,
                log_exclusions: true,
                log_graph: selection.graph,
                log_filter: selection.filter,
            },
            checkpoint,
        )
    }

    pub fn capture<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        Self::capture_filtered(repo_path, limits, None, checkpoint)
    }

    pub fn capture_filtered<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        seed_filter: Option<&GraphSeedFilter>,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        Self::capture_filtered_pinned(
            repo_path,
            limits,
            CaptureSelection {
                seed_filter,
                positive_refs: &[],
                pinned_sha: None,
                log_exclusions: false,
                log_graph: false,
                log_filter: &LogFilter::default(),
            },
            checkpoint,
        )
    }

    fn capture_filtered_pinned<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        selection: CaptureSelection<'_>,
        mut checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let CaptureSelection {
            seed_filter,
            positive_refs,
            pinned_sha,
            log_exclusions,
            log_graph,
            log_filter,
        } = selection;
        limits.validate()?;
        if let Some(sha) = pinned_sha {
            Oid::from_str(sha).map_err(|_| invalid("pinned commit is not an object id"))?;
        }
        checkpoint()?;
        let snapshot = if log_exclusions {
            capture_commit_graph_refs_for_log(
                repo_path,
                positive_refs,
                seed_filter.is_some_and(|filter| !filter.hidden_refs.is_empty()),
            )?
        } else {
            capture_commit_graph_refs_filtered(repo_path, seed_filter)?
        };
        if snapshot.tips().len() > MAX_SEED_TIPS {
            return Err(invalid("repository exceeds the graph reference budget"));
        }
        let repo = open_repository(snapshot.repository_id())?;
        if log_exclusions {
            validate_log_hidden_refs(seed_filter)?;
        }
        let log_order = if log_exclusions {
            Some(log_commit_order(&repo, positive_refs, seed_filter, log_filter, log_graph)?)
        } else {
            None
        };
        let odb = repo.odb().map_err(|error| git_err(PAGE_OPERATION, error))?;
        let mut frontier = if log_exclusions {
            None
        } else {
            Some(CommitFrontier::seeded(&repo, &snapshot, &HashMap::new())?)
        };
        let mut log_oids = log_order.into_iter().flatten();
        let mut nodes = Vec::new();
        let mut resident_bytes = snapshot.repository_id().len();
        for tip in snapshot.tips() {
            resident_bytes += tip.name().len()
                + tip.target_oid().len()
                + std::mem::size_of::<crate::CommitGraphSeedTip>();
        }
        if resident_bytes > limits.max_session_bytes {
            return Err(invalid("graph references exceed the session byte budget"));
        }
        let mut truncation = None;
        let mut visited: usize = 0;
        while let Some(oid) = match &mut frontier {
            Some(frontier) => frontier.pop(),
            None => log_oids.next(),
        } {
            if visited.is_multiple_of(CHECKPOINT_INTERVAL) {
                checkpoint()?;
            }
            if visited == limits.max_nodes {
                truncation = Some(GraphTruncation::NodeBudgetExhausted);
                break;
            }
            visited += 1;
            let (object_bytes, _) =
                odb.read_header(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
            if object_bytes > limits.max_response_bytes - RESPONSE_ENVELOPE_BYTES {
                truncation = Some(GraphTruncation::ResponseSizeBudgetExhausted);
                break;
            }
            let node = commit_node(&repo, oid)?;
            let wire_bytes = encoded_size(&node)?;
            if wire_bytes > limits.max_response_bytes - RESPONSE_ENVELOPE_BYTES {
                truncation = Some(GraphTruncation::ResponseSizeBudgetExhausted);
                break;
            }
            let retained_bytes = wire_bytes
                + std::mem::size_of::<CommitNode>()
                + node.parents.len() * std::mem::size_of::<String>()
                + std::mem::size_of::<usize>();
            if retained_bytes > limits.max_session_bytes - resident_bytes {
                truncation = Some(GraphTruncation::ResponseSizeBudgetExhausted);
                break;
            }
            resident_bytes += retained_bytes;
            if let Some(frontier) = &mut frontier {
                frontier.offer_parents(&repo, &node, &HashMap::new())?;
            }
            nodes.push(node);
        }
        checkpoint()?;
        let mut nodes = if log_exclusions { nodes } else { order_commit_window(nodes)? };
        checkpoint()?;
        let mut layout = crate::layout_commits(&nodes, pinned_sha);
        let mut layout_bytes = layout.iter().map(encoded_size).collect::<Result<Vec<_>, _>>()?;
        while resident_bytes + layout_bytes.iter().sum::<usize>() > limits.max_session_bytes {
            let excess =
                resident_bytes + layout_bytes.iter().sum::<usize>() - limits.max_session_bytes;
            let average = (resident_bytes + layout_bytes.iter().sum::<usize>()) / nodes.len();
            let remove = (excess / average).max(1).min(nodes.len());
            let keep = nodes.len() - remove;
            for removed in nodes.drain(keep..) {
                resident_bytes -= encoded_size(&removed)?
                    + std::mem::size_of::<CommitNode>()
                    + removed.parents.len() * std::mem::size_of::<String>()
                    + std::mem::size_of::<usize>();
            }
            truncation = Some(GraphTruncation::ResponseSizeBudgetExhausted);
            layout = crate::layout_commits(&nodes, pinned_sha);
            layout_bytes = layout.iter().map(encoded_size).collect::<Result<Vec<_>, _>>()?;
        }
        resident_bytes += layout_bytes.iter().sum::<usize>();
        let node_bytes = nodes.iter().map(encoded_size).collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            snapshot,
            filter: seed_filter.cloned(),
            positive_refs: positive_refs.to_vec(),
            log_exclusions,
            log_graph,
            log_filter: log_filter.clone(),
            pinned_sha: pinned_sha.map(str::to_owned),
            nodes,
            node_bytes,
            layout,
            layout_bytes,
            resident_bytes,
            truncation,
            limits,
        })
    }

    pub fn snapshot(&self) -> &CommitGraphRefSnapshot {
        &self.snapshot
    }
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

fn log_commit_order(
    repo: &Repository,
    positive_refs: &[String],
    seed_filter: Option<&GraphSeedFilter>,
    filter: &LogFilter,
    graph: bool,
) -> Result<Vec<Oid>, Error> {
    let hidden = seed_filter.map_or(&[][..], |seed| seed.hidden_refs.as_slice());
    log_commit_order_window(repo, positive_refs, hidden, filter, graph, 0, MAX_NODES + 1)
}

fn log_commit_order_window(
    repo: &Repository,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    graph: bool,
    skip: usize,
    count: usize,
) -> Result<Vec<Oid>, Error> {
    let mut options =
        vec!["--format=%H".to_owned(), format!("--skip={skip}"), format!("--max-count={count}")];
    if graph {
        options.push(TOPO_ORDER_OPTION.to_owned());
    }
    let mut command = git_log_command(repo, &options, positive_refs, hidden_refs, filter)?;
    if positive_refs.is_empty() && !hidden_refs.is_empty() {
        return Ok(Vec::new());
    }
    let output = command.output().map_err(git_log_failure)?;
    if !output.status.success() {
        return Err(git_log_rejected(&output.stderr));
    }
    let text = String::from_utf8(output.stdout).map_err(git_log_failure)?;
    text.lines().map(|line| Oid::from_str(line).map_err(git_log_failure)).collect()
}

fn git_log_command(
    repo: &Repository,
    options: &[String],
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
) -> Result<Command, Error> {
    for value in [&filter.author, &filter.since, &filter.until].into_iter().flatten() {
        if value.is_empty() || value.len() > MAX_REVISION_BYTES || value.contains('\0') {
            return Err(invalid("log filter is empty or exceeds the input bound"));
        }
    }
    let mut command = Command::new("git");
    crate::git_environment::scrub_repository_location_for_read(&mut command, repo)?;
    command.arg("log").arg("--no-color").args(options);
    if let Some(author) = &filter.author {
        command.arg(format!("--author={author}"));
    }
    if let Some(since) = &filter.since {
        command.arg(format!("--since={since}"));
    }
    if let Some(until) = &filter.until {
        command.arg(format!("--until={until}"));
    }
    command.args(positive_refs);
    command.args(hidden_refs.iter().map(|reference| format!("^{reference}")));
    Ok(command)
}

fn git_log_failure(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: GIT_LOG_OPERATION, detail: error.to_string() }
}

fn git_log_rejected(stderr: &[u8]) -> Error {
    Error::Validation { reason: String::from_utf8_lossy(stderr).trim().to_owned() }
}

pub fn render_stock_log(
    repo_path: &str,
    options: StockLogOptions<'_>,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
) -> Result<String, Error> {
    let StockLogOptions { graph, oneline, skip: start, commits } = options;
    if commits.is_empty() {
        return Ok(String::new());
    }
    if !(graph || oneline)
        || commits.len() > MAX_PAGE_NODES as usize
        || positive_refs
            .iter()
            .chain(hidden_refs)
            .chain(commits)
            .any(|reference| !crate::validation::is_canonical_oid(reference))
    {
        return Err(invalid("invalid log rendering selection"));
    }
    let end = start.checked_add(commits.len()).ok_or_else(|| invalid("log rendering overflow"))?;
    let repo = open_repository(repo_path)?;
    let mut options = vec!["--no-decorate".to_owned()];
    if oneline {
        options.push("--oneline".to_owned());
    }
    if !graph {
        options.push(NO_WALK_OPTION.to_owned());
        let command = git_log_command(&repo, &options, commits, &[], &LogFilter::default())?;
        return render_log_slice(command, commits, 0, graph, oneline);
    }
    let window = end.checked_add(1).ok_or_else(|| invalid("log rendering overflow"))?;
    options.extend([
        "--graph".to_owned(),
        TOPO_ORDER_OPTION.to_owned(),
        format!("--max-count={window}"),
    ]);
    let command = git_log_command(&repo, &options, positive_refs, hidden_refs, filter)?;
    render_log_slice(command, commits, start, graph, oneline)
}

fn render_log_slice(
    command: Command,
    commits: &[String],
    start: usize,
    graph: bool,
    oneline: bool,
) -> Result<String, Error> {
    let mut stream = GitLogStream::spawn(command)?;
    match copy_log_slice(&mut stream, commits, start, graph, oneline) {
        Ok(LogSlice::Boundary(text)) => {
            stream.stop()?;
            Ok(text)
        }
        Ok(LogSlice::Exhausted { text, complete }) => {
            stream.finish()?;
            if complete {
                Ok(text)
            } else {
                Err(invalid("log rendering omits a selected commit"))
            }
        }
        Err(error) => {
            stream.stop()?;
            Err(error)
        }
    }
}

enum LogSlice {
    Boundary(String),
    Exhausted { text: String, complete: bool },
}

fn copy_log_slice(
    stream: &mut GitLogStream,
    commits: &[String],
    start: usize,
    graph: bool,
    oneline: bool,
) -> Result<LogSlice, Error> {
    let mut buffer = Vec::new();
    let mut text = String::new();
    let mut matched = 0;
    let mut copying = start == 0;
    while stream.read_line(&mut buffer)? {
        let line = std::str::from_utf8(&buffer).map_err(git_log_failure)?;
        if let Some(token) = log_commit_token(line, graph, oneline) {
            let Some(row) = matched.checked_sub(start) else {
                matched += 1;
                continue;
            };
            let Some(commit) = commits.get(row) else {
                return Ok(LogSlice::Boundary(text));
            };
            if !commit_token_matches(token, commit, oneline) {
                return Err(invalid("log rendering diverges from the page commits"));
            }
            copying = true;
            matched += 1;
        }
        if copying {
            if text.len() + buffer.len() > MAX_RENDERED_LOG_BYTES {
                return Err(invalid("rendered log exceeds the remote response budget"));
            }
            text.push_str(line);
        }
    }
    let complete = matched.checked_sub(start) == Some(commits.len());
    Ok(LogSlice::Exhausted { text, complete })
}

fn log_commit_token(line: &str, graph: bool, oneline: bool) -> Option<&str> {
    let content = if graph {
        let (rails, marked) = line.split_once(GRAPH_COMMIT_MARK)?;
        if rails.contains(GRAPH_BODY_INDENT)
            || !rails.chars().all(|character| GRAPH_RAIL_CHARACTERS.contains(character))
        {
            return None;
        }
        let content =
            marked.trim_start_matches(|character| GRAPH_RAIL_CHARACTERS.contains(character));
        if !marked.strip_suffix(content).is_some_and(|rails| rails.ends_with(' ')) {
            return None;
        }
        content
    } else {
        line
    };
    let content = if oneline { content } else { content.strip_prefix(MEDIUM_COMMIT_PREFIX)? };
    let token = content.split_whitespace().next()?;
    let valid = if oneline {
        token.len() >= MIN_ABBREVIATED_OID_LENGTH
            && token.bytes().all(|byte| byte.is_ascii_hexdigit())
    } else {
        crate::validation::is_canonical_oid(token)
    };
    valid.then_some(token)
}

fn commit_token_matches(token: &str, commit: &str, oneline: bool) -> bool {
    if oneline {
        commit.starts_with(token)
    } else {
        token == commit
    }
}

struct GitLogStream {
    child: Child,
    reader: BufReader<ChildStdout>,
    stderr: File,
}

impl GitLogStream {
    fn spawn(mut command: Command) -> Result<Self, Error> {
        let stderr = tempfile::tempfile().map_err(git_log_failure)?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(stderr.try_clone().map_err(git_log_failure)?)
            .spawn()
            .map_err(git_log_failure)?;
        let Some(stdout) = child.stdout.take() else {
            stop_git_log(&mut child)?;
            return Err(invalid("log rendering has no output"));
        };
        Ok(Self { child, reader: BufReader::new(stdout), stderr })
    }

    fn read_line(&mut self, buffer: &mut Vec<u8>) -> Result<bool, Error> {
        buffer.clear();
        let read = self
            .reader
            .by_ref()
            .take((MAX_RENDERED_LOG_BYTES + 1) as u64)
            .read_until(LINE_TERMINATOR, buffer)
            .map_err(git_log_failure)?;
        if buffer.len() > MAX_RENDERED_LOG_BYTES {
            return Err(invalid("rendered log exceeds the remote response budget"));
        }
        Ok(read > 0)
    }

    fn stop(&mut self) -> Result<(), Error> {
        stop_git_log(&mut self.child)
    }

    fn finish(&mut self) -> Result<(), Error> {
        let status = self.child.wait().map_err(git_log_failure)?;
        if status.success() {
            return Ok(());
        }
        self.stderr.rewind().map_err(git_log_failure)?;
        let mut detail = Vec::new();
        self.stderr
            .by_ref()
            .take(MAX_GIT_LOG_ERROR_BYTES)
            .read_to_end(&mut detail)
            .map_err(git_log_failure)?;
        Err(git_log_rejected(&detail))
    }
}

fn stop_git_log(child: &mut Child) -> Result<(), Error> {
    match child.kill() {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {}
        Err(error) => return Err(git_log_failure(error)),
    }
    child.wait().map_err(git_log_failure)?;
    Ok(())
}

struct WalkOrigin<'a> {
    begin: &'a [String],
    seen: &'a [String],
    watermark: Option<i64>,
    resuming: bool,
}

enum WalkAdvance {
    Diverged,
    Reached(Option<WalkFrontier>),
}

#[derive(Default)]
struct WalkQueue {
    order: BTreeMap<u64, Oid>,
    slots: HashMap<Oid, u64>,
    next: u64,
}

impl WalkQueue {
    fn push(&mut self, oid: Oid) {
        if let hash_map::Entry::Vacant(slot) = self.slots.entry(oid) {
            slot.insert(self.next);
            self.order.insert(self.next, oid);
            self.next += 1;
        }
    }

    fn remove(&mut self, oid: &Oid) -> bool {
        self.slots.remove(oid).is_some_and(|slot| self.order.remove(&slot).is_some())
    }

    fn len(&self) -> usize {
        self.order.len()
    }

    fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    fn oids(&self) -> Vec<String> {
        self.order.values().map(Oid::to_string).collect()
    }
}

struct WalkState {
    topo: bool,
    resuming: bool,
    watermark: Option<i64>,
    previous_seen: HashSet<Oid>,
    queue: WalkQueue,
    known: HashSet<Oid>,
    consistent: bool,
    latest: Option<i64>,
    group_time: Option<i64>,
    group: HashSet<Oid>,
}

impl WalkState {
    fn new(origin: &WalkOrigin<'_>, topo: bool) -> Result<Self, Error> {
        let previous_seen = origin
            .seen
            .iter()
            .map(|oid| crate::validation::validated_oid(oid))
            .collect::<Result<HashSet<_>, _>>()?;
        let mut queue = WalkQueue::default();
        let mut known = previous_seen.clone();
        for start in origin.begin {
            let oid = crate::validation::validated_oid(start)?;
            queue.push(oid);
            known.insert(oid);
        }
        Ok(Self {
            topo,
            resuming: origin.resuming,
            watermark: origin.watermark,
            previous_seen,
            queue,
            known,
            consistent: true,
            latest: origin.watermark,
            group_time: None,
            group: HashSet::new(),
        })
    }

    fn visit(&mut self, oid: Oid, time: i64, parents: &[Oid]) {
        if !self.queue.remove(&oid) {
            self.consistent = false;
        }
        if !self.topo {
            if self.latest.is_some_and(|latest| time > latest) {
                self.consistent = false;
            }
            self.latest = Some(time);
        }
        if self.group_time != Some(time) {
            self.group_time = Some(time);
            self.group.clear();
        }
        self.group.insert(oid);
        for parent in parents {
            if self.group.contains(parent) || self.previous_seen.contains(parent) {
                self.consistent = false;
            }
            if !self.known.contains(parent) && !self.group.contains(parent) {
                self.queue.push(*parent);
                self.known.insert(*parent);
            }
        }
    }

    fn frontier(&self, time: i64) -> Option<WalkFrontier> {
        let mut seen = Vec::new();
        if !self.topo {
            seen.extend(self.group.iter().map(Oid::to_string));
            if self.watermark == Some(time) {
                seen.extend(self.previous_seen.iter().map(Oid::to_string));
            }
            seen.sort_unstable();
        }
        let resumable = self.consistent
            && !self.queue.is_empty()
            && self.queue.len() + seen.len() <= MAX_FRONTIER_COMMITS;
        resumable.then(|| WalkFrontier { queue: self.queue.oids(), seen, watermark: time })
    }

    fn consume<F>(
        &mut self,
        stream: &mut GitLogStream,
        last: Oid,
        peek: Option<Oid>,
        strict_next: bool,
        checkpoint: &mut F,
    ) -> Result<Option<WalkAdvance>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let mut buffer = Vec::new();
        let mut records = 0usize;
        let mut snapshot = None;
        while stream.read_line(&mut buffer)? {
            if records.is_multiple_of(CHECKPOINT_INTERVAL) {
                checkpoint()?;
            }
            records += 1;
            let (oid, time, parents) = parse_walk_record(&buffer)?;
            if self.previous_seen.contains(&oid) {
                continue;
            }
            self.visit(oid, time, &parents);
            if !self.consistent && self.resuming {
                return Ok(Some(WalkAdvance::Diverged));
            }
            if snapshot.is_none() {
                if oid == last {
                    let frontier = self.frontier(time);
                    if peek.is_none() {
                        return Ok(Some(WalkAdvance::Reached(frontier)));
                    }
                    snapshot = Some(frontier);
                }
            } else if Some(oid) == peek {
                return Ok(Some(WalkAdvance::Reached(snapshot.take().flatten())));
            } else if strict_next {
                return Ok(Some(WalkAdvance::Diverged));
            }
        }
        Ok(None)
    }
}

fn parse_walk_record(buffer: &[u8]) -> Result<(Oid, i64, Vec<Oid>), Error> {
    let line = std::str::from_utf8(buffer).map_err(git_log_failure)?;
    let mut fields =
        line.trim_end_matches(char::from(LINE_TERMINATOR)).split(WALK_RECORD_SEPARATOR);
    let oid = crate::validation::validated_oid(
        fields.next().ok_or_else(|| invalid("log walk record has no commit"))?,
    )?;
    let time = fields
        .next()
        .ok_or_else(|| invalid("log walk record has no commit time"))?
        .parse::<i64>()
        .map_err(git_log_failure)?;
    let parents = fields
        .filter(|field| !field.is_empty())
        .map(crate::validation::validated_oid)
        .collect::<Result<Vec<_>, _>>()?;
    Ok((oid, time, parents))
}

fn advance_log_walk<F>(
    walk: &LogWalk<'_>,
    origin: &WalkOrigin<'_>,
    last: Oid,
    peek: Option<Oid>,
    checkpoint: &mut F,
) -> Result<WalkAdvance, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut state = WalkState::new(origin, walk.graph)?;
    let mut options = vec![WALK_RECORD_FORMAT.to_owned()];
    if walk.graph {
        options.push(TOPO_ORDER_OPTION.to_owned());
    }
    let walk_filter = LogFilter { since: walk.filter.since.clone(), ..LogFilter::default() };
    let command = git_log_command(walk.repo, &options, origin.begin, walk.hidden, &walk_filter)?;
    let mut stream = GitLogStream::spawn(command)?;
    let strict_next = walk.filter.author.is_none() && walk.filter.until.is_none();
    match state.consume(&mut stream, last, peek, strict_next, checkpoint) {
        Ok(Some(advance)) => {
            stream.stop()?;
            Ok(advance)
        }
        Ok(None) => {
            stream.finish()?;
            if origin.resuming {
                Ok(WalkAdvance::Diverged)
            } else {
                Err(invalid("log walk omits a selected commit"))
            }
        }
        Err(error) => {
            stream.stop()?;
            Err(error)
        }
    }
}

fn validate_log_hidden_refs(seed_filter: Option<&GraphSeedFilter>) -> Result<(), Error> {
    let Some(filter) = seed_filter else {
        return Ok(());
    };
    if filter.hidden_refs.len() > MAX_SEED_TIPS {
        return Err(invalid("hidden references exceed the graph reference budget"));
    }
    for reference in &filter.hidden_refs {
        if reference.len() > MAX_REVISION_BYTES {
            return Err(invalid("hidden reference exceeds the graph reference budget"));
        }
        if reference.starts_with("refs/") {
            if !git2::Reference::is_valid_name(reference) {
                return Err(invalid("invalid hidden reference"));
            }
        } else {
            Oid::from_str(reference).map_err(|_| invalid("invalid hidden commit"))?;
        }
    }
    Ok(())
}

struct RetainedSession {
    session: GraphPageSession,
    inserted: Instant,
    secret: RandomState,
    portable_key: Option<[u8; STREAMED_CURSOR_KEY_BYTES]>,
}

pub struct GraphPageStore {
    sessions: HashMap<String, RetainedSession>,
    limits: GraphPageLimits,
    portable: bool,
}

impl GraphPageStore {
    pub fn new(limits: GraphPageLimits) -> Result<Self, Error> {
        limits.validate()?;
        Ok(Self { sessions: HashMap::new(), limits, portable: false })
    }

    pub fn new_portable(limits: GraphPageLimits) -> Result<Self, Error> {
        limits.validate()?;
        Ok(Self { sessions: HashMap::new(), limits, portable: true })
    }

    pub fn is_portable(&self) -> bool {
        self.portable
    }

    pub fn streamed_log_page<F>(
        &self,
        repo_path: &str,
        request: &GraphPageRequest,
        positive_refs: &[String],
        filter: &LogFilter,
        graph: bool,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        if !self.portable {
            return Err(invalid("streamed log requires portable cursors"));
        }
        self.validate_limit(request.limit)?;
        if request.pinned_sha.is_some()
            || request.seed_filter.as_ref().is_some_and(|seed| seed.solo_ref.is_some())
        {
            return Err(invalid("invalid log page selection"));
        }
        validate_log_hidden_refs(request.seed_filter.as_ref())?;
        checkpoint()?;
        let snapshot = capture_commit_graph_refs_for_log(
            repo_path,
            positive_refs,
            request.seed_filter.as_ref().is_some_and(|seed| !seed.hidden_refs.is_empty()),
        )?;
        if snapshot.tips().len() > MAX_SEED_TIPS {
            return Err(invalid("repository exceeds the graph reference budget"));
        }
        let id = streamed_log_snapshot_id(
            &snapshot,
            request.seed_filter.as_ref(),
            positive_refs,
            filter,
            graph,
        )?;
        let repo = open_repository(snapshot.repository_id())?;
        let cursor_key = streamed_cursor_key(&repo)?;
        let position = if let Some(cursor) = &request.cursor {
            if cursor.snapshot_id != id {
                return Err(rejected(cursor, "repository history or log selection changed"));
            }
            decode_streamed_position(cursor, &id, &cursor_key)?
        } else {
            StreamedLogPosition { index: 0, lanes: Vec::new(), frontier: None }
        };
        let hidden =
            request.seed_filter.as_ref().map_or(&[][..], |seed| seed.hidden_refs.as_slice());
        let tips =
            snapshot.tips().iter().map(|tip| tip.target_oid().to_owned()).collect::<Vec<_>>();
        let starts = if positive_refs.is_empty() { tips.as_slice() } else { positive_refs };
        let walk = LogWalk { repo: &repo, starts, hidden, filter, graph };
        let resumed = match &position.frontier {
            Some(frontier) => self.streamed_page_body(
                &walk,
                &snapshot,
                &position,
                Some(frontier),
                request.limit,
                &mut checkpoint,
            )?,
            None => None,
        };
        let body = match resumed {
            Some(body) => body,
            None => self
                .streamed_page_body(
                    &walk,
                    &snapshot,
                    &position,
                    None,
                    request.limit,
                    &mut checkpoint,
                )?
                .ok_or_else(|| invalid("log cursor exceeds the revision walk"))?,
        };
        let StreamedPageBody { nodes, layout, lanes, opening_rails, truncated, has_more, frontier } =
            body;
        let next_cursor = if has_more {
            let next = position
                .index
                .checked_add(nodes.len())
                .ok_or_else(|| invalid("log cursor overflow"))?;
            Some(GraphCursor {
                snapshot_id: id.clone(),
                position: encode_streamed_position(
                    &id,
                    &StreamedLogPosition { index: next, lanes, frontier },
                    &cursor_key,
                )?,
            })
        } else {
            None
        };
        let page = GraphPage {
            snapshot_id: id,
            nodes,
            layout,
            opening_rails,
            next_cursor,
            has_more,
            truncation: truncated.then_some(GraphTruncation::ResponseSizeBudgetExhausted),
        };
        if encoded_size(&page)? > self.limits.max_response_bytes {
            return Err(invalid("graph response exceeds its byte budget"));
        }
        Ok(page)
    }

    fn streamed_page_body<F>(
        &self,
        walk: &LogWalk<'_>,
        snapshot: &CommitGraphRefSnapshot,
        position: &StreamedLogPosition,
        frontier: Option<&WalkFrontier>,
        limit: u32,
        checkpoint: &mut F,
    ) -> Result<Option<StreamedPageBody>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let count = usize::try_from(limit)
            .map_err(|_| invalid("log page limit is not representable"))?
            .checked_add(1)
            .ok_or_else(|| invalid("log page limit overflow"))?;
        let oids = match frontier {
            Some(frontier) => {
                let seen = frontier
                    .seen
                    .iter()
                    .map(|oid| crate::validation::validated_oid(oid))
                    .collect::<Result<HashSet<_>, _>>()?;
                let window =
                    count.checked_add(seen.len()).ok_or_else(|| invalid("log cursor overflow"))?;
                let mut oids = log_commit_order_window(
                    walk.repo,
                    &frontier.queue,
                    walk.hidden,
                    walk.filter,
                    walk.graph,
                    0,
                    window,
                )?;
                oids.retain(|oid| !seen.contains(oid));
                oids.truncate(count);
                if oids.is_empty() {
                    return Ok(None);
                }
                oids
            }
            None => {
                let replayed = position.index;
                let oids = log_commit_order_window(
                    walk.repo,
                    walk.starts,
                    walk.hidden,
                    walk.filter,
                    walk.graph,
                    replayed,
                    count,
                )?;
                if replayed > 0 && oids.is_empty() {
                    return Err(invalid("log cursor exceeds the revision walk"));
                }
                oids
            }
        };
        checkpoint()?;
        let available = oids.len().min(limit as usize);
        let mut nodes = Vec::new();
        let odb = walk.repo.odb().map_err(|error| git_err(PAGE_OPERATION, error))?;
        let mut object_truncated = false;
        let mut wire_bytes = RESPONSE_ENVELOPE_BYTES;
        let mut resident_bytes = snapshot.repository_id().len();
        for tip in snapshot.tips() {
            resident_bytes += tip.name().len()
                + tip.target_oid().len()
                + std::mem::size_of::<crate::CommitGraphSeedTip>();
        }
        if resident_bytes > self.limits.max_session_bytes {
            return Err(invalid("graph references exceed the session byte budget"));
        }
        for (index, oid) in oids.iter().take(available).enumerate() {
            if index.is_multiple_of(CHECKPOINT_INTERVAL) {
                checkpoint()?;
            }
            let (object_bytes, _) =
                odb.read_header(*oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
            if object_bytes > self.limits.max_response_bytes - wire_bytes
                || object_bytes > self.limits.max_session_bytes - resident_bytes
            {
                object_truncated = true;
                break;
            }
            let node = commit_node(walk.repo, *oid)?;
            let node_bytes = encoded_size(&node)?;
            let retained_bytes = node_bytes
                + std::mem::size_of::<CommitNode>()
                + node.parents.len() * std::mem::size_of::<String>()
                + std::mem::size_of::<usize>();
            if node_bytes + 2 > self.limits.max_response_bytes - wire_bytes
                || retained_bytes > self.limits.max_session_bytes - resident_bytes
            {
                object_truncated = true;
                break;
            }
            wire_bytes += node_bytes + 2;
            resident_bytes += retained_bytes;
            nodes.push(node);
        }
        let mut end = nodes.len();
        let (layout, lanes, opening_rails) = loop {
            position
                .index
                .checked_add(end)
                .and_then(|row| row.checked_add(1))
                .ok_or_else(|| invalid("log cursor overflow"))?;
            let next_sha = oids.get(end).map(Oid::to_string);
            let (candidate, next_lanes) = crate::graph_layout::layout_streamed(
                &nodes[..end],
                next_sha.as_deref(),
                position.index,
                &position.lanes,
            );
            let rails = streamed_opening_rails(&position.lanes, &nodes[..end], position.index, end);
            let mut bytes = RESPONSE_ENVELOPE_BYTES + encoded_size(&rails)?;
            let mut fitting = 0;
            for (node, row) in nodes[..end].iter().zip(&candidate) {
                let next = encoded_size(node)? + encoded_size(row)? + 2;
                if bytes + next > self.limits.max_response_bytes {
                    break;
                }
                bytes += next;
                fitting += 1;
            }
            if fitting == end {
                break (candidate, next_lanes, rails);
            }
            end = fitting;
        };
        let truncated = end < available || object_truncated;
        nodes.truncate(end);
        let has_more = end > 0 && end < oids.len();
        let unwalkable = walk.graph && walk.filter.until.is_some();
        let next_frontier = match end.checked_sub(1).and_then(|last| oids.get(last)) {
            Some(last) if (frontier.is_some() || has_more) && !unwalkable => {
                let begin = match frontier {
                    Some(frontier) => frontier.queue.clone(),
                    None => {
                        let mut unique = HashSet::new();
                        walk.starts
                            .iter()
                            .filter(|start| unique.insert(start.as_str()))
                            .cloned()
                            .collect()
                    }
                };
                let origin = WalkOrigin {
                    begin: &begin,
                    seen: frontier.map_or(&[][..], |frontier| frontier.seen.as_slice()),
                    watermark: frontier.map(|frontier| frontier.watermark),
                    resuming: frontier.is_some(),
                };
                match advance_log_walk(walk, &origin, *last, oids.get(end).copied(), checkpoint)? {
                    WalkAdvance::Diverged => return Ok(None),
                    WalkAdvance::Reached(next) => next,
                }
            }
            _ => None,
        };
        Ok(Some(StreamedPageBody {
            nodes,
            layout,
            lanes,
            opening_rails,
            truncated,
            has_more,
            frontier: next_frontier,
        }))
    }

    pub fn insert(&mut self, session: GraphPageSession, limit: u32) -> Result<GraphPage, Error> {
        self.validate_limit(limit)?;
        if session.limits.max_nodes > self.limits.max_nodes
            || session.resident_bytes > self.limits.max_session_bytes
            || session.limits.max_response_bytes > self.limits.max_response_bytes
        {
            return Err(invalid("graph session exceeds store limits"));
        }
        let now = Instant::now();
        self.sessions.retain(|_, value| now.duration_since(value.inserted) < self.limits.max_age);
        while self.sessions.len() >= self.limits.max_sessions
            || self.sessions.values().map(|value| value.session.resident_bytes).sum::<usize>()
                + session.resident_bytes
                > self.limits.max_store_bytes
        {
            let oldest = self
                .sessions
                .iter()
                .min_by_key(|(_, value)| value.inserted)
                .map(|(key, _)| key.clone())
                .ok_or_else(|| invalid("graph store cannot fit session"))?;
            self.sessions.remove(&oldest);
        }
        let secret = RandomState::new();
        let sequence = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let id = if self.portable {
            portable_snapshot_id(&session)?
        } else {
            format!("{:016x}{:016x}", token_hash(&secret, sequence), token_hash(&secret, !sequence))
        };
        let portable_key = if self.portable {
            let repo = open_repository(session.snapshot.repository_id())?;
            Some(streamed_cursor_key(&repo)?)
        } else {
            None
        };
        let retained = RetainedSession { session, inserted: now, secret, portable_key };
        let page = self.build_page(&id, &retained, 0, limit)?;
        self.sessions.insert(id, retained);
        Ok(page)
    }

    pub fn page(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
    ) -> Result<GraphPage, Error> {
        self.page_with_mode(repo_path, request, &[], false, false, &LogFilter::default())
    }

    pub fn log_page(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        positive_refs: &[String],
        log_filter: &LogFilter,
        graph: bool,
    ) -> Result<GraphPage, Error> {
        self.page_with_mode(repo_path, request, positive_refs, true, graph, log_filter)
    }

    fn page_with_mode(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        positive_refs: &[String],
        log_exclusions: bool,
        log_graph: bool,
        log_filter: &LogFilter,
    ) -> Result<GraphPage, Error> {
        self.validate_limit(request.limit)?;
        let cursor = request
            .cursor
            .as_ref()
            .ok_or_else(|| invalid("a retained graph cursor is required"))?;
        if cursor.snapshot_id.len() != SNAPSHOT_TOKEN_LENGTH
            || !cursor
                .snapshot_id
                .bytes()
                .all(|value| value.is_ascii_hexdigit() && !value.is_ascii_uppercase())
        {
            return Err(rejected(cursor, "malformed graph snapshot"));
        }
        let (position, checksum) = cursor
            .position
            .split_once(CURSOR_SEPARATOR)
            .ok_or_else(|| rejected(cursor, "malformed graph position"))?;
        let checksum_length =
            if self.portable { STREAMED_CURSOR_MAC_BYTES * 2 } else { TOKEN_PART_LENGTH };
        if position.len() != TOKEN_PART_LENGTH || checksum.len() != checksum_length {
            return Err(rejected(cursor, "malformed graph position"));
        }
        let index = usize::from_str_radix(position, 16)
            .map_err(|_| rejected(cursor, "malformed graph position"))?;
        if index == 0 {
            return Err(rejected(cursor, "graph position is invalid for this snapshot"));
        }
        let now = Instant::now();
        self.sessions.retain(|_, value| now.duration_since(value.inserted) < self.limits.max_age);
        if self.portable && !self.sessions.contains_key(&cursor.snapshot_id) {
            let session = if log_exclusions {
                GraphPageSession::capture_for_log(
                    repo_path,
                    self.limits.clone(),
                    request.limit,
                    request.seed_filter.as_ref(),
                    LogPageSelection { positive_refs, filter: log_filter, graph: log_graph },
                    || Ok(()),
                )?
            } else {
                GraphPageSession::capture_for_page_pinned(
                    repo_path,
                    self.limits.clone(),
                    request.limit,
                    request.seed_filter.as_ref(),
                    request.pinned_sha.as_deref(),
                    || Ok(()),
                )?
            };
            if portable_snapshot_id(&session)? != cursor.snapshot_id {
                return Err(rejected(cursor, "repository history changed; reload history"));
            }
            self.insert(session, request.limit)?;
        }
        let retained = self
            .sessions
            .get(&cursor.snapshot_id)
            .ok_or_else(|| rejected(cursor, "graph snapshot expired or unknown; reload history"))?;
        if retained.session.filter.as_ref() != request.seed_filter.as_ref() {
            return Err(rejected(cursor, "graph cursor belongs to another seed filter"));
        }
        if retained.session.log_exclusions != log_exclusions {
            return Err(rejected(cursor, "graph cursor belongs to another history mode"));
        }
        if retained.session.log_graph != log_graph {
            return Err(rejected(cursor, "graph cursor belongs to another log order"));
        }
        if retained.session.log_filter != *log_filter {
            return Err(rejected(cursor, "graph cursor belongs to another log filter"));
        }
        if retained.session.positive_refs != positive_refs {
            return Err(rejected(cursor, "graph cursor belongs to another positive selection"));
        }
        if retained.session.pinned_sha != request.pinned_sha {
            return Err(rejected(cursor, "graph cursor belongs to another pinned commit"));
        }
        let repo = open_repository(repo_path)?;
        let canonical = repo
            .path()
            .canonicalize()
            .map_err(|error| invalid(&format!("cannot identify repository: {error}")))?;
        let captured = std::path::Path::new(retained.session.snapshot.repository_id())
            .canonicalize()
            .map_err(|error| invalid(&format!("cannot identify captured repository: {error}")))?;
        if canonical != captured {
            return Err(rejected(cursor, "graph snapshot belongs to another repository"));
        }
        if cursor.position != self.position_token(&cursor.snapshot_id, retained, index)?
            || index >= retained.session.nodes.len()
        {
            return Err(rejected(cursor, "graph position is invalid for this snapshot"));
        }
        self.build_page(&cursor.snapshot_id, retained, index, request.limit)
    }

    fn validate_limit(&self, limit: u32) -> Result<(), Error> {
        if limit == 0 || limit > self.limits.max_page_nodes {
            return Err(invalid("graph page limit is outside the allowed range"));
        }
        Ok(())
    }

    fn build_page(
        &self,
        id: &str,
        retained: &RetainedSession,
        start: usize,
        limit: u32,
    ) -> Result<GraphPage, Error> {
        let session = &retained.session;
        let desired_end = session.nodes.len().min(start + limit as usize);
        let mut end = start;
        let mut opening_rails = Vec::<Option<usize>>::new();
        for edge in session.layout[..start].iter().flat_map(|row| &row.edges) {
            if edge.parent_row < start {
                continue;
            }
            if opening_rails.len() <= edge.parent_lane {
                opening_rails.resize(edge.parent_lane + 1, None);
            }
            let end = &mut opening_rails[edge.parent_lane];
            if end.is_none_or(|known| edge.parent_row > known) {
                *end = Some(edge.parent_row);
            }
        }
        let mut bytes = RESPONSE_ENVELOPE_BYTES + encoded_size(&opening_rails)?;
        while end < desired_end {
            let size = session
                .node_bytes
                .get(end)
                .ok_or_else(|| invalid("graph size index is inconsistent"))?
                + session
                    .layout_bytes
                    .get(end)
                    .ok_or_else(|| invalid("graph layout size index is inconsistent"))?
                + 2;
            if bytes + size > self.limits.max_response_bytes {
                break;
            }
            bytes += size;
            end += 1;
        }
        if end == start && end < session.nodes.len() {
            return Err(invalid("a graph node exceeds the response budget"));
        }
        let has_more = end < session.nodes.len();
        let next_cursor = if has_more {
            Some(GraphCursor {
                snapshot_id: id.to_string(),
                position: self.position_token(id, retained, end)?,
            })
        } else {
            None
        };
        let truncation = if end < desired_end {
            Some(GraphTruncation::ResponseSizeBudgetExhausted)
        } else {
            session.truncation
        };
        let page = GraphPage {
            snapshot_id: id.to_string(),
            nodes: session.nodes[start..end].to_vec(),
            layout: session.layout[start..end].to_vec(),
            opening_rails,
            next_cursor,
            has_more,
            truncation,
        };
        if encoded_size(&page)? > self.limits.max_response_bytes {
            return Err(invalid("graph response exceeds its byte budget"));
        }
        Ok(page)
    }

    fn position_token(
        &self,
        id: &str,
        retained: &RetainedSession,
        index: usize,
    ) -> Result<String, Error> {
        if self.portable {
            let key = retained
                .portable_key
                .as_ref()
                .ok_or_else(|| invalid("portable graph cursor has no signing key"))?;
            Ok(portable_position_token(id, index, key))
        } else {
            Ok(position_token(&retained.secret, index))
        }
    }
}

fn token_hash(secret: &RandomState, value: u64) -> u64 {
    secret.hash_one(value)
}

fn position_token(secret: &RandomState, index: usize) -> String {
    format!("{index:016x}-{:016x}", token_hash(secret, index as u64))
}

fn portable_snapshot_id(session: &GraphPageSession) -> Result<String, Error> {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, PORTABLE_CURSOR_VERSION);
    hash_field(&mut hasher, session.snapshot.repository_id().as_bytes());
    let filter = serde_json::to_vec(&session.snapshot.seed_filter())
        .map_err(|error| invalid(&format!("graph filter serialization failed: {error}")))?;
    hash_field(&mut hasher, &filter);
    let selection = serde_json::to_vec(&(
        &session.filter,
        &session.positive_refs,
        session.log_exclusions,
        session.log_graph,
        &session.log_filter,
    ))
    .map_err(|error| invalid(&format!("graph selection serialization failed: {error}")))?;
    hash_field(&mut hasher, &selection);
    let pinned = serde_json::to_vec(&session.pinned_sha)
        .map_err(|error| invalid(&format!("graph pin serialization failed: {error}")))?;
    hash_field(&mut hasher, &pinned);
    hash_field(&mut hasher, &(session.snapshot.tips().len() as u64).to_be_bytes());
    for tip in session.snapshot.tips() {
        hash_field(&mut hasher, tip.name().as_bytes());
        hash_field(&mut hasher, tip.target_oid().as_bytes());
    }
    let mut shallow: Vec<_> = session.snapshot.shallow_boundaries().collect();
    shallow.sort_unstable();
    hash_field(&mut hasher, &(shallow.len() as u64).to_be_bytes());
    for boundary in shallow {
        hash_field(&mut hasher, boundary.as_bytes());
    }
    hash_field(&mut hasher, &(session.nodes.len() as u64).to_be_bytes());
    for node in &session.nodes {
        hash_field(&mut hasher, node.sha.as_bytes());
    }
    let digest = hasher.finalize();
    Ok(digest[..SNAPSHOT_TOKEN_LENGTH / 2].iter().map(|byte| format!("{byte:02x}")).collect())
}

fn streamed_log_snapshot_id(
    snapshot: &CommitGraphRefSnapshot,
    seed_filter: Option<&GraphSeedFilter>,
    positive_refs: &[String],
    filter: &LogFilter,
    graph: bool,
) -> Result<String, Error> {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, STREAMED_LOG_CURSOR_VERSION);
    hash_field(&mut hasher, snapshot.repository_id().as_bytes());
    let selection = serde_json::to_vec(&(seed_filter, positive_refs, filter, graph))
        .map_err(|error| invalid(&format!("log selection serialization failed: {error}")))?;
    hash_field(&mut hasher, &selection);
    hash_field(&mut hasher, &(snapshot.tips().len() as u64).to_be_bytes());
    for tip in snapshot.tips() {
        hash_field(&mut hasher, tip.name().as_bytes());
        hash_field(&mut hasher, tip.target_oid().as_bytes());
    }
    let mut shallow: Vec<_> = snapshot.shallow_boundaries().collect();
    shallow.sort_unstable();
    hash_field(&mut hasher, &(shallow.len() as u64).to_be_bytes());
    for boundary in shallow {
        hash_field(&mut hasher, boundary.as_bytes());
    }
    let digest = hasher.finalize();
    Ok(digest[..SNAPSHOT_TOKEN_LENGTH / 2].iter().map(|byte| format!("{byte:02x}")).collect())
}

fn portable_position_token(
    id: &str,
    index: usize,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> String {
    let unsigned = format!("{index:016x}");
    let checksum =
        position_checksum(PORTABLE_CURSOR_VERSION, id, &unsigned, key, STREAMED_CURSOR_MAC_BYTES);
    format!("{index:016x}-{checksum}")
}

fn streamed_cursor_key(repo: &Repository) -> Result<[u8; STREAMED_CURSOR_KEY_BYTES], Error> {
    let path = repo.commondir().join(STREAMED_CURSOR_KEY_FILE);
    let mut key = [0; STREAMED_CURSOR_KEY_BYTES];
    match std::fs::read(&path) {
        Ok(bytes) => {
            if bytes.len() != key.len() {
                return Err(invalid("log cursor key has an invalid length"));
            }
            key.copy_from_slice(&bytes);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            getrandom::fill(&mut key).map_err(git_log_failure)?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(PRIVATE_FILE_MODE);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    file.write_all(&key).map_err(git_log_failure)?;
                    file.sync_all().map_err(git_log_failure)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let bytes = std::fs::read(&path).map_err(git_log_failure)?;
                    if bytes.len() != key.len() {
                        return Err(invalid("log cursor key has an invalid length"));
                    }
                    key.copy_from_slice(&bytes);
                }
                Err(error) => return Err(git_log_failure(error)),
            }
        }
        Err(error) => return Err(git_log_failure(error)),
    }
    Ok(key)
}

fn encode_streamed_position(
    id: &str,
    state: &StreamedLogPosition,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> Result<String, Error> {
    let state_bytes = serde_json::to_vec(state)
        .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
    let payload: String = state_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let unsigned = format!("{:016x}-{payload}", state.index);
    let checksum = streamed_position_checksum(id, &unsigned, key);
    Ok(format!("{unsigned}-{checksum}"))
}

fn streamed_opening_rails(
    lanes: &[Option<String>],
    nodes: &[CommitNode],
    start: usize,
    count: usize,
) -> Vec<Option<usize>> {
    lanes
        .iter()
        .map(|occupant| {
            occupant.as_ref().map(|sha| {
                let relative = match nodes.iter().position(|node| node.sha.as_str() == sha.as_str())
                {
                    Some(row) => row,
                    None => count,
                };
                start + relative
            })
        })
        .collect()
}

fn decode_streamed_position(
    cursor: &GraphCursor,
    id: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> Result<StreamedLogPosition, Error> {
    if cursor.position.len() > MAX_RESPONSE_BYTES {
        return Err(rejected(cursor, "graph position exceeds the input bound"));
    }
    let fields: Vec<_> = cursor.position.split(CURSOR_SEPARATOR).collect();
    if fields.len() != STREAMED_CURSOR_FIELDS
        || fields[0].len() != TOKEN_PART_LENGTH
        || fields[2].len() != STREAMED_CURSOR_MAC_BYTES * 2
    {
        return Err(rejected(cursor, "malformed graph position"));
    }
    let unsigned = format!("{}-{}", fields[0], fields[1]);
    let expected_checksum = streamed_position_checksum(id, &unsigned, key);
    if fields[2]
        .bytes()
        .zip(expected_checksum.bytes())
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        != 0
    {
        return Err(rejected(cursor, "graph position is invalid for this snapshot"));
    }
    let bytes = fields[1].as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(rejected(cursor, "malformed graph position"));
    }
    let payload = bytes
        .chunks_exact(2)
        .map(|pair| {
            let digits = std::str::from_utf8(pair)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            u8::from_str_radix(digits, 16).map_err(|_| rejected(cursor, "malformed graph position"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let state: StreamedLogPosition = serde_json::from_slice(&payload)
        .map_err(|_| rejected(cursor, "malformed graph position"))?;
    let index = usize::from_str_radix(fields[0], 16)
        .map_err(|_| rejected(cursor, "malformed graph position"))?;
    if state.index != index
        || index == 0
        || state.lanes.len() > MAX_SEED_TIPS
        || state.lanes.iter().flatten().any(|oid| Oid::from_str(oid).is_err())
        || state.frontier.as_ref().is_some_and(|frontier| {
            frontier.queue.is_empty()
                || frontier.queue.len() + frontier.seen.len() > MAX_FRONTIER_COMMITS
                || frontier
                    .queue
                    .iter()
                    .chain(&frontier.seen)
                    .any(|oid| !crate::validation::is_canonical_oid(oid))
        })
    {
        return Err(rejected(cursor, "graph position is invalid for this snapshot"));
    }
    Ok(state)
}

fn streamed_position_checksum(
    id: &str,
    unsigned: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> String {
    position_checksum(STREAMED_LOG_CURSOR_VERSION, id, unsigned, key, STREAMED_CURSOR_MAC_BYTES)
}

fn position_checksum(
    version: &[u8],
    id: &str,
    unsigned: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
    mac_bytes: usize,
) -> String {
    let mut inner_pad = [HMAC_INNER_PAD; SHA256_BLOCK_BYTES];
    let mut outer_pad = [HMAC_OUTER_PAD; SHA256_BLOCK_BYTES];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    hash_field(&mut inner, version);
    hash_field(&mut inner, id.as_bytes());
    hash_field(&mut inner, unsigned.as_bytes());
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner.finalize());
    outer.finalize()[..mac_bytes].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hash_field(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}

fn encoded_size(value: &impl serde::Serialize) -> Result<usize, Error> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|error| invalid(&format!("graph serialization failed: {error}")))
}

fn invalid(detail: &str) -> Error {
    Error::Validation { reason: detail.to_string() }
}
fn rejected(cursor: &GraphCursor, detail: &str) -> Error {
    Error::GraphCursorRejected {
        snapshot_id: if cursor.snapshot_id.len() <= SNAPSHOT_TOKEN_LENGTH {
            cursor.snapshot_id.clone()
        } else {
            "invalid".to_string()
        },
        detail: detail.to_string(),
    }
}

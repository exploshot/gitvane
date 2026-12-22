use std::collections::{
    BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque,
    hash_map::{self, RandomState},
};
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::io::{BufRead, BufReader, Read, Seek, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use git2::{Commit, ErrorCode, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{
    CommitNode, GraphCursor, GraphLayoutRow, GraphPage, GraphPageRequest, GraphRefsPage,
    GraphRefsPageRequest, GraphSeedFilter, GraphTruncation,
};

use crate::commit_graph::{
    CommitFrontier, capture_commit_graph_refs_for_log, capture_commit_graph_refs_for_log_resume,
    commit_node, order_commit_window,
};
use crate::git_environment::spawn_error;
use crate::repository::{git_err, open_captured_repository, open_repository};
use crate::{CommitGraphRefSnapshot, capture_commit_graph_refs_filtered};
use text_graph::{TextGraph, TextGraphCommit, TextGraphState};

mod text_graph;

const MAX_NODES: usize = 200_000;
const MAX_SESSION_BYTES: usize = 128 * 1024 * 1024;
const MAX_STORE_BYTES: usize = 256 * 1024 * 1024;
const MAX_SESSIONS: usize = 4;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const STREAMED_CURSOR_RESPONSE_DIVISOR: usize = 8;
pub const MAX_STREAMED_LOG_CURSOR_BYTES: usize =
    MAX_RESPONSE_BYTES / STREAMED_CURSOR_RESPONSE_DIVISOR;
const REMOTE_RESPONSE_ENVELOPE_BYTES: usize = 1024 * 1024;
const MAX_JSON_BYTES_PER_TEXT_BYTE: usize = 6;
const MAX_RENDERED_LOG_BYTES: usize = (shared_types::remote_protocol::MAX_RESPONSE_BYTES
    - MAX_RESPONSE_BYTES
    - REMOTE_RESPONSE_ENVELOPE_BYTES)
    / MAX_JSON_BYTES_PER_TEXT_BYTE;
const MAX_GIT_LOG_ERROR_BYTES: u64 = 64 * 1024;
const MAX_PAGE_NODES: u32 = 5_000;
const PAGE_LOOKAHEAD_NODES: usize = 1;
const MAX_SEED_TIPS: usize = 10_000;
const MAX_GRAPH_PARENT_WALK_TIME: Duration = Duration::from_secs(5);
const MAX_REVISION_BYTES: usize = 4096;
const MAX_LOG_PATHS: usize = 256;
const RESPONSE_ENVELOPE_BYTES: usize = 1024;
const MAX_AGE: Duration = Duration::from_secs(600);
const CHECKPOINT_INTERVAL: usize = 256;
const ROOT_CURSOR_BUDGET_CHECK_INTERVAL: usize = CHECKPOINT_INTERVAL / 4;
const TOKEN_PART_LENGTH: usize = 16;
const SNAPSHOT_TOKEN_LENGTH: usize = TOKEN_PART_LENGTH * 2;
const CURSOR_SEPARATOR: char = '-';
const PAGE_OPERATION: &str = "commit_graph_page";
const PORTABLE_CURSOR_VERSION: &[u8] = b"gv-log-v3";
const STREAMED_LOG_CURSOR_VERSION: &[u8] = b"gv-log-v16";
const MAX_FRONTIER_COMMITS: usize = 4_096;
const MAX_DATED_SEEN_COMMITS: usize = 256;
const MAX_ROOT_ASSOCIATIONS: usize = MAX_FRONTIER_COMMITS * 2;
const STREAMED_CURSOR_FIELDS: usize = 3;
const STREAMED_CURSOR_KEY_BYTES: usize = 32;
const STREAMED_CURSOR_KEY_READ_LIMIT: usize = STREAMED_CURSOR_KEY_BYTES + 1;
const STREAMED_CURSOR_MAC_BYTES: usize = 16;
const STREAMED_CURSOR_SEPARATOR_COUNT: usize = STREAMED_CURSOR_FIELDS - 1;
const STREAMED_CURSOR_FIXED_BYTES: usize =
    TOKEN_PART_LENGTH + STREAMED_CURSOR_SEPARATOR_COUNT + STREAMED_CURSOR_MAC_BYTES * 2;
const MAX_STREAMED_CURSOR_PAYLOAD_BYTES: usize =
    (MAX_STREAMED_LOG_CURSOR_BYTES - STREAMED_CURSOR_FIXED_BYTES) / 2;
// see NGG-1828
const MAX_WALK_STATE_BYTES: usize =
    (MAX_RESPONSE_BYTES - RESPONSE_ENVELOPE_BYTES - STREAMED_CURSOR_FIXED_BYTES) / 2;
const SHA256_BLOCK_BYTES: usize = 64;
const HMAC_INNER_PAD: u8 = 0x36;
const HMAC_OUTER_PAD: u8 = 0x5c;
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;
const STREAMED_CURSOR_KEY_FILE: &str = "gitvane-log-cursor-key";
const STREAMED_CURSOR_STATE_DIR: &str = "gitvane-log-cursor-state";
const STREAMED_CURSOR_STATE_NAME_BYTES: usize = STREAMED_CURSOR_KEY_BYTES * 2;
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;
const MIN_ABBREVIATED_OID_LENGTH: usize = 4;
const GRAPH_RAIL_CHARACTERS: &str = " |/\\_-.*";
const GRAPH_COMMIT_MARK: char = '*';
const MEDIUM_COMMIT_PREFIX: &str = "commit ";
const GRAPH_BODY_INDENT: &str = "    ";
const CARRIED_GRAPH_RAILS: usize = 2;
const TOPO_ORDER_OPTION: &str = "--topo-order";
const NO_WALK_OPTION: &str = "--no-walk=unsorted";
const OID_RECORD_FORMAT: &str = "--format=%H";
const WALK_RECORD_FORMAT: &str = "--format=%H %ct %P";
const WALK_RECORD_SEPARATOR: char = ' ';
const UNFORMATTED_COMMIT_TIME: i64 = 0;
const REV_LIST_COMMAND: &str = "rev-list";
const REV_LIST_STDIN_OPTION: &str = "--stdin";
const NO_COMMIT_HEADER_OPTION: &str = "--no-commit-header";
const DEFAULT_LOG_REVISION: &str = "HEAD";
const UNKNOWN_WALK_RECORD: &str = "log walk left the resumable frontier";
const PHASE_OVERLAP: &str = "topological walk crosses an excluded history";
const WALK_INCOMPLETE: &str = "log walk ended before the page boundary";
const MISSING_WALK_STATE: &str = "log cursor carries no walk state";
const LINE_TERMINATOR: u8 = b'\n';
const RECORD_TERMINATOR: u8 = 0;
const GIT_LOG_OPERATION: &str = "filter_log";
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogFilter {
    pub author: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamedLogPosition {
    index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed_filter: Option<GraphSeedFilter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    positive_refs: Vec<String>,
    lanes: Vec<Option<String>>,
    text_graph: TextGraphState,
    medium_text_graph: TextGraphState,
    next_graph_commit: Option<TextGraphCommit>,
    walk: Option<ResumeWalk>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamedCursorReference {
    state_file: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ResumeWalk {
    Dated(DatedWalk),
    Topo(TopoWalk),
    Replay,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DatedWalk {
    queue: Vec<String>,
    seen: Vec<(String, i64)>,
    roots: Vec<(String, Vec<String>)>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TopoWalk {
    stack: Vec<String>,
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
    snapshot_id: &'a str,
    starts: &'a [String],
    hidden: &'a [String],
    filter: &'a LogFilter,
    graph: bool,
    environment: crate::GitEnvironmentPolicy,
}

pub struct PinLaneWindow<'a> {
    pub page_limit: usize,
    pub node_limit: usize,
    pub page_oids: &'a [Oid],
}

pub fn pin_requires_reserved_lane<F>(
    repo: &Repository,
    tips: &[Oid],
    first: Oid,
    pin: Oid,
    window: PinLaneWindow<'_>,
    mut visit: F,
) -> Result<bool, Error>
where
    F: FnMut(usize) -> Result<(), Error>,
{
    let PinLaneWindow { page_limit, node_limit, page_oids } = window;
    let page_boundary = page_limit
        .checked_add(PAGE_LOOKAHEAD_NODES)
        .ok_or_else(|| invalid("graph page limit overflow"))?;
    let walk_limit = page_boundary.min(node_limit);
    let page_oids = &page_oids[..page_oids.len().min(walk_limit)];
    let mut page_order = HashMap::new();
    for (index, oid) in page_oids.iter().enumerate() {
        page_order.entry(*oid).or_insert(index);
    }
    let boundary = page_oids.get(page_limit).copied();
    let mut queue = BinaryHeap::new();
    let mut known = HashSet::new();
    let mut loaded = 0;
    for oid in tips.iter().copied().chain([first, pin]) {
        if let Some(order) = page_order.get(&oid).copied().filter(|_| known.insert(oid)) {
            let commit = repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
            let parents = pin_commit_parents(&commit)?;
            visit(loaded)?;
            loaded += 1;
            queue.push((std::cmp::Reverse(order), oid, parents));
        }
    }
    let mut first_parent = Some(first);
    let mut chain_reaches_pin = false;
    let mut pin_seen = false;
    let mut yielded = 0;
    while yielded < walk_limit {
        let Some((_, oid, parents)) = queue.pop() else { break };
        if boundary == Some(oid) {
            continue;
        }
        yielded += 1;
        if oid == pin {
            pin_seen = true;
            if chain_reaches_pin {
                return Ok(false);
            }
        }
        if first_parent == Some(oid) {
            chain_reaches_pin |= parents.contains(&pin);
            first_parent = parents.first().copied();
        }
        if yielded == walk_limit {
            break;
        }
        for parent in parents {
            if let Some(order) = page_order.get(&parent).copied().filter(|_| known.insert(parent)) {
                let parent_commit =
                    repo.find_commit(parent).map_err(|error| git_err(PAGE_OPERATION, error))?;
                let parent_parents = pin_commit_parents(&parent_commit)?;
                visit(loaded)?;
                loaded += 1;
                queue.push((std::cmp::Reverse(order), parent, parent_parents));
            }
        }
    }
    if pin_seen || boundary == Some(pin) {
        return Ok(!chain_reaches_pin);
    }
    Ok(false)
}

fn pin_commit_parents(commit: &Commit<'_>) -> Result<Vec<Oid>, Error> {
    (0..commit.parent_count())
        .map(|index| commit.parent_id(index).map_err(|error| git_err(PAGE_OPERATION, error)))
        .collect()
}

struct StreamedPageFrame<'a> {
    pinned_sha: Option<&'a str>,
    response_envelope_bytes: usize,
    response_bytes: usize,
}

enum GraphRenderInput<'a> {
    Cursor(Option<&'a GraphCursor>),
    State(Option<&'a GraphRenderState>),
}

struct StreamedPageBody {
    nodes: Vec<CommitNode>,
    layout: Vec<GraphLayoutRow>,
    lanes: Vec<Option<String>>,
    text_graph: TextGraphState,
    medium_text_graph: TextGraphState,
    next_graph_commit: Option<TextGraphCommit>,
    opening_rails: Vec<Option<usize>>,
    truncated: bool,
    has_more: bool,
    walk: Option<ResumeWalk>,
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
    pub max_parent_walk_time: Option<Duration>,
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
            max_parent_walk_time: Some(MAX_GRAPH_PARENT_WALK_TIME),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct GraphParentWalkOptions {
    pub environment: crate::GitEnvironmentPolicy,
    pub time_budget: Option<Duration>,
}

impl GraphParentWalkOptions {
    fn deadline(self) -> Result<Option<Instant>, Error> {
        self.time_budget
            .map(|budget| {
                Instant::now()
                    .checked_add(budget)
                    .ok_or_else(|| invalid("graph parent time budget exceeds clock range"))
            })
            .transpose()
    }
}

impl GraphPageLimits {
    pub fn parent_walk_options(
        &self,
        environment: crate::GitEnvironmentPolicy,
    ) -> GraphParentWalkOptions {
        GraphParentWalkOptions { environment, time_budget: self.max_parent_walk_time }
    }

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
    prior_graph_branch: Vec<bool>,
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
        environment: crate::GitEnvironmentPolicy,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        Self::capture_for_page_pinned(
            repo_path,
            limits,
            page_limit,
            seed_filter,
            None,
            environment,
            checkpoint,
        )
    }

    pub fn capture_for_page_pinned<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        page_limit: u32,
        seed_filter: Option<&GraphSeedFilter>,
        pinned_sha: Option<&str>,
        environment: crate::GitEnvironmentPolicy,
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
            environment,
            checkpoint,
        )
    }

    pub fn capture_for_log<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        page_limit: u32,
        seed_filter: Option<&GraphSeedFilter>,
        selection: LogPageSelection<'_>,
        environment: crate::GitEnvironmentPolicy,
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
            environment,
            checkpoint,
        )
    }

    pub fn capture<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        environment: crate::GitEnvironmentPolicy,
        checkpoint: F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        Self::capture_filtered(repo_path, limits, None, environment, checkpoint)
    }

    pub fn capture_filtered<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        seed_filter: Option<&GraphSeedFilter>,
        environment: crate::GitEnvironmentPolicy,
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
            environment,
            checkpoint,
        )
    }

    fn capture_filtered_pinned<F>(
        repo_path: &str,
        limits: GraphPageLimits,
        selection: CaptureSelection<'_>,
        environment: crate::GitEnvironmentPolicy,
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
            crate::validation::parse_oid(sha)
                .map_err(|_| invalid("pinned commit is not an object id"))?;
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
        let repo = open_captured_repository(snapshot.repository_id(), PAGE_OPERATION)?;
        if log_exclusions {
            validate_log_hidden_refs(seed_filter)?;
            validate_log_filter(log_filter)?;
        }
        let log_order = if log_exclusions && snapshot.tips().is_empty() {
            Some(Vec::new())
        } else if log_exclusions {
            Some(log_commit_order(
                &repo,
                positive_refs,
                seed_filter,
                log_filter,
                log_graph,
                environment,
            )?)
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
        let mut nodes = if log_exclusions {
            nodes
        } else {
            let ordered = order_commit_window(nodes)?;
            checkpoint()?;
            ordered
        };
        let mut layout = crate::layout_commits(&nodes, pinned_sha);
        let mut layout_bytes = layout.iter().map(encoded_size).collect::<Result<Vec<_>, _>>()?;
        if log_graph {
            resident_bytes += nodes.len() * std::mem::size_of::<bool>();
        }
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
                if log_graph {
                    resident_bytes -= std::mem::size_of::<bool>();
                }
            }
            truncation = Some(GraphTruncation::ResponseSizeBudgetExhausted);
            layout = crate::layout_commits(&nodes, pinned_sha);
            layout_bytes = layout.iter().map(encoded_size).collect::<Result<Vec<_>, _>>()?;
        }
        resident_bytes += layout_bytes.iter().sum::<usize>();
        let mut seen_branch = false;
        let prior_graph_branch = if log_graph {
            nodes
                .iter()
                .zip(&layout)
                .map(|(node, row)| {
                    let prior = seen_branch;
                    seen_branch |=
                        positive_refs.len() > 1 || node.parents.len() > 1 || row.lane > 0;
                    prior
                })
                .collect()
        } else {
            Vec::new()
        };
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
            prior_graph_branch,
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
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<Oid>, Error> {
    let hidden = seed_filter.map_or(&[][..], |seed| seed.hidden_refs.as_slice());
    log_commit_order_window(repo, positive_refs, hidden, filter, graph, MAX_NODES + 1, environment)
}

fn log_commit_order_window(
    repo: &Repository,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    graph: bool,
    count: usize,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<Oid>, Error> {
    log_commit_order_window_at(
        repo,
        positive_refs,
        hidden_refs,
        filter,
        graph,
        LogWindow { skip: 0, count },
        environment,
    )
}

fn checked_topological_window<F>(
    repo: &Repository,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    count: usize,
    environment: crate::GitEnvironmentPolicy,
    checkpoint: &mut F,
) -> Result<Vec<Oid>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    if positive_refs.is_empty() && !hidden_refs.is_empty() {
        return Ok(Vec::new());
    }
    let command = git_log_command(
        repo,
        &[
            WALK_RECORD_FORMAT.to_owned(),
            format!("--max-count={count}"),
            TOPO_ORDER_OPTION.to_owned(),
        ],
        positive_refs,
        hidden_refs,
        filter,
        environment,
    )?;
    let mut oids = Vec::new();
    scan_walk_records(command, checkpoint, |oid, _, _| {
        oids.push(oid);
        Ok(Scan::Continue)
    })?;
    Ok(oids)
}

struct LogWindow {
    skip: usize,
    count: usize,
}

fn log_commit_order_window_at(
    repo: &Repository,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    graph: bool,
    window: LogWindow,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<Oid>, Error> {
    let LogWindow { skip, count } = window;
    let mut options = vec![
        OID_RECORD_FORMAT.to_owned(),
        NO_COMMIT_HEADER_OPTION.to_owned(),
        format!("--max-count={count}"),
    ];
    if skip > 0 {
        options.push(format!("--skip={skip}"));
    }
    if graph {
        options.push(TOPO_ORDER_OPTION.to_owned());
    }
    let mut command =
        git_rev_list_command(repo, &options, positive_refs, hidden_refs, filter, environment)?;
    if positive_refs.is_empty() && !hidden_refs.is_empty() {
        return Ok(Vec::new());
    }
    let output = command.output().map_err(|error| spawn_error(GIT_LOG_OPERATION, &error))?;
    if !output.status.success() {
        return Err(git_log_rejected(&output.stderr));
    }
    let text = String::from_utf8(output.stdout).map_err(git_log_failure)?;
    text.lines()
        .map(|line| crate::validation::parse_repository_oid(repo, line).map_err(git_log_failure))
        .collect()
}

fn git_log_command(
    repo: &Repository,
    options: &[String],
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Command, Error> {
    validate_log_filter(filter)?;
    let input = git_revision_input(positive_refs, hidden_refs)?;
    let mut command = Command::new("git");
    crate::git_environment::select_repository_location_with_optional_worktree(
        &mut command,
        repo,
        environment,
    )?;
    command.args(crate::status::FSMONITOR_DISABLED_ARGS);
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
    command.arg(REV_LIST_STDIN_OPTION).stdin(Stdio::from(input));
    if !filter.paths.is_empty() {
        command.arg("--");
        for path in &filter.paths {
            command.arg(format!(":(literal){path}"));
        }
    }
    Ok(command)
}

fn validate_log_filter(filter: &LogFilter) -> Result<(), Error> {
    for value in [&filter.author, &filter.since, &filter.until].into_iter().flatten() {
        if value.is_empty() || value.len() > MAX_REVISION_BYTES || value.contains('\0') {
            return Err(invalid("log filter is empty or exceeds the input bound"));
        }
    }
    if filter.paths.len() > MAX_LOG_PATHS {
        return Err(invalid("log path selection exceeds the input bound"));
    }
    for path in &filter.paths {
        if path.len() > MAX_REVISION_BYTES {
            return Err(invalid("log path exceeds the input bound"));
        }
        crate::validation::validated_diff_path(path)?;
    }
    Ok(())
}

fn git_rev_list_command(
    repo: &Repository,
    options: &[String],
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Command, Error> {
    validate_log_filter(filter)?;
    let input = git_revision_input(positive_refs, hidden_refs)?;
    let mut command = Command::new("git");
    crate::git_environment::select_repository_location_with_optional_worktree(
        &mut command,
        repo,
        environment,
    )?;
    command.args(crate::status::FSMONITOR_DISABLED_ARGS);
    command.arg(REV_LIST_COMMAND).args(options);
    if let Some(author) = &filter.author {
        command.arg(format!("--author={author}"));
    }
    if let Some(since) = &filter.since {
        command.arg(format!("--since={since}"));
    }
    if let Some(until) = &filter.until {
        command.arg(format!("--until={until}"));
    }
    command.arg(REV_LIST_STDIN_OPTION).stdin(Stdio::from(input));
    if !filter.paths.is_empty() {
        command.arg("--");
        for path in &filter.paths {
            command.arg(format!(":(literal){path}"));
        }
    }
    Ok(command)
}

fn git_revision_input(positive_refs: &[String], hidden_refs: &[String]) -> Result<File, Error> {
    let mut input = tempfile::tempfile().map_err(git_log_failure)?;
    if positive_refs.is_empty() && hidden_refs.is_empty() {
        writeln!(input, "{DEFAULT_LOG_REVISION}").map_err(git_log_failure)?;
    }
    for reference in positive_refs {
        writeln!(input, "{reference}").map_err(git_log_failure)?;
    }
    for reference in hidden_refs {
        writeln!(input, "^{reference}").map_err(git_log_failure)?;
    }
    input.rewind().map_err(git_log_failure)?;
    Ok(input)
}

fn git_log_failure(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: GIT_LOG_OPERATION, detail: error.to_string() }
}

fn git_log_rejected(stderr: &[u8]) -> Error {
    let detail = String::from_utf8_lossy(stderr).trim().to_owned();
    crate::command_failure::classify_git_failure(
        &detail,
        Error::Git { operation: GIT_LOG_OPERATION, detail: detail.clone() },
    )
}

pub fn render_stock_log(
    repo_path: &str,
    options: StockLogOptions<'_>,
    positive_refs: &[String],
    hidden_refs: &[String],
    filter: &LogFilter,
    environment: crate::GitEnvironmentPolicy,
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
    start.checked_add(commits.len()).ok_or_else(|| invalid("log rendering overflow"))?;
    let repo = open_repository(repo_path)?;
    let mut options = vec!["--no-decorate".to_owned()];
    if oneline {
        options.push("--oneline".to_owned());
    }
    if !graph {
        options.push(NO_WALK_OPTION.to_owned());
        let command =
            git_log_command(&repo, &options, commits, &[], &LogFilter::default(), environment)?;
        return render_log_slice(command, commits, 0, graph, oneline);
    }
    options.extend(["--graph".to_owned(), TOPO_ORDER_OPTION.to_owned()]);
    let command =
        git_log_command(&repo, &options, positive_refs, hidden_refs, filter, environment)?;
    render_log_slice(command, commits, start, graph, oneline)
}

pub struct RenderedGraphPage {
    pub text: String,
    pub resolved_parents: Vec<Vec<String>>,
    pub selection_steps: usize,
}

pub struct GraphRenderState {
    snapshot_id: String,
    position: StreamedLogPosition,
}

pub fn capture_graph_render_state(
    repo_path: &str,
    cursor: Option<&GraphCursor>,
) -> Result<Option<GraphRenderState>, Error> {
    let Some(cursor) = cursor else { return Ok(None) };
    let repo = open_repository(repo_path)?;
    let key = streamed_cursor_key(&repo)?;
    let position = decode_streamed_position(&repo, cursor, &cursor.snapshot_id, &key)?;
    Ok(Some(GraphRenderState { snapshot_id: cursor.snapshot_id.clone(), position }))
}

pub fn capture_streamed_log_selection(
    repo_path: &str,
    cursor: &GraphCursor,
) -> Result<(Option<GraphSeedFilter>, Vec<String>), Error> {
    let repo = open_repository(repo_path)?;
    let key = streamed_cursor_key(&repo)?;
    let state = decode_streamed_position(&repo, cursor, &cursor.snapshot_id, &key)?;
    Ok((state.seed_filter, state.positive_refs))
}

pub fn render_graph_page_with_input_state(
    repo_path: &str,
    input: Option<&GraphRenderState>,
    page: &GraphPage,
    oneline: bool,
    hidden_refs: &[String],
    filter: &LogFilter,
    walk: GraphParentWalkOptions,
) -> Result<String, Error> {
    render_graph_page_with_details_from_state(
        repo_path,
        GraphRenderInput::State(input),
        page,
        oneline,
        hidden_refs,
        filter,
        walk,
    )
    .map(|rendered| rendered.text)
}

pub fn render_graph_page(
    repo_path: &str,
    cursor: Option<&GraphCursor>,
    page: &GraphPage,
    oneline: bool,
    hidden_refs: &[String],
    filter: &LogFilter,
    walk: GraphParentWalkOptions,
) -> Result<String, Error> {
    render_graph_page_with_details(repo_path, cursor, page, oneline, hidden_refs, filter, walk)
        .map(|rendered| rendered.text)
}

pub fn render_graph_page_with_details(
    repo_path: &str,
    cursor: Option<&GraphCursor>,
    page: &GraphPage,
    oneline: bool,
    hidden_refs: &[String],
    filter: &LogFilter,
    walk: GraphParentWalkOptions,
) -> Result<RenderedGraphPage, Error> {
    render_graph_page_with_details_from_state(
        repo_path,
        GraphRenderInput::Cursor(cursor),
        page,
        oneline,
        hidden_refs,
        filter,
        walk,
    )
}

fn render_graph_page_with_details_from_state(
    repo_path: &str,
    source: GraphRenderInput<'_>,
    page: &GraphPage,
    oneline: bool,
    hidden_refs: &[String],
    filter: &LogFilter,
    walk: GraphParentWalkOptions,
) -> Result<RenderedGraphPage, Error> {
    let mut selection_steps = 0;
    let repo = open_repository(repo_path)?;
    let (captured, input) = match source {
        GraphRenderInput::Cursor(Some(cursor)) => {
            if cursor.snapshot_id != page.snapshot_id {
                return Err(rejected(cursor, "graph page snapshot changed"));
            }
            let key = streamed_cursor_key(&repo)?;
            (
                Some(GraphRenderState {
                    snapshot_id: cursor.snapshot_id.clone(),
                    position: decode_streamed_position(&repo, cursor, &page.snapshot_id, &key)?,
                }),
                None,
            )
        }
        GraphRenderInput::Cursor(None) => (None, None),
        GraphRenderInput::State(input) => (None, input),
    };
    let input = input.or(captured.as_ref());
    if input.is_some_and(|input| input.snapshot_id != page.snapshot_id) {
        return Err(invalid("graph page snapshot changed"));
    }
    let mut graph = input.map_or_else(TextGraph::default, |input| {
        TextGraph::resume(if oneline {
            &input.position.text_graph
        } else {
            &input.position.medium_text_graph
        })
    });
    let mut text = String::new();
    let next_graph_commit = if let Some(cursor) = &page.next_cursor {
        let key = streamed_cursor_key(&repo)?;
        decode_streamed_position(&repo, cursor, &page.snapshot_id, &key)?.next_graph_commit
    } else {
        None
    };
    let parent_rows = page.nodes.iter().map(|node| node.parents.clone()).collect::<Vec<_>>();
    let visible_parents = visible_graph_parents_batch(
        &repo,
        &parent_rows,
        hidden_refs,
        filter,
        walk,
        &mut selection_steps,
    )?;
    let commits = page.nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>();
    let bodies = render_batched_log_bodies(&repo, &commits, oneline, walk.environment)?;
    for (index, ((node, parents), body)) in
        page.nodes.iter().zip(&visible_parents).zip(&bodies).enumerate()
    {
        let parents = parents
            .iter()
            .filter(|parent| node.parents.contains(parent))
            .cloned()
            .collect::<Vec<_>>();
        graph.update(&node.sha, &parents)?;
        if !oneline && (index > 0 || input.is_some()) {
            let separator = graph.separator_line()?;
            if index > 0 {
                push_graph_line(&mut text, &separator, "")?;
            }
        }
        let mut lines = body.lines();
        let first = lines.next().ok_or_else(|| invalid("log rendering has no commit line"))?;
        let commit_prefix = loop {
            let line = graph.next_line()?;
            if line.is_commit {
                break line.prefix;
            }
            push_graph_line(&mut text, &line.prefix, "")?;
        };
        push_graph_line(&mut text, &commit_prefix, first)?;
        for line in lines {
            push_graph_line(&mut text, &graph.next_line()?.prefix, line)?;
        }
        while !graph.is_finished() {
            push_graph_line(&mut text, &graph.next_line()?.prefix, "")?;
        }
    }
    if !oneline && page.has_more && !page.nodes.is_empty() {
        let mut next =
            next_graph_commit.ok_or_else(|| invalid("graph page has no following commit"))?;
        let next_oid = crate::validation::validated_oid(&next.sha)?;
        let next_commit =
            repo.find_commit(next_oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
        let raw_parents = next_commit.parent_ids().map(|oid| oid.to_string()).collect::<Vec<_>>();
        next.parents.retain(|parent| raw_parents.contains(parent));
        let mut lookahead = graph.clone();
        lookahead.update(&next.sha, &next.parents)?;
        push_graph_line(&mut text, &lookahead.separator_line()?, "")?;
    }
    Ok(RenderedGraphPage { text, resolved_parents: visible_parents, selection_steps })
}

fn visible_graph_parents_batch(
    repo: &Repository,
    parent_rows: &[Vec<String>],
    hidden_refs: &[String],
    filter: &LogFilter,
    walk: GraphParentWalkOptions,
    selection_steps: &mut usize,
) -> Result<Vec<Vec<String>>, Error> {
    let deadline = walk.deadline()?;
    if hidden_refs.is_empty() && filter == &LogFilter::default() {
        check_graph_parent_deadline(deadline)?;
        return Ok(parent_rows
            .iter()
            .map(|row| {
                let mut visible = Vec::new();
                for parent in row {
                    if !visible.contains(parent) {
                        visible.push(parent.clone());
                    }
                }
                visible
            })
            .collect());
    }
    let parent_set = parent_rows.iter().flatten().cloned().collect::<HashSet<_>>();
    let mut parents = parent_set.iter().cloned().collect::<Vec<_>>();
    parents.sort();
    if parents.is_empty() {
        check_graph_parent_deadline(deadline)?;
        return Ok(parent_rows.iter().map(|_| Vec::new()).collect());
    }
    let options = [
        NO_WALK_OPTION.to_owned(),
        OID_RECORD_FORMAT.to_owned(),
        NO_COMMIT_HEADER_OPTION.to_owned(),
    ];
    let command = git_rev_list_command(repo, &options, &parents, &[], filter, walk.environment)?;
    let mut stream = GitLogStream::spawn(command)?;
    let selected = (|| -> Result<HashSet<String>, Error> {
        let mut selected = HashSet::new();
        let mut line = Vec::new();
        while stream.read_line_before(&mut line, deadline)? {
            *selection_steps += 1;
            let sha = std::str::from_utf8(&line).map_err(git_log_failure)?.trim_end();
            crate::validation::validated_oid(sha)?;
            if !parent_set.contains(sha) {
                return Err(invalid("filtered graph selected a commit outside the page parents"));
            }
            selected.insert(sha.to_owned());
        }
        Ok(selected)
    })();
    let selected = match selected {
        Ok(selected) => {
            stream.finish()?;
            selected
        }
        Err(error) => {
            stream.stop()?;
            return Err(error);
        }
    };
    let hidden_tips = hidden_refs
        .iter()
        .map(|reference| {
            if reference.starts_with("refs/") {
                repo.find_reference(reference)
                    .and_then(|resolved| resolved.peel_to_commit())
                    .map(|commit| commit.id())
                    .map_err(|error| git_err(PAGE_OPERATION, error))
            } else {
                let oid = crate::validation::validated_oid(reference)?;
                repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
                Ok(oid)
            }
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut visible_parents = selected
        .into_iter()
        .map(|parent| Ok((crate::validation::validated_oid(&parent)?, parent)))
        .collect::<Result<HashMap<_, _>, Error>>()?;
    let hidden_tip_set = hidden_tips.iter().copied().collect::<HashSet<_>>();
    visible_parents.retain(|oid, _| !hidden_tip_set.contains(oid));
    if !visible_parents.is_empty() && !hidden_tips.is_empty() {
        let mut pending = hidden_tips.into_iter().rev().collect::<Vec<_>>();
        let mut visited = HashSet::new();
        let mut missing_ancestor = None;
        while let Some(oid) = pending.pop() {
            check_graph_parent_deadline(deadline)?;
            if !visited.insert(oid) {
                continue;
            }
            visible_parents.remove(&oid);
            if visible_parents.is_empty() {
                break;
            }
            match repo.find_commit(oid) {
                Ok(commit) => pending.extend(commit.parent_ids().rev()),
                Err(error) if error.code() == ErrorCode::NotFound => {
                    if missing_ancestor.is_none() {
                        missing_ancestor = Some(git_err(PAGE_OPERATION, error));
                    }
                }
                Err(error) => {
                    check_graph_parent_deadline(deadline)?;
                    return Err(git_err(PAGE_OPERATION, error));
                }
            }
        }
        check_graph_parent_deadline(deadline)?;
        if let Some(error) = missing_ancestor.filter(|_| !visible_parents.is_empty()) {
            return Err(error);
        }
    }
    check_graph_parent_deadline(deadline)?;
    let visible_parent_set = visible_parents.into_values().collect::<HashSet<_>>();
    Ok(parent_rows
        .iter()
        .map(|row| {
            let mut visible = Vec::new();
            for parent in row {
                if visible_parent_set.contains(parent) && !visible.contains(parent) {
                    visible.push(parent.clone());
                }
            }
            visible
        })
        .collect())
}

fn check_graph_parent_deadline(deadline: Option<Instant>) -> Result<(), Error> {
    if deadline.is_some_and(|limit| Instant::now() >= limit) {
        return Err(invalid("filtered graph parent exceeds the page time budget"));
    }
    Ok(())
}

fn render_batched_log_bodies(
    repo: &Repository,
    commits: &[String],
    oneline: bool,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    if commits.is_empty() {
        return Ok(Vec::new());
    }
    let mut options = vec!["--no-decorate".to_owned(), NO_WALK_OPTION.to_owned(), "-z".to_owned()];
    if oneline {
        options.push("--oneline".to_owned());
    }
    let command =
        git_log_command(repo, &options, commits, &[], &LogFilter::default(), environment)?;
    let mut stream = GitLogStream::spawn(command)?;
    let bodies = read_batched_log_bodies(&mut stream, commits, oneline);
    match bodies {
        Ok(bodies) => {
            stream.finish()?;
            Ok(bodies)
        }
        Err(error) => {
            stream.stop()?;
            Err(error)
        }
    }
}

fn read_batched_log_bodies(
    stream: &mut GitLogStream,
    commits: &[String],
    oneline: bool,
) -> Result<Vec<String>, Error> {
    let mut bodies = Vec::with_capacity(commits.len());
    let mut bytes = 0;
    for commit in commits {
        let mut buffer = Vec::new();
        let read = stream
            .reader
            .by_ref()
            .take((MAX_RENDERED_LOG_BYTES + 1) as u64)
            .read_until(RECORD_TERMINATOR, &mut buffer)
            .map_err(git_log_failure)?;
        if read == 0 || buffer.len() > MAX_RENDERED_LOG_BYTES {
            return Err(invalid("log rendering omits a selected commit"));
        }
        if buffer.last() == Some(&RECORD_TERMINATOR) {
            buffer.pop();
        }
        let mut body = String::from_utf8(buffer).map_err(git_log_failure)?;
        let first =
            body.lines().next().ok_or_else(|| invalid("log rendering has no commit line"))?;
        let token = log_commit_token(first, false, oneline)
            .ok_or_else(|| invalid("log rendering has no commit token"))?;
        if !commit_token_matches(token, commit, oneline) {
            return Err(invalid("log rendering diverges from the page commits"));
        }
        if !body.ends_with('\n') {
            body.push('\n');
        }
        bytes += body.len();
        if bytes > MAX_RENDERED_LOG_BYTES {
            return Err(invalid("rendered log exceeds the remote response budget"));
        }
        bodies.push(body);
    }
    Ok(bodies)
}

fn push_graph_line(text: &mut String, prefix: &str, line: &str) -> Result<(), Error> {
    if text.len() + prefix.len() + line.len() + 1 > MAX_RENDERED_LOG_BYTES {
        return Err(invalid("rendered log exceeds the remote response budget"));
    }
    text.push_str(prefix);
    text.push_str(line);
    text.push('\n');
    Ok(())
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
            if complete { Ok(text) } else { Err(invalid("log rendering omits a selected commit")) }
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
    let mut matched: usize = 0;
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
    if oneline { commit.starts_with(token) } else { token == commit }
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
            .stdout(Stdio::piped())
            .stderr(stderr.try_clone().map_err(git_log_failure)?)
            .spawn()
            .map_err(|error| spawn_error(GIT_LOG_OPERATION, &error))?;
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

    fn read_line_before(
        &mut self,
        buffer: &mut Vec<u8>,
        deadline: Option<Instant>,
    ) -> Result<bool, Error> {
        let Some(deadline) = deadline else {
            return self.read_line(buffer);
        };
        #[cfg(unix)]
        {
            buffer.clear();
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(invalid("filtered graph parent exceeds the page time budget"));
                }
                if self.reader.buffer().is_empty() {
                    let timeout = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
                    let mut descriptor = libc::pollfd {
                        fd: self.reader.get_ref().as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
                    if ready == 0 {
                        return Err(invalid("filtered graph parent exceeds the page time budget"));
                    }
                    if ready < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(git_log_failure(error));
                    }
                }
                let chunk = self.reader.fill_buf().map_err(git_log_failure)?;
                if chunk.is_empty() {
                    return Ok(!buffer.is_empty());
                }
                let length = chunk
                    .iter()
                    .position(|byte| *byte == LINE_TERMINATOR)
                    .map_or(chunk.len(), |index| index + 1);
                buffer.extend_from_slice(&chunk[..length]);
                self.reader.consume(length);
                if buffer.len() > MAX_RENDERED_LOG_BYTES {
                    return Err(invalid("rendered log exceeds the remote response budget"));
                }
                if buffer.last() == Some(&LINE_TERMINATOR) {
                    return Ok(true);
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = deadline;
            self.read_line(buffer)
        }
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
        Read::by_ref(&mut self.stderr)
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

#[derive(Clone, Copy)]
enum Scan {
    Continue,
    Stop,
}

#[derive(Clone, Copy)]
enum TopoPhase {
    Root,
    Stacked(usize),
}

enum PagePlan {
    Dated(DatedWalk),
    Topo { stack: Vec<String>, root: bool },
    Replay,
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

    fn oids(&self) -> Vec<String> {
        self.order.values().map(Oid::to_string).collect()
    }
}

impl ResumeWalk {
    fn is_well_formed(&self) -> bool {
        match self {
            Self::Dated(dated) => {
                well_formed_commits(&dated.queue)
                    && dated.seen.len() <= MAX_DATED_SEEN_COMMITS
                    && dated.seen.iter().all(|(oid, _)| crate::validation::is_canonical_oid(oid))
                    && dated.roots.len() <= MAX_ROOT_ASSOCIATIONS
                    && dated.roots.iter().map(|(_, roots)| roots.len()).sum::<usize>()
                        <= MAX_ROOT_ASSOCIATIONS
                    && dated.roots.iter().all(|(oid, roots)| {
                        crate::validation::is_canonical_oid(oid)
                            && roots.iter().all(|root| crate::validation::is_canonical_oid(root))
                    })
            }
            Self::Topo(topo) => well_formed_commits(&topo.stack),
            Self::Replay => true,
        }
    }
}

fn well_formed_commits(commits: &[String]) -> bool {
    !commits.is_empty()
        && commits.len() <= MAX_FRONTIER_COMMITS
        && commits.iter().all(|oid| crate::validation::is_canonical_oid(oid))
}

impl PagePlan {
    fn for_position(walk: &LogWalk<'_>, position: &StreamedLogPosition) -> Result<Self, Error> {
        if walk.filter.until.is_some() {
            return Ok(Self::Replay);
        }
        match (position.index, &position.walk, walk.graph) {
            (0, _, false) => {
                let mut unique = HashSet::new();
                let queue = walk
                    .starts
                    .iter()
                    .filter(|start| unique.insert(start.as_str()))
                    .cloned()
                    .collect();
                Ok(Self::Dated(DatedWalk { queue, seen: Vec::new(), roots: Vec::new() }))
            }
            (0, _, true) => Ok(Self::Topo { stack: Vec::new(), root: true }),
            (_, Some(ResumeWalk::Dated(dated)), false) => Ok(Self::Dated(dated.clone())),
            (_, Some(ResumeWalk::Topo(topo)), true) => {
                Ok(Self::Topo { stack: topo.stack.clone(), root: false })
            }
            (_, Some(ResumeWalk::Replay), _) => Ok(Self::Replay),
            _ => Err(unresumable(walk.snapshot_id, MISSING_WALK_STATE)),
        }
    }
}

fn topo_phases(stack: &[String], root: bool) -> Vec<TopoPhase> {
    if root {
        vec![TopoPhase::Root]
    } else {
        (0..stack.len()).rev().map(TopoPhase::Stacked).collect()
    }
}

fn phase_bounds<'a>(
    starts: &'a [String],
    stack: &'a [String],
    phase: TopoPhase,
) -> Result<(&'a [String], &'a [String]), Error> {
    match phase {
        TopoPhase::Root => Ok((starts, &[])),
        TopoPhase::Stacked(index) => {
            let (lower, rest) = stack
                .split_at_checked(index)
                .ok_or_else(|| invalid("topological phase exceeds the walk stack"))?;
            let tip = rest.get(..1).ok_or_else(|| invalid("topological phase has no tip"))?;
            Ok((tip, lower))
        }
    }
}

fn phase_negatives(hidden: &[String], lower: &[String]) -> Vec<String> {
    hidden.iter().chain(lower).cloned().collect()
}

fn since_filter(filter: &LogFilter) -> LogFilter {
    LogFilter { since: filter.since.clone(), paths: filter.paths.clone(), ..LogFilter::default() }
}

fn dated_seen(state: &DatedWalk) -> Result<HashMap<Oid, i64>, Error> {
    state
        .seen
        .iter()
        .map(|(oid, time)| Ok((crate::validation::validated_oid(oid)?, *time)))
        .collect()
}

fn scan_walk_records<F, V>(command: Command, checkpoint: &mut F, mut visit: V) -> Result<(), Error>
where
    F: FnMut() -> Result<(), Error>,
    V: FnMut(Oid, i64, Vec<Oid>) -> Result<Scan, Error>,
{
    let mut stream = GitLogStream::spawn(command)?;
    match read_walk_records(&mut stream, checkpoint, &mut visit) {
        Ok(Scan::Stop) => stream.stop(),
        Ok(Scan::Continue) => stream.finish(),
        Err(error) => {
            stream.stop()?;
            Err(error)
        }
    }
}

fn log_commit_records_window<F>(
    walk: &LogWalk<'_>,
    starts: &[String],
    count: usize,
    checkpoint: &mut F,
) -> Result<Vec<(Oid, i64, Vec<Oid>)>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    if starts.is_empty() && !walk.hidden.is_empty() {
        return Ok(Vec::new());
    }
    let command = git_rev_list_command(
        walk.repo,
        &[
            WALK_RECORD_FORMAT.to_owned(),
            NO_COMMIT_HEADER_OPTION.to_owned(),
            format!("--max-count={count}"),
        ],
        starts,
        walk.hidden,
        walk.filter,
        walk.environment,
    )?;
    let mut records = Vec::new();
    scan_walk_records(command, checkpoint, |oid, time, parents| {
        records.push((oid, time, parents));
        Ok(Scan::Continue)
    })?;
    Ok(records)
}

fn read_walk_records<F, V>(
    stream: &mut GitLogStream,
    checkpoint: &mut F,
    visit: &mut V,
) -> Result<Scan, Error>
where
    F: FnMut() -> Result<(), Error>,
    V: FnMut(Oid, i64, Vec<Oid>) -> Result<Scan, Error>,
{
    let mut buffer = Vec::new();
    while stream.read_line(&mut buffer)? {
        checkpoint()?;
        let (oid, time, parents) = parse_walk_record(&buffer)?;
        if let Scan::Stop = visit(oid, time, parents)? {
            return Ok(Scan::Stop);
        }
    }
    Ok(Scan::Continue)
}

struct DatedScan<'a> {
    snapshot_id: &'a str,
    seen: HashMap<Oid, i64>,
    roots: HashMap<Oid, HashSet<Oid>>,
    queue: WalkQueue,
    known: HashSet<Oid>,
    last: Oid,
    has_more: bool,
    popped: Vec<(Oid, i64, Vec<Oid>)>,
    boundary: Option<Vec<String>>,
}

impl<'a> DatedScan<'a> {
    fn new(
        snapshot_id: &'a str,
        state: &DatedWalk,
        last: Oid,
        has_more: bool,
    ) -> Result<Self, Error> {
        let seen = dated_seen(state)?;
        let roots = state
            .roots
            .iter()
            .map(|(oid, roots)| {
                let oid = crate::validation::validated_oid(oid)?;
                let roots = if roots.is_empty() {
                    HashSet::from([oid])
                } else {
                    roots
                        .iter()
                        .map(|root| crate::validation::validated_oid(root))
                        .collect::<Result<HashSet<_>, _>>()?
                };
                Ok((oid, roots))
            })
            .collect::<Result<HashMap<_, _>, Error>>()?;
        let mut queue = WalkQueue::default();
        let mut known = seen.keys().copied().collect::<HashSet<_>>();
        for start in &state.queue {
            let oid = crate::validation::validated_oid(start)?;
            queue.push(oid);
            known.insert(oid);
        }
        Ok(Self {
            snapshot_id,
            seen,
            roots,
            queue,
            known,
            last,
            has_more,
            popped: Vec::new(),
            boundary: None,
        })
    }

    fn visit(&mut self, oid: Oid, time: i64, parents: Vec<Oid>) -> Result<Scan, Error> {
        if self.seen.contains_key(&oid) {
            self.queue.remove(&oid);
            for parent in &parents {
                if self.known.insert(*parent) {
                    self.queue.push(*parent);
                }
            }
            return Ok(Scan::Continue);
        }
        if !self.queue.remove(&oid) {
            return Err(unresumable(self.snapshot_id, UNKNOWN_WALK_RECORD));
        }
        for parent in &parents {
            if self.known.insert(*parent) {
                self.queue.push(*parent);
            }
        }
        self.popped.push((oid, time, parents));
        if oid != self.last {
            return Ok(Scan::Continue);
        }
        self.boundary = Some(self.queue.oids());
        Ok(Scan::Stop)
    }

    fn resume<F>(self, repo: &Repository, checkpoint: &mut F) -> Result<Option<ResumeWalk>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let queue = self.boundary.ok_or_else(|| unresumable(self.snapshot_id, WALK_INCOMPLETE))?;
        if !self.has_more {
            return Ok(None);
        }
        if queue.len() > MAX_FRONTIER_COMMITS {
            return Ok(Some(ResumeWalk::Replay));
        }
        let frontier = queue
            .iter()
            .map(|oid| crate::validation::validated_oid(oid))
            .collect::<Result<Vec<_>, _>>()?;
        let frontier_members = frontier.iter().copied().collect::<HashSet<_>>();
        let Some(ancestry) = popped_frontier_ancestry(&self.popped, &frontier_members) else {
            return Ok(Some(ResumeWalk::Replay));
        };
        let candidates = self
            .seen
            .into_iter()
            .chain(self.popped.iter().map(|(oid, time, _)| (*oid, *time)))
            .filter(|(oid, _)| {
                ancestry.get(oid).is_none_or(|members| members.len() < frontier_members.len())
            })
            .collect::<Vec<_>>();
        let mut roots = self.roots;
        let mut root_cache = roots
            .iter()
            .map(|(oid, values)| (*oid, Arc::new(values.clone())))
            .collect::<HashMap<_, _>>();
        let mut root_steps = 0;
        let mut frontier_merge_parents = HashSet::new();
        let mut merge_parents = HashMap::new();
        let popped_parents = self
            .popped
            .iter()
            .flat_map(|(_, _, parents)| parents.iter().copied())
            .collect::<HashSet<_>>();
        if repo.is_shallow() {
            roots.clear();
        } else if !candidates.is_empty() || !roots.is_empty() {
            for (oid, _, parents) in &self.popped {
                if parents.len() == 1 {
                    if let Some(values) = roots.get(oid).cloned() {
                        roots.entry(parents[0]).or_insert_with(|| values.clone());
                        root_cache.entry(parents[0]).or_insert_with(|| Arc::new(values));
                    }
                } else if parents.len() > 1 {
                    for parent in parents {
                        if let hash_map::Entry::Vacant(entry) = roots.entry(*parent) {
                            let Some(found) = commit_roots(
                                repo,
                                *parent,
                                &mut root_cache,
                                &mut merge_parents,
                                &mut root_steps,
                                checkpoint,
                            )?
                            else {
                                return Ok(Some(ResumeWalk::Replay));
                            };
                            entry.insert(found);
                            if roots.len().is_multiple_of(ROOT_CURSOR_BUDGET_CHECK_INTERVAL)
                                && !rooted_cursor_fits(&queue, &roots)?
                            {
                                return Ok(Some(ResumeWalk::Replay));
                            }
                        }
                    }
                }
            }
            for oid in frontier.iter().copied().chain(candidates.iter().map(|(oid, _)| *oid)) {
                if let hash_map::Entry::Vacant(entry) = roots.entry(oid) {
                    let Some(found) = commit_roots(
                        repo,
                        oid,
                        &mut root_cache,
                        &mut merge_parents,
                        &mut root_steps,
                        checkpoint,
                    )?
                    else {
                        return Ok(Some(ResumeWalk::Replay));
                    };
                    entry.insert(found);
                    if roots.len().is_multiple_of(ROOT_CURSOR_BUDGET_CHECK_INTERVAL)
                        && !rooted_cursor_fits(&queue, &roots)?
                    {
                        return Ok(Some(ResumeWalk::Replay));
                    }
                }
            }
            for oid in &frontier {
                let parents = if let Some(parents) = merge_parents.remove(oid) {
                    parents
                } else if popped_parents.contains(oid) {
                    let commit =
                        repo.find_commit(*oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
                    commit.parent_ids().collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                if parents.len() > 1 {
                    for parent in parents {
                        frontier_merge_parents.insert(parent);
                        if let hash_map::Entry::Vacant(entry) = roots.entry(parent) {
                            let Some(found) = commit_roots(
                                repo,
                                parent,
                                &mut root_cache,
                                &mut merge_parents,
                                &mut root_steps,
                                checkpoint,
                            )?
                            else {
                                return Ok(Some(ResumeWalk::Replay));
                            };
                            entry.insert(found);
                            if roots.len().is_multiple_of(ROOT_CURSOR_BUDGET_CHECK_INTERVAL)
                                && !rooted_cursor_fits(&queue, &roots)?
                            {
                                return Ok(Some(ResumeWalk::Replay));
                            }
                        }
                    }
                }
            }
        }
        let mut frontier_root_members: HashMap<Oid, usize> = HashMap::new();
        for root in frontier.iter().filter_map(|oid| roots.get(oid)).flatten() {
            *frontier_root_members.entry(*root).or_default() += 1;
        }
        let unknown_frontier_roots =
            frontier.iter().any(|oid| roots.get(oid).is_none_or(HashSet::is_empty));
        let wanted = candidates
            .iter()
            .filter(|(oid, _)| {
                unknown_frontier_roots
                    || roots.get(oid).is_none_or(|candidate_roots| {
                        candidate_roots.is_empty()
                            || candidate_roots.iter().any(|root| {
                                let ancestors = ancestry
                                    .get(oid)
                                    .into_iter()
                                    .flatten()
                                    .filter(|member| {
                                        roots
                                            .get(*member)
                                            .is_some_and(|values| values.contains(root))
                                    })
                                    .count();
                                frontier_root_members
                                    .get(root)
                                    .is_some_and(|count| *count > ancestors)
                            })
                    })
            })
            .map(|(oid, _)| *oid)
            .collect::<HashSet<_>>();
        let reachable = match frontier_reachable(repo, &frontier, wanted, checkpoint)? {
            Some(reachable) => reachable,
            None => return Ok(Some(ResumeWalk::Replay)),
        };
        let seen =
            candidates.into_iter().filter(|(oid, _)| reachable.contains(oid)).collect::<Vec<_>>();
        if seen.len() > MAX_DATED_SEEN_COMMITS {
            return Ok(Some(ResumeWalk::Replay));
        }
        let mut retained = frontier
            .iter()
            .copied()
            .chain(seen.iter().map(|(oid, _)| *oid))
            .collect::<HashSet<_>>();
        retained.extend(frontier_merge_parents);
        let mut retained_roots = if roots.is_empty() {
            Vec::new()
        } else {
            retained
                .into_iter()
                .map(|oid| {
                    let values = roots
                        .remove(&oid)
                        .ok_or_else(|| invalid("dated walk lost ancestry roots"))?;
                    let mut values = if values.len() == 1 && values.contains(&oid) {
                        Vec::new()
                    } else {
                        values.into_iter().map(|root| root.to_string()).collect::<Vec<_>>()
                    };
                    values.sort();
                    Ok((oid.to_string(), values))
                })
                .collect::<Result<Vec<_>, Error>>()?
        };
        if retained_roots.len() > MAX_ROOT_ASSOCIATIONS
            || retained_roots.iter().map(|(_, values)| values.len()).sum::<usize>()
                > MAX_ROOT_ASSOCIATIONS
        {
            return Ok(Some(ResumeWalk::Replay));
        }
        retained_roots.sort_by(|left, right| left.0.cmp(&right.0));
        let dated = DatedWalk {
            queue,
            seen: seen.into_iter().map(|(oid, time)| (oid.to_string(), time)).collect(),
            roots: retained_roots,
        };
        if !rooted_cursor_fits_dated(&dated)? {
            return Ok(Some(ResumeWalk::Replay));
        }
        Ok(Some(ResumeWalk::Dated(dated)))
    }
}

fn rooted_cursor_fits(queue: &[String], roots: &HashMap<Oid, HashSet<Oid>>) -> Result<bool, Error> {
    let entries = roots
        .iter()
        .map(|(oid, values)| {
            let values = if values.len() == 1 && values.contains(oid) {
                Vec::new()
            } else {
                values.iter().map(Oid::to_string).collect()
            };
            (oid.to_string(), values)
        })
        .collect::<Vec<_>>();
    rooted_cursor_fits_dated(&DatedWalk { queue: queue.to_vec(), seen: Vec::new(), roots: entries })
}

fn rooted_cursor_fits_dated(dated: &DatedWalk) -> Result<bool, Error> {
    let position = StreamedLogPosition {
        index: MAX_NODES,
        seed_filter: None,
        positive_refs: Vec::new(),
        lanes: Vec::new(),
        text_graph: TextGraphState::default(),
        medium_text_graph: TextGraphState::default(),
        next_graph_commit: None,
        walk: Some(ResumeWalk::Dated(dated.clone())),
    };
    Ok(encoded_size(&position)? <= MAX_WALK_STATE_BYTES)
}

fn popped_frontier_ancestry(
    popped: &[(Oid, i64, Vec<Oid>)],
    frontier: &HashSet<Oid>,
) -> Option<HashMap<Oid, HashSet<Oid>>> {
    let popped_parents = popped
        .iter()
        .map(|(oid, _, parents)| (*oid, parents.as_slice()))
        .collect::<HashMap<_, _>>();
    let mut ancestry: HashMap<Oid, HashSet<Oid>> = HashMap::new();
    let mut entries = 0;
    for (start, _, parents) in popped {
        let mut pending = vec![(*start, parents.as_slice(), false)];
        while let Some((oid, parents, expanded)) = pending.pop() {
            if ancestry.contains_key(&oid) {
                continue;
            }
            if expanded {
                let mut members = HashSet::new();
                for parent in parents {
                    if frontier.contains(parent) {
                        members.insert(*parent);
                    }
                    members.extend(ancestry.get(parent).into_iter().flatten().copied());
                }
                entries += members.len();
                if entries > MAX_NODES {
                    return None;
                }
                ancestry.insert(oid, members);
                continue;
            }
            pending.push((oid, parents, true));
            pending.extend(
                parents.iter().filter(|parent| !ancestry.contains_key(*parent)).filter_map(
                    |parent| {
                        popped_parents
                            .get(parent)
                            .map(|grandparents| (*parent, *grandparents, false))
                    },
                ),
            );
        }
    }
    Some(ancestry)
}

fn commit_roots<F>(
    repo: &Repository,
    tip: Oid,
    cache: &mut HashMap<Oid, Arc<HashSet<Oid>>>,
    merge_parents: &mut HashMap<Oid, Vec<Oid>>,
    steps: &mut usize,
    checkpoint: &mut F,
) -> Result<Option<HashSet<Oid>>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut pending: Vec<(Oid, Option<Vec<Oid>>)> = vec![(tip, None)];
    while let Some((oid, parents)) = pending.pop() {
        if cache.contains_key(&oid) {
            continue;
        }
        if let Some(parents) = parents {
            let roots = match parents.as_slice() {
                [] => Arc::new(HashSet::from([oid])),
                [parent] => Arc::clone(
                    cache.get(parent).ok_or_else(|| invalid("commit root walk lost a parent"))?,
                ),
                _ => {
                    let mut roots = HashSet::new();
                    for parent in parents {
                        let parent_roots = cache
                            .get(&parent)
                            .ok_or_else(|| invalid("commit root walk lost a parent"))?;
                        roots.extend(parent_roots.iter().copied());
                    }
                    Arc::new(roots)
                }
            };
            cache.insert(oid, roots);
            continue;
        }
        checkpoint()?;
        if *steps >= MAX_NODES {
            return Ok(None);
        }
        *steps += 1;
        let commit = repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
        let parents = commit.parent_ids().collect::<Vec<_>>();
        if parents.len() > 1 {
            merge_parents.insert(oid, parents.clone());
        }
        pending.push((oid, Some(parents.clone())));
        pending.extend(parents.into_iter().rev().map(|parent| (parent, None)));
    }
    let roots = cache.get(&tip).ok_or_else(|| invalid("commit root walk lost its tip"))?;
    Ok(Some(roots.as_ref().clone()))
}

fn frontier_reachable<F>(
    repo: &Repository,
    frontier: &[Oid],
    mut wanted: HashSet<Oid>,
    checkpoint: &mut F,
) -> Result<Option<HashSet<Oid>>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut reachable = HashSet::new();
    if wanted.is_empty() {
        return Ok(Some(reachable));
    }
    let mut revwalk = repo.revwalk().map_err(|error| git_err(PAGE_OPERATION, error))?;
    for tip in frontier {
        revwalk.push(*tip).map_err(|error| git_err(PAGE_OPERATION, error))?;
    }
    for (index, oid) in revwalk.enumerate() {
        if index.is_multiple_of(CHECKPOINT_INTERVAL) {
            checkpoint()?;
        }
        if index >= MAX_NODES {
            return Ok(None);
        }
        let oid = oid.map_err(|error| git_err(PAGE_OPERATION, error))?;
        if wanted.remove(&oid) {
            reachable.insert(oid);
            if wanted.is_empty() {
                break;
            }
        }
    }
    Ok(Some(reachable))
}

fn advance_dated<F>(
    walk: &LogWalk<'_>,
    state: &DatedWalk,
    last: Oid,
    has_more: bool,
    checkpoint: &mut F,
) -> Result<Option<ResumeWalk>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut scan = DatedScan::new(walk.snapshot_id, state, last, has_more)?;
    let command = git_rev_list_command(
        walk.repo,
        &[WALK_RECORD_FORMAT.to_owned(), NO_COMMIT_HEADER_OPTION.to_owned()],
        &state.queue,
        walk.hidden,
        &since_filter(walk.filter),
        walk.environment,
    )?;
    scan_walk_records(command, checkpoint, |oid, time, parents| scan.visit(oid, time, parents))?;
    scan.resume(walk.repo, checkpoint)
}

fn advance_dated_records(
    walk: &LogWalk<'_>,
    state: &DatedWalk,
    records: &[(Oid, i64, Vec<Oid>)],
    last: Oid,
    has_more: bool,
    checkpoint: &mut impl FnMut() -> Result<(), Error>,
) -> Result<Option<ResumeWalk>, Error> {
    let mut scan = DatedScan::new(walk.snapshot_id, state, last, has_more)?;
    for (oid, time, parents) in records {
        if let Scan::Stop = scan.visit(*oid, *time, parents.clone())? {
            break;
        }
    }
    scan.resume(walk.repo, checkpoint)
}

fn phase_records<F>(
    walk: &LogWalk<'_>,
    stack: &[String],
    phase: TopoPhase,
    boundary: Option<Oid>,
    limit: Option<usize>,
    checkpoint: &mut F,
) -> Result<Vec<(Oid, Vec<Oid>)>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let (tips, lower) = phase_bounds(walk.starts, stack, phase)?;
    let mut options = vec![
        WALK_RECORD_FORMAT.to_owned(),
        NO_COMMIT_HEADER_OPTION.to_owned(),
        TOPO_ORDER_OPTION.to_owned(),
    ];
    if let Some(count) = limit {
        options.push(format!("--max-count={count}"));
    }
    let command = git_rev_list_command(
        walk.repo,
        &options,
        tips,
        &phase_negatives(walk.hidden, lower),
        &since_filter(walk.filter),
        walk.environment,
    )?;
    let mut records = Vec::new();
    let mut reached = boundary.is_none();
    scan_walk_records(command, checkpoint, |oid, _, parents| {
        records.push((oid, parents));
        if boundary == Some(oid) {
            reached = true;
            return Ok(Scan::Stop);
        }
        Ok(Scan::Continue)
    })?;
    if !reached {
        return Err(unresumable(walk.snapshot_id, WALK_INCOMPLETE));
    }
    Ok(records)
}

fn redundant_commits(
    repo: &Repository,
    candidates: &[Oid],
    context: &[String],
    environment: crate::GitEnvironmentPolicy,
) -> Result<HashSet<Oid>, Error> {
    if candidates.is_empty() || candidates.len() + context.len() < 2 {
        return Ok(HashSet::new());
    }
    let positive = candidates.iter().map(Oid::to_string).collect::<Vec<_>>();
    let command = git_rev_list_command(
        repo,
        &[
            WALK_RECORD_FORMAT.to_owned(),
            NO_COMMIT_HEADER_OPTION.to_owned(),
            TOPO_ORDER_OPTION.to_owned(),
        ],
        &positive,
        context,
        &LogFilter::default(),
        environment,
    )?;
    let candidate_set = candidates.iter().copied().collect::<HashSet<_>>();
    let mut independent = HashSet::new();
    let mut descendants = HashSet::new();
    scan_walk_records(command, &mut || Ok(()), |oid, _, parents| {
        let has_candidate_descendant = descendants.remove(&oid);
        let is_candidate = candidate_set.contains(&oid);
        if is_candidate && !has_candidate_descendant {
            independent.insert(oid);
        }
        if has_candidate_descendant || is_candidate {
            descendants.extend(parents);
        }
        Ok(Scan::Continue)
    })?;
    Ok(candidates.iter().filter(|oid| !independent.contains(oid)).copied().collect())
}

fn check_phase_overlap(
    walk: &LogWalk<'_>,
    stack: &[String],
    phase: TopoPhase,
    records: &[(Oid, Vec<Oid>)],
) -> Result<(), Error> {
    let (_, lower) = phase_bounds(walk.starts, stack, phase)?;
    let context = phase_negatives(walk.hidden, lower);
    if context.is_empty() {
        return Ok(());
    }
    let members = records.iter().map(|(oid, _)| *oid).collect::<HashSet<_>>();
    let bottom = records
        .iter()
        .filter(|(_, parents)| !parents.iter().any(|parent| members.contains(parent)))
        .map(|(oid, _)| *oid)
        .collect::<Vec<_>>();
    if redundant_commits(walk.repo, &bottom, &context, walk.environment)?.is_empty() {
        Ok(())
    } else {
        Err(unresumable(walk.snapshot_id, PHASE_OVERLAP))
    }
}

fn next_topo_stack(
    walk: &LogWalk<'_>,
    stack: &[String],
    phase: TopoPhase,
    records: &[(Oid, Vec<Oid>)],
) -> Result<TopoWalk, Error> {
    let (_, lower) = phase_bounds(walk.starts, stack, phase)?;
    let mut keys = HashMap::new();
    let mut walked = HashSet::new();
    for (row, (oid, parents)) in records.iter().enumerate() {
        walked.insert(*oid);
        for (slot, parent) in parents.iter().enumerate() {
            keys.insert(*parent, (row, slot));
        }
    }
    let candidates =
        keys.keys().filter(|parent| !walked.contains(*parent)).copied().collect::<Vec<_>>();
    let mut roots = Vec::new();
    if let TopoPhase::Root = phase {
        let mut unique = HashSet::new();
        for start in walk.starts {
            let oid = crate::validation::validated_oid(start)?;
            if !walked.contains(&oid) && !keys.contains_key(&oid) && unique.insert(oid) {
                roots.push(oid);
            }
        }
    }
    let probe = candidates.iter().chain(&roots).copied().collect::<Vec<_>>();
    let redundant = redundant_commits(
        walk.repo,
        &probe,
        &phase_negatives(walk.hidden, lower),
        walk.environment,
    )?;
    let lower_commits = lower
        .iter()
        .map(|oid| crate::validation::validated_oid(oid))
        .collect::<Result<HashSet<_>, _>>()?;
    let retained = |oid: &Oid| !redundant.contains(oid) && !lower_commits.contains(oid);
    let mut keyed = Vec::new();
    for candidate in candidates.into_iter().filter(retained) {
        let key = keys.get(&candidate).ok_or_else(|| invalid("log walk parent has no key"))?;
        keyed.push((*key, candidate));
    }
    keyed.sort_unstable();
    let mut tipped = Vec::new();
    for (order, oid) in roots.into_iter().filter(retained).enumerate() {
        let commit = walk.repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
        tipped.push((std::cmp::Reverse(commit.time().seconds()), order, oid));
    }
    tipped.sort_unstable();
    let next = lower
        .iter()
        .cloned()
        .chain(tipped.into_iter().rev().map(|(_, _, oid)| oid.to_string()))
        .chain(keyed.into_iter().map(|(_, oid)| oid.to_string()))
        .collect::<Vec<_>>();
    if next.is_empty() {
        return Err(unresumable(walk.snapshot_id, WALK_INCOMPLETE));
    }
    Ok(TopoWalk { stack: next })
}

fn phase_record_limit(walk: &LogWalk<'_>, rows: &[usize], phase: usize) -> Option<usize> {
    let window_matches_records = walk.filter.author.is_none() && walk.filter.until.is_none();
    window_matches_records.then(|| rows.iter().filter(|row| **row == phase).count())
}

fn advance_topo<F>(
    walk: &LogWalk<'_>,
    stack: &[String],
    touched: &[TopoPhase],
    rows: &[usize],
    last: Oid,
    has_more: bool,
    checkpoint: &mut F,
) -> Result<Option<ResumeWalk>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let (boundary_phase, consumed) =
        touched.split_last().ok_or_else(|| unresumable(walk.snapshot_id, WALK_INCOMPLETE))?;
    for (index, phase) in consumed.iter().enumerate() {
        let limit = phase_record_limit(walk, rows, index);
        let records = phase_records(walk, stack, *phase, None, limit, checkpoint)?;
        check_phase_overlap(walk, stack, *phase, &records)?;
    }
    let limit = phase_record_limit(walk, rows, consumed.len());
    let records = phase_records(walk, stack, *boundary_phase, Some(last), limit, checkpoint)?;
    check_phase_overlap(walk, stack, *boundary_phase, &records)?;
    if !has_more {
        return Ok(None);
    }
    let next = next_topo_stack(walk, stack, *boundary_phase, &records)?;
    if next.stack.len() > MAX_FRONTIER_COMMITS {
        Ok(Some(ResumeWalk::Replay))
    } else {
        Ok(Some(ResumeWalk::Topo(next)))
    }
}

fn parse_walk_record(buffer: &[u8]) -> Result<(Oid, i64, Vec<Oid>), Error> {
    let line = std::str::from_utf8(buffer).map_err(git_log_failure)?;
    let mut fields =
        line.trim_end_matches(char::from(LINE_TERMINATOR)).split(WALK_RECORD_SEPARATOR);
    let oid = crate::validation::validated_oid(
        fields.next().ok_or_else(|| invalid("log walk record has no commit"))?,
    )?;
    let time_field = fields.next().ok_or_else(|| invalid("log walk record has no commit time"))?;
    let time = if time_field.is_empty() {
        UNFORMATTED_COMMIT_TIME
    } else {
        time_field.parse::<i64>().map_err(git_log_failure)?
    };
    let parents = fields
        .filter(|field| !field.is_empty())
        .map(crate::validation::validated_oid)
        .collect::<Result<Vec<_>, _>>()?;
    Ok((oid, time, parents))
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
            crate::validation::parse_oid(reference)
                .map_err(|_| invalid("invalid hidden commit"))?;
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

struct DesktopGraphSession {
    snapshot: CommitGraphRefSnapshot,
    filter: Option<GraphSeedFilter>,
    pinned_sha: Option<String>,
    inserted: Instant,
    key: [u8; STREAMED_CURSOR_KEY_BYTES],
    positions: HashMap<usize, StreamedLogPosition>,
    position_order: VecDeque<usize>,
    position_bytes: usize,
    reference_bytes: usize,
}

pub struct GraphPageStore {
    sessions: HashMap<String, RetainedSession>,
    desktop_sessions: HashMap<String, DesktopGraphSession>,
    limits: GraphPageLimits,
    portable: bool,
}

impl GraphPageStore {
    pub fn new(limits: GraphPageLimits) -> Result<Self, Error> {
        limits.validate()?;
        Ok(Self {
            sessions: HashMap::new(),
            desktop_sessions: HashMap::new(),
            limits,
            portable: false,
        })
    }

    pub fn new_portable(limits: GraphPageLimits) -> Result<Self, Error> {
        limits.validate()?;
        Ok(Self {
            sessions: HashMap::new(),
            desktop_sessions: HashMap::new(),
            limits,
            portable: true,
        })
    }

    pub fn is_portable(&self) -> bool {
        self.portable
    }

    pub fn retained_log_selection(
        &self,
        cursor: &GraphCursor,
    ) -> Result<(Option<GraphSeedFilter>, Vec<String>), Error> {
        if self.portable {
            return Err(rejected(cursor, "retained log cursor requires a retained store"));
        }
        let retained = self
            .sessions
            .get(&cursor.snapshot_id)
            .filter(|retained| retained.inserted.elapsed() < self.limits.max_age)
            .ok_or_else(|| rejected(cursor, "graph snapshot expired or unknown; reload history"))?;
        if !retained.session.log_exclusions {
            return Err(rejected(cursor, "graph cursor belongs to another history mode"));
        }
        Ok((retained.session.filter.clone(), retained.session.positive_refs.clone()))
    }

    pub fn detached_desktop_graph_store(&self, request: &GraphPageRequest) -> Result<Self, Error> {
        if self.portable {
            return Self::new_portable(self.limits.clone());
        }
        let mut worker = Self::new(self.limits.clone())?;
        if let Some(cursor) = &request.cursor {
            let session = self.desktop_sessions.get(&cursor.snapshot_id).ok_or_else(|| {
                rejected(cursor, "graph snapshot expired or unknown; reload history")
            })?;
            let (index, _) = cursor
                .position
                .split_once(CURSOR_SEPARATOR)
                .ok_or_else(|| rejected(cursor, "malformed graph position"))?;
            let index = usize::from_str_radix(index, 16)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            let position = session
                .positions
                .get(&index)
                .ok_or_else(|| rejected(cursor, "graph position expired or unknown"))?
                .clone();
            let position_bytes = encoded_size(&position)?;
            worker.desktop_sessions.insert(
                cursor.snapshot_id.clone(),
                DesktopGraphSession {
                    snapshot: session.snapshot.clone(),
                    filter: session.filter.clone(),
                    pinned_sha: session.pinned_sha.clone(),
                    inserted: session.inserted,
                    key: session.key,
                    positions: HashMap::from([(index, position)]),
                    position_order: VecDeque::from([index]),
                    position_bytes,
                    reference_bytes: session.reference_bytes,
                },
            );
        }
        Ok(worker)
    }

    pub fn publish_desktop_graph_page(
        &mut self,
        mut worker: Self,
        request: &GraphPageRequest,
        page: &GraphPage,
    ) -> Result<(), Error> {
        if self.portable {
            return Ok(());
        }
        let worker_session = worker
            .desktop_sessions
            .remove(&page.snapshot_id)
            .ok_or_else(|| invalid("graph session disappeared"))?;
        if let Some(session) = self.desktop_sessions.get_mut(&page.snapshot_id) {
            if let Some(cursor) = &page.next_cursor {
                let (index, _) = cursor
                    .position
                    .split_once(CURSOR_SEPARATOR)
                    .ok_or_else(|| invalid("malformed graph position"))?;
                let index = usize::from_str_radix(index, 16)
                    .map_err(|_| invalid("malformed graph position"))?;
                let position = worker_session
                    .positions
                    .get(&index)
                    .ok_or_else(|| invalid("graph position disappeared"))?
                    .clone();
                Self::store_desktop_position(&self.limits, session, index, position)?;
            }
        } else {
            if let Some(cursor) = &request.cursor {
                return Err(rejected(cursor, "graph snapshot expired or unknown; reload history"));
            }
            if self.desktop_sessions.len() >= self.limits.max_sessions {
                let oldest = self
                    .desktop_sessions
                    .iter()
                    .min_by_key(|(_, session)| session.inserted)
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| invalid("graph store cannot fit session"))?;
                self.desktop_sessions.remove(&oldest);
            }
            self.desktop_sessions.insert(page.snapshot_id.clone(), worker_session);
        }
        Ok(())
    }

    fn store_desktop_position(
        limits: &GraphPageLimits,
        session: &mut DesktopGraphSession,
        index: usize,
        position: StreamedLogPosition,
    ) -> Result<(), Error> {
        if session.positions.contains_key(&index) {
            return Ok(());
        }
        let bytes = encoded_size(&position)?;
        let budget = limits.max_session_bytes.min(limits.max_store_bytes / limits.max_sessions);
        if session.reference_bytes > budget || bytes > budget - session.reference_bytes {
            return Err(invalid("graph cursor exceeds the session byte budget"));
        }
        while session.position_bytes > budget - session.reference_bytes - bytes {
            let oldest = session
                .position_order
                .pop_front()
                .ok_or_else(|| invalid("graph cursor budget is inconsistent"))?;
            let expired = session
                .positions
                .remove(&oldest)
                .ok_or_else(|| invalid("graph cursor index is inconsistent"))?;
            session.position_bytes -= encoded_size(&expired)?;
        }
        session.positions.insert(index, position);
        session.position_order.push_back(index);
        session.position_bytes += bytes;
        Ok(())
    }

    fn portable_graph_page<F>(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        environment: crate::GitEnvironmentPolicy,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        if request.cursor.is_some() {
            checkpoint()?;
            return self.page(repo_path, request, environment);
        }
        let session = GraphPageSession::capture_for_page_pinned(
            repo_path,
            self.limits.clone(),
            request.limit,
            request.seed_filter.as_ref(),
            request.pinned_sha.as_deref(),
            environment,
            checkpoint,
        )?;
        self.insert(session, request.limit)
    }

    pub fn desktop_graph_refs_page(
        &self,
        repo_path: &str,
        request: &GraphRefsPageRequest,
    ) -> Result<GraphRefsPage, Error> {
        let session = self
            .desktop_sessions
            .get(&request.snapshot_id)
            .ok_or_else(|| invalid("graph snapshot expired or unknown; reload history"))?;
        if Instant::now().duration_since(session.inserted) >= self.limits.max_age {
            return Err(invalid("graph snapshot expired or unknown; reload history"));
        }
        let repo = open_repository(repo_path)?;
        if repo.path().canonicalize().map_err(git_log_failure)?
            != std::path::Path::new(session.snapshot.repository_id())
                .canonicalize()
                .map_err(git_log_failure)?
        {
            return Err(invalid("graph snapshot belongs to another repository"));
        }
        let refs = session.snapshot.graph_refs();
        let total = refs.len();
        let offset = usize::try_from(request.offset)
            .map_err(|_| invalid("graph reference offset is invalid"))?;
        if offset > refs.len() {
            return Err(invalid("graph reference offset is invalid"));
        }
        let mut page = GraphRefsPage {
            snapshot_id: request.snapshot_id.clone(),
            refs: Vec::new(),
            total_refs: u32::try_from(total)
                .map_err(|_| invalid("graph reference count overflow"))?,
            next_offset: Some(u32::MAX),
        };
        let mut bytes = encoded_size(&page)?;
        for reference in refs.into_iter().skip(offset) {
            let reference_bytes = encoded_size(&reference)? + usize::from(!page.refs.is_empty());
            if bytes + reference_bytes > self.limits.max_response_bytes {
                if page.refs.is_empty() {
                    return Err(invalid("graph reference exceeds the response byte budget"));
                }
                break;
            }
            bytes += reference_bytes;
            page.refs.push(reference);
        }
        let next = offset
            .checked_add(page.refs.len())
            .ok_or_else(|| invalid("graph reference offset overflow"))?;
        page.next_offset = if next < total {
            Some(u32::try_from(next).map_err(|_| invalid("graph reference offset overflow"))?)
        } else {
            None
        };
        if encoded_size(&page)? > self.limits.max_response_bytes {
            return Err(invalid("graph references exceed the response byte budget"));
        }
        Ok(page)
    }

    pub fn desktop_graph_page<F>(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        environment: crate::GitEnvironmentPolicy,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        self.validate_limit(request.limit)?;
        if self.portable {
            return self.portable_graph_page(repo_path, request, environment, checkpoint);
        }
        checkpoint()?;
        let now = Instant::now();
        self.desktop_sessions
            .retain(|_, session| now.duration_since(session.inserted) < self.limits.max_age);
        let (id, session, position) = if let Some(cursor) = &request.cursor {
            let session = self.desktop_sessions.get(&cursor.snapshot_id).ok_or_else(|| {
                rejected(cursor, "graph snapshot expired or unknown; reload history")
            })?;
            if session.filter != request.seed_filter || session.pinned_sha != request.pinned_sha {
                return Err(rejected(cursor, "graph cursor belongs to another selection"));
            }
            let repo = open_repository(repo_path)?;
            if repo.path().canonicalize().map_err(git_log_failure)?
                != std::path::Path::new(session.snapshot.repository_id())
                    .canonicalize()
                    .map_err(git_log_failure)?
            {
                return Err(rejected(cursor, "graph snapshot belongs to another repository"));
            }
            let (index, checksum) = cursor
                .position
                .split_once(CURSOR_SEPARATOR)
                .ok_or_else(|| rejected(cursor, "malformed graph position"))?;
            let index = usize::from_str_radix(index, 16)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            if cursor.position != portable_position_token(&cursor.snapshot_id, index, &session.key)
                || checksum.len() != STREAMED_CURSOR_MAC_BYTES * 2
            {
                return Err(rejected(cursor, "graph position is invalid for this snapshot"));
            }
            let position = session
                .positions
                .get(&index)
                .ok_or_else(|| rejected(cursor, "graph position expired or unknown"))?
                .clone();
            if position.index >= self.limits.max_nodes {
                return Err(rejected(cursor, "graph position is invalid for this snapshot"));
            }
            (cursor.snapshot_id.clone(), session, position)
        } else {
            let snapshot =
                capture_commit_graph_refs_filtered(repo_path, request.seed_filter.as_ref())?;
            if snapshot.tips().len() > MAX_SEED_TIPS {
                return Err(invalid("repository exceeds the graph reference budget"));
            }
            let reference_bytes = snapshot.repository_id().len()
                + snapshot
                    .tips()
                    .iter()
                    .map(|tip| {
                        tip.name().len()
                            + tip.target_oid().len()
                            + std::mem::size_of::<crate::CommitGraphSeedTip>()
                    })
                    .sum::<usize>();
            if reference_bytes > self.limits.max_session_bytes {
                return Err(invalid("graph references exceed the session byte budget"));
            }
            let mut key = [0; STREAMED_CURSOR_KEY_BYTES];
            getrandom::fill(&mut key).map_err(git_log_failure)?;
            let id = key[..SNAPSHOT_TOKEN_LENGTH / 2]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            if let Some(pinned_sha) = request.pinned_sha.as_deref() {
                crate::validation::parse_oid(pinned_sha)
                    .map_err(|_| invalid("pinned commit is not an object id"))?;
            }
            let session = DesktopGraphSession {
                snapshot,
                filter: request.seed_filter.clone(),
                pinned_sha: request.pinned_sha.clone(),
                inserted: now,
                key,
                positions: HashMap::new(),
                position_order: VecDeque::new(),
                position_bytes: 0,
                reference_bytes,
            };
            let position = StreamedLogPosition {
                index: 0,
                seed_filter: request.seed_filter.clone(),
                positive_refs: Vec::new(),
                lanes: Vec::new(),
                text_graph: TextGraphState::default(),
                medium_text_graph: TextGraphState::default(),
                next_graph_commit: None,
                walk: None,
            };
            if self.desktop_sessions.len() >= self.limits.max_sessions {
                let oldest = self
                    .desktop_sessions
                    .iter()
                    .min_by_key(|(_, session)| session.inserted)
                    .map(|(key, _)| key.clone())
                    .ok_or_else(|| invalid("graph store cannot fit session"))?;
                self.desktop_sessions.remove(&oldest);
            }
            self.desktop_sessions.insert(id.clone(), session);
            let session = self
                .desktop_sessions
                .get(&id)
                .ok_or_else(|| invalid("graph session disappeared"))?;
            (id, session, position)
        };
        let repo = open_captured_repository(session.snapshot.repository_id(), PAGE_OPERATION)?;
        let starts = session
            .snapshot
            .tips()
            .iter()
            .map(|tip| tip.target_oid().to_owned())
            .collect::<Vec<_>>();
        if starts.is_empty() {
            return Ok(GraphPage {
                snapshot_id: id,
                refs: Vec::new(),
                nodes: Vec::new(),
                layout: Vec::new(),
                opening_rails: Vec::new(),
                open_lanes: Default::default(),
                next_cursor: None,
                has_more: false,
                truncation: None,
            });
        }
        let walk = LogWalk {
            repo: &repo,
            snapshot_id: &id,
            starts: &starts,
            hidden: &[],
            filter: &LogFilter::default(),
            graph: true,
            environment,
        };
        let remaining = self.limits.max_nodes - position.index;
        let limit = request.limit.min(remaining as u32);
        let empty_page = GraphPage {
            snapshot_id: id.clone(),
            refs: Vec::new(),
            nodes: Vec::new(),
            layout: Vec::new(),
            opening_rails: Vec::new(),
            open_lanes: Default::default(),
            next_cursor: Some(GraphCursor {
                snapshot_id: id.clone(),
                position: portable_position_token(&id, self.limits.max_nodes, &session.key),
            }),
            has_more: true,
            truncation: Some(GraphTruncation::ResponseSizeBudgetExhausted),
        };
        let response_envelope_bytes = (encoded_size(&empty_page)?
            - encoded_size(&empty_page.opening_rails)?)
        .max(RESPONSE_ENVELOPE_BYTES);
        if response_envelope_bytes >= self.limits.max_response_bytes {
            return Err(invalid("graph references exceed the response byte budget"));
        }
        let body = self.streamed_page_body(
            &walk,
            &session.snapshot,
            &position,
            limit,
            StreamedPageFrame {
                pinned_sha: session.pinned_sha.as_deref(),
                response_envelope_bytes,
                response_bytes: self.limits.max_response_bytes,
            },
            &mut checkpoint,
        )?;
        let next_index = position
            .index
            .checked_add(body.nodes.len())
            .ok_or_else(|| invalid("graph cursor overflow"))?;
        let node_budget_exhausted = next_index == self.limits.max_nodes && body.has_more;
        let has_more = body.has_more && !node_budget_exhausted;
        let next_position = if has_more {
            Some(StreamedLogPosition {
                index: next_index,
                seed_filter: request.seed_filter.clone(),
                positive_refs: Vec::new(),
                lanes: body.lanes,
                text_graph: body.text_graph,
                medium_text_graph: body.medium_text_graph,
                next_graph_commit: body.next_graph_commit,
                walk: body.walk,
            })
        } else {
            None
        };
        let next_cursor = if has_more {
            Some(GraphCursor {
                snapshot_id: id.clone(),
                position: portable_position_token(&id, next_index, &session.key),
            })
        } else {
            None
        };
        let page = GraphPage {
            snapshot_id: id,
            refs: Vec::new(),
            nodes: body.nodes,
            layout: body.layout,
            opening_rails: body.opening_rails,
            open_lanes: Default::default(),
            next_cursor,
            has_more,
            truncation: if node_budget_exhausted {
                Some(GraphTruncation::NodeBudgetExhausted)
            } else {
                body.truncated.then_some(GraphTruncation::ResponseSizeBudgetExhausted)
            },
        };
        if encoded_size(&page)? > self.limits.max_response_bytes {
            return Err(invalid("graph response exceeds its byte budget"));
        }
        if let Some(next_position) = next_position {
            let session = self
                .desktop_sessions
                .get_mut(&page.snapshot_id)
                .ok_or_else(|| invalid("graph session disappeared"))?;
            Self::store_desktop_position(&self.limits, session, next_index, next_position)?;
        }
        Ok(page)
    }

    pub fn streamed_log_page<F>(
        &self,
        repo_path: &str,
        request: &GraphPageRequest,
        selection: LogPageSelection<'_>,
        environment: crate::GitEnvironmentPolicy,
        checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        self.streamed_log_page_with_cursor_budget(
            repo_path,
            request,
            selection,
            MAX_STREAMED_LOG_CURSOR_BYTES,
            environment,
            checkpoint,
        )
    }

    pub fn streamed_log_page_with_cursor_budget<F>(
        &self,
        repo_path: &str,
        request: &GraphPageRequest,
        selection: LogPageSelection<'_>,
        cursor_budget_bytes: usize,
        environment: crate::GitEnvironmentPolicy,
        mut checkpoint: F,
    ) -> Result<GraphPage, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let LogPageSelection { positive_refs, filter, graph } = selection;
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
        let has_hidden_refs =
            request.seed_filter.as_ref().is_some_and(|seed| !seed.hidden_refs.is_empty());
        let snapshot = if request.cursor.is_some() {
            capture_commit_graph_refs_for_log_resume(repo_path, positive_refs, has_hidden_refs)?
        } else {
            capture_commit_graph_refs_for_log(repo_path, positive_refs, has_hidden_refs)?
        };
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
        let repo = open_captured_repository(snapshot.repository_id(), PAGE_OPERATION)?;
        let cursor_key = streamed_cursor_key(&repo)?;
        let position = if let Some(cursor) = &request.cursor {
            if cursor.snapshot_id != id {
                return Err(rejected(cursor, "repository history or log selection changed"));
            }
            decode_streamed_position(&repo, cursor, &id, &cursor_key)?
        } else {
            StreamedLogPosition {
                index: 0,
                seed_filter: request.seed_filter.clone(),
                positive_refs: positive_refs.to_vec(),
                lanes: Vec::new(),
                text_graph: TextGraphState::default(),
                medium_text_graph: TextGraphState::default(),
                next_graph_commit: None,
                walk: None,
            }
        };
        let hidden =
            request.seed_filter.as_ref().map_or(&[][..], |seed| seed.hidden_refs.as_slice());
        let tips =
            snapshot.tips().iter().map(|tip| tip.target_oid().to_owned()).collect::<Vec<_>>();
        let starts = if positive_refs.is_empty() { tips.as_slice() } else { positive_refs };
        let walk =
            LogWalk { repo: &repo, snapshot_id: &id, starts, hidden, filter, graph, environment };
        let mut response_bytes = self.limits.max_response_bytes;
        let mut had_fitting_node = false;
        loop {
            let StreamedPageBody {
                nodes,
                layout,
                lanes,
                text_graph,
                medium_text_graph,
                next_graph_commit,
                opening_rails,
                truncated,
                has_more,
                walk: resume,
            } = self.streamed_page_body(
                &walk,
                &snapshot,
                &position,
                request.limit,
                StreamedPageFrame {
                    pinned_sha: None,
                    response_envelope_bytes: RESPONSE_ENVELOPE_BYTES,
                    response_bytes,
                },
                &mut checkpoint,
            )?;
            if had_fitting_node && nodes.is_empty() {
                return Err(invalid("log response cannot hold a commit and its cursor"));
            }
            had_fitting_node |= !nodes.is_empty();
            let next = position
                .index
                .checked_add(nodes.len())
                .ok_or_else(|| invalid("log cursor overflow"))?;
            let next_cursor = if has_more {
                Some(GraphCursor {
                    snapshot_id: id.clone(),
                    position: encode_streamed_position(
                        &repo,
                        &id,
                        &StreamedLogPosition {
                            index: next,
                            seed_filter: request.seed_filter.clone(),
                            positive_refs: positive_refs.to_vec(),
                            lanes,
                            text_graph,
                            medium_text_graph,
                            next_graph_commit,
                            walk: resume,
                        },
                        &cursor_key,
                        cursor_budget_bytes,
                    )?,
                })
            } else {
                None
            };
            let page = GraphPage {
                snapshot_id: id.clone(),
                refs: snapshot.graph_refs(),
                nodes,
                layout,
                opening_rails,
                open_lanes: Default::default(),
                next_cursor,
                has_more,
                truncation: truncated.then_some(GraphTruncation::ResponseSizeBudgetExhausted),
            };
            let page_bytes = encoded_size(&page)?;
            if page_bytes <= self.limits.max_response_bytes {
                return Ok(page);
            }
            let cursor_bytes = page.next_cursor.as_ref().map_or(0, |cursor| cursor.position.len());
            let excess = page_bytes - self.limits.max_response_bytes;
            let reduction = if response_bytes == self.limits.max_response_bytes {
                cursor_bytes.max(excess)
            } else {
                excess
            };
            response_bytes = response_bytes
                .checked_sub(reduction)
                .filter(|budget| *budget > RESPONSE_ENVELOPE_BYTES)
                .ok_or_else(|| invalid("log response bound cannot hold a page"))?;
        }
    }

    fn streamed_page_body<F>(
        &self,
        walk: &LogWalk<'_>,
        snapshot: &CommitGraphRefSnapshot,
        position: &StreamedLogPosition,
        limit: u32,
        frame: StreamedPageFrame<'_>,
        checkpoint: &mut F,
    ) -> Result<StreamedPageBody, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let StreamedPageFrame { pinned_sha, response_envelope_bytes, response_bytes } = frame;
        validate_log_filter(walk.filter)?;
        let count = usize::try_from(limit)
            .map_err(|_| invalid("log page limit is not representable"))?
            .checked_add(PAGE_LOOKAHEAD_NODES)
            .ok_or_else(|| invalid("log page limit overflow"))?;
        let plan = PagePlan::for_position(walk, position)?;
        let mut touched = Vec::new();
        let mut phase_rows = Vec::new();
        let mut dated_records = Vec::new();
        let oids = match &plan {
            _ if snapshot.tips().is_empty() && walk.starts.is_empty() => Vec::new(),
            PagePlan::Dated(dated) => {
                let seen = dated_seen(dated)?;
                let max_window =
                    count.checked_add(seen.len()).ok_or_else(|| invalid("log cursor overflow"))?;
                let mut window = count;
                loop {
                    let mut records =
                        log_commit_records_window(walk, &dated.queue, window, checkpoint)?;
                    let exhausted = records.len() < window;
                    records.retain(|(oid, _, _)| !seen.contains_key(oid));
                    if records.len() >= count || exhausted || window == max_window {
                        records.truncate(count);
                        let oids = records.iter().map(|(oid, _, _)| *oid).collect();
                        dated_records = records;
                        break oids;
                    }
                    window = window
                        .checked_add(count)
                        .ok_or_else(|| invalid("log cursor overflow"))?
                        .min(max_window);
                }
            }
            PagePlan::Topo { stack, root } => {
                let mut oids = Vec::new();
                for phase in topo_phases(stack, *root) {
                    checkpoint()?;
                    let (tips, lower) = phase_bounds(walk.starts, stack, phase)?;
                    let found = checked_topological_window(
                        walk.repo,
                        tips,
                        &phase_negatives(walk.hidden, lower),
                        walk.filter,
                        count - oids.len(),
                        walk.environment,
                        checkpoint,
                    )?;
                    phase_rows.extend(std::iter::repeat_n(touched.len(), found.len()));
                    oids.extend(found);
                    touched.push(phase);
                    if oids.len() >= count {
                        break;
                    }
                }
                oids
            }
            PagePlan::Replay => log_commit_order_window_at(
                walk.repo,
                walk.starts,
                walk.hidden,
                walk.filter,
                walk.graph,
                LogWindow { skip: position.index, count },
                walk.environment,
            )?,
        };
        if position.index > 0 && oids.is_empty() {
            return Err(invalid("log cursor exceeds the revision walk"));
        }
        let mut opening_lanes = position.lanes.clone();
        if let Some(pinned_sha) = pinned_sha.filter(|_| position.index == 0) {
            let pinned_oid = crate::validation::parse_repository_oid(walk.repo, pinned_sha)
                .map_err(|_| invalid("pinned commit is not an object id"))?;
            let odb = walk.repo.odb().map_err(|error| git_err(PAGE_OPERATION, error))?;
            if odb.exists(pinned_oid) {
                let first = oids.first().copied();
                let tips = snapshot
                    .tips()
                    .iter()
                    .map(|tip| {
                        crate::validation::parse_repository_oid(walk.repo, tip.target_oid())
                            .map_err(|_| invalid("graph reference is not an object id"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if let Some(first) = first.filter(|first| *first != pinned_oid)
                    && pin_requires_reserved_lane(
                        walk.repo,
                        &tips,
                        first,
                        pinned_oid,
                        PinLaneWindow {
                            page_limit: limit as usize,
                            node_limit: self.limits.max_nodes,
                            page_oids: &oids,
                        },
                        |index| {
                            if index.is_multiple_of(CHECKPOINT_INTERVAL) {
                                checkpoint()?;
                            }
                            Ok(())
                        },
                    )?
                {
                    opening_lanes.push(Some(pinned_oid.to_string()));
                }
            }
        }
        checkpoint()?;
        let available = oids.len().min(limit as usize);
        let mut nodes = Vec::new();
        let odb = walk.repo.odb().map_err(|error| git_err(PAGE_OPERATION, error))?;
        let mut object_truncated = false;
        let mut wire_bytes = response_envelope_bytes;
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
            if object_bytes > response_bytes - wire_bytes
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
            if node_bytes + 2 > response_bytes - wire_bytes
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
                &opening_lanes,
            );
            let rails = streamed_opening_rails(&opening_lanes, &nodes[..end], position.index, end);
            let mut bytes = response_envelope_bytes + encoded_size(&rails)?;
            let mut fitting = 0;
            for (node, row) in nodes[..end].iter().zip(&candidate) {
                let next = encoded_size(node)? + encoded_size(row)? + 2;
                if bytes + next > response_bytes {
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
        let mut text_graph = TextGraph::resume(&position.text_graph);
        let mut medium_text_graph = TextGraph::resume(&position.medium_text_graph);
        let next_graph_commit = if walk.graph {
            let mut parent_rows = nodes.iter().map(|node| node.parents.clone()).collect::<Vec<_>>();
            let next_oid = if has_more {
                let next_oid =
                    oids.get(end).ok_or_else(|| invalid("log page has no next commit"))?;
                let next_commit = walk
                    .repo
                    .find_commit(*next_oid)
                    .map_err(|error| git_err(PAGE_OPERATION, error))?;
                parent_rows.push(next_commit.parent_ids().map(|oid| oid.to_string()).collect());
                Some(next_oid)
            } else {
                None
            };
            let mut selection_steps = 0;
            let mut visible_parents = visible_graph_parents_batch(
                walk.repo,
                &parent_rows,
                walk.hidden,
                walk.filter,
                self.limits.parent_walk_options(walk.environment),
                &mut selection_steps,
            )?;
            let next_graph_commit = match next_oid {
                Some(next_oid) => Some(TextGraphCommit {
                    sha: next_oid.to_string(),
                    parents: visible_parents
                        .pop()
                        .ok_or_else(|| invalid("log page has no following parents"))?,
                }),
                None => None,
            };
            for (node, parents) in nodes.iter().zip(&visible_parents) {
                let parents = parents
                    .iter()
                    .filter(|parent| node.parents.contains(parent))
                    .cloned()
                    .collect::<Vec<_>>();
                text_graph.advance(&node.sha, &parents)?;
                medium_text_graph.update(&node.sha, &parents)?;
                if position.index > 0 || node.sha != nodes[0].sha {
                    medium_text_graph.separator_line()?;
                }
                while !medium_text_graph.is_finished() {
                    medium_text_graph.next_line()?;
                }
            }
            next_graph_commit
        } else {
            None
        };
        let text_graph = text_graph.state()?;
        let medium_text_graph = medium_text_graph.state()?;
        let resumed = position.index > 0;
        let boundary = end.checked_sub(1).and_then(|row| oids.get(row).map(|oid| (row, *oid)));
        let next_walk = match (boundary, &plan) {
            (Some((_, last)), PagePlan::Dated(dated)) if has_more || resumed => {
                if walk.filter == &LogFilter::default() {
                    advance_dated_records(
                        walk,
                        dated,
                        &dated_records[..end],
                        last,
                        has_more,
                        checkpoint,
                    )?
                } else {
                    advance_dated(walk, dated, last, has_more, checkpoint)?
                }
            }
            (Some((row, last)), PagePlan::Topo { stack, .. }) if has_more || resumed => {
                let phase = phase_rows
                    .get(row)
                    .copied()
                    .ok_or_else(|| invalid("log page row has no topological phase"))?;
                let touched = touched
                    .get(..=phase)
                    .ok_or_else(|| invalid("log page phase is out of range"))?;
                let rows = phase_rows
                    .get(..=row)
                    .ok_or_else(|| invalid("log page row has no topological phase"))?;
                advance_topo(walk, stack, touched, rows, last, has_more, checkpoint)?
            }
            (Some(_), PagePlan::Replay) if has_more => Some(ResumeWalk::Replay),
            _ => None,
        };
        Ok(StreamedPageBody {
            nodes,
            layout,
            lanes,
            text_graph,
            medium_text_graph,
            next_graph_commit,
            opening_rails,
            truncated,
            has_more,
            walk: next_walk,
        })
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
            let repo = open_captured_repository(session.snapshot.repository_id(), PAGE_OPERATION)?;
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
        environment: crate::GitEnvironmentPolicy,
    ) -> Result<GraphPage, Error> {
        self.page_with_mode(repo_path, request, None, environment)
    }

    pub fn log_page(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        positive_refs: &[String],
        log_filter: &LogFilter,
        graph: bool,
        environment: crate::GitEnvironmentPolicy,
    ) -> Result<GraphPage, Error> {
        self.page_with_mode(
            repo_path,
            request,
            Some(LogPageSelection { positive_refs, filter: log_filter, graph }),
            environment,
        )
    }

    fn page_with_mode(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        selection: Option<LogPageSelection<'_>>,
        environment: crate::GitEnvironmentPolicy,
    ) -> Result<GraphPage, Error> {
        let log_exclusions = selection.is_some();
        let default_filter = LogFilter::default();
        let LogPageSelection { positive_refs, filter: log_filter, graph: log_graph } =
            match selection {
                Some(selection) => selection,
                None => {
                    LogPageSelection { positive_refs: &[], filter: &default_filter, graph: false }
                }
            };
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
                    environment,
                    || Ok(()),
                )?
            } else {
                GraphPageSession::capture_for_page_pinned(
                    repo_path,
                    self.limits.clone(),
                    request.limit,
                    request.seed_filter.as_ref(),
                    request.pinned_sha.as_deref(),
                    environment,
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
        if session.log_graph && session.prior_graph_branch.get(start) == Some(&true) {
            opening_rails.resize(opening_rails.len().max(CARRIED_GRAPH_RAILS), None);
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
        loop {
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
                refs: session.snapshot.graph_refs(),
                nodes: session.nodes[start..end].to_vec(),
                layout: session.layout[start..end].to_vec(),
                opening_rails: opening_rails.clone(),
                open_lanes: Default::default(),
                next_cursor,
                has_more,
                truncation,
            };
            let size = encoded_size(&page)?;
            if size <= self.limits.max_response_bytes {
                return Ok(page);
            }
            if end == start {
                return Err(invalid("graph response exceeds its byte budget"));
            }
            let mut excess = size - self.limits.max_response_bytes;
            while excess > 0 && end > start {
                end -= 1;
                let removed = session.node_bytes[end] + session.layout_bytes[end] + 2;
                excess = excess.saturating_sub(removed);
            }
        }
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
    let head = serde_json::to_vec(&session.snapshot.head_ref_name())
        .map_err(|error| invalid(&format!("graph head serialization failed: {error}")))?;
    hash_field(&mut hasher, &head);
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
    let head = serde_json::to_vec(&snapshot.head_ref_name())
        .map_err(|error| invalid(&format!("graph head serialization failed: {error}")))?;
    hash_field(&mut hasher, &head);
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
    match File::open(&path) {
        Ok(file) => key = read_streamed_cursor_key(file)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            getrandom::fill(&mut key).map_err(git_log_failure)?;
            let mut builder = tempfile::Builder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(std::fs::Permissions::from_mode(PRIVATE_FILE_MODE));
            }
            let mut temporary = builder.tempfile_in(repo.commondir()).map_err(git_log_failure)?;
            temporary.write_all(&key).map_err(git_log_failure)?;
            temporary.as_file().sync_all().map_err(git_log_failure)?;
            match temporary.persist_noclobber(&path) {
                Ok(_) => {
                    File::open(repo.commondir())
                        .map_err(git_log_failure)?
                        .sync_all()
                        .map_err(git_log_failure)?;
                }
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    key = read_streamed_cursor_key(File::open(&path).map_err(git_log_failure)?)?;
                }
                Err(error) => return Err(git_log_failure(error.error)),
            }
        }
        Err(error) => return Err(git_log_failure(error)),
    }
    Ok(key)
}

fn read_streamed_cursor_key(file: File) -> Result<[u8; STREAMED_CURSOR_KEY_BYTES], Error> {
    let mut bytes = Vec::with_capacity(STREAMED_CURSOR_KEY_READ_LIMIT);
    file.take(STREAMED_CURSOR_KEY_READ_LIMIT as u64)
        .read_to_end(&mut bytes)
        .map_err(git_log_failure)?;
    let mut key = [0; STREAMED_CURSOR_KEY_BYTES];
    if bytes.len() != key.len() {
        return Err(invalid("log cursor key has an invalid length"));
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn streamed_cursor_state_name(id: &str, bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, id.as_bytes());
    hash_field(&mut hasher, bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn streamed_cursor_state_dir(repo: &Repository) -> Result<std::path::PathBuf, Error> {
    let directory = repo.commondir().join(STREAMED_CURSOR_STATE_DIR);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_DIR_MODE);
    }
    match builder.create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(git_log_failure(error)),
    }
    let metadata = fs::symlink_metadata(&directory).map_err(git_log_failure)?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid("log cursor state directory is invalid"));
    }
    Ok(directory)
}

fn prune_streamed_cursor_states(directory: &Path, incoming_bytes: usize) -> Result<(), Error> {
    if incoming_bytes > MAX_STORE_BYTES {
        return Err(invalid("log cursor state exceeds the store byte budget"));
    }
    let now = SystemTime::now();
    let mut entries = Vec::new();
    let mut total = incoming_bytes as u64;
    for item in fs::read_dir(directory).map_err(git_log_failure)? {
        let item = item.map_err(git_log_failure)?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.len() != STREAMED_CURSOR_STATE_NAME_BYTES
            || !name.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || !item.file_type().map_err(git_log_failure)?.is_file()
        {
            continue;
        }
        let metadata = item.metadata().map_err(git_log_failure)?;
        let modified = metadata.modified().map_err(git_log_failure)?;
        if now.duration_since(modified).is_ok_and(|age| age >= MAX_AGE) {
            fs::remove_file(item.path()).map_err(git_log_failure)?;
            continue;
        }
        total = total
            .checked_add(metadata.len())
            .ok_or_else(|| invalid("log cursor store byte count overflow"))?;
        entries.push((modified, item.path(), metadata.len()));
    }
    entries.sort_unstable_by_key(|(modified, _, _)| *modified);
    for (_, path, bytes) in entries {
        if total <= MAX_STORE_BYTES as u64 {
            break;
        }
        fs::remove_file(path).map_err(git_log_failure)?;
        total -= bytes;
    }
    Ok(())
}

fn store_streamed_cursor_state(repo: &Repository, id: &str, bytes: &[u8]) -> Result<String, Error> {
    if bytes.len() > MAX_SESSION_BYTES {
        return Err(invalid("log cursor state exceeds the session byte budget"));
    }
    let directory = streamed_cursor_state_dir(repo)?;
    prune_streamed_cursor_states(&directory, bytes.len())?;
    let name = streamed_cursor_state_name(id, bytes);
    let path = directory.join(&name);
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE));
    }
    let mut temporary = builder.tempfile_in(&directory).map_err(git_log_failure)?;
    temporary.write_all(bytes).map_err(git_log_failure)?;
    temporary.as_file().sync_all().map_err(git_log_failure)?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => {
            File::open(&directory).map_err(git_log_failure)?.sync_all().map_err(git_log_failure)?
        }
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(git_log_failure(error.error)),
    }
    Ok(name)
}

fn load_streamed_cursor_state(
    repo: &Repository,
    id: &str,
    name: &str,
    cursor: &GraphCursor,
) -> Result<StreamedLogPosition, Error> {
    if name.len() != STREAMED_CURSOR_STATE_NAME_BYTES
        || !name.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(rejected(cursor, "malformed graph position"));
    }
    let directory = repo.commondir().join(STREAMED_CURSOR_STATE_DIR);
    let metadata = fs::symlink_metadata(&directory).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            expired(cursor)
        } else {
            rejected(cursor, "graph cursor state is unavailable")
        }
    })?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(rejected(cursor, "graph cursor state is unavailable"));
    }
    let file = File::open(directory.join(name)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            expired(cursor)
        } else {
            rejected(cursor, "graph cursor state is unavailable")
        }
    })?;
    let modified = file.metadata().map_err(git_log_failure)?.modified().map_err(git_log_failure)?;
    if SystemTime::now().duration_since(modified).is_ok_and(|age| age >= MAX_AGE) {
        return Err(expired(cursor));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SESSION_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(git_log_failure)?;
    if bytes.len() > MAX_SESSION_BYTES || streamed_cursor_state_name(id, &bytes) != name {
        return Err(rejected(cursor, "graph cursor state is invalid"));
    }
    serde_json::from_slice(&bytes).map_err(|_| rejected(cursor, "graph cursor state is invalid"))
}

fn encode_streamed_position(
    repo: &Repository,
    id: &str,
    state: &StreamedLogPosition,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
    cursor_budget_bytes: usize,
) -> Result<String, Error> {
    let payload_budget = cursor_budget_bytes
        .min(MAX_STREAMED_LOG_CURSOR_BYTES)
        .checked_sub(STREAMED_CURSOR_FIXED_BYTES)
        .ok_or_else(|| invalid("log cursor exceeds the input bound"))?
        / 2;
    let mut state_bytes = serde_json::to_vec(state)
        .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
    if state_bytes.len() > MAX_WALK_STATE_BYTES && state.walk.is_some() {
        let mut replay = state.clone();
        replay.walk = Some(ResumeWalk::Replay);
        let replay_bytes = serde_json::to_vec(&replay)
            .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
        if replay_bytes.len() <= MAX_STREAMED_CURSOR_PAYLOAD_BYTES {
            state_bytes = replay_bytes;
        }
    }
    if state_bytes.len() > payload_budget {
        let state_file = store_streamed_cursor_state(repo, id, &state_bytes)?;
        state_bytes = serde_json::to_vec(&StreamedCursorReference { state_file })
            .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
    }
    if state_bytes.len() > payload_budget {
        return Err(invalid("log cursor exceeds the input bound"));
    }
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
    repo: &Repository,
    cursor: &GraphCursor,
    id: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> Result<StreamedLogPosition, Error> {
    if cursor.snapshot_id.len() != SNAPSHOT_TOKEN_LENGTH
        || !cursor
            .snapshot_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(rejected(cursor, "malformed graph snapshot"));
    }
    if cursor.position.len() > MAX_STREAMED_LOG_CURSOR_BYTES {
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
    let (pairs, _) = bytes.as_chunks::<2>();
    let payload = pairs
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair.as_slice())
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            u8::from_str_radix(digits, 16).map_err(|_| rejected(cursor, "malformed graph position"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let state: StreamedLogPosition = match serde_json::from_slice(&payload) {
        Ok(state) => state,
        Err(_) => {
            let reference: StreamedCursorReference = serde_json::from_slice(&payload)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            load_streamed_cursor_state(repo, id, &reference.state_file, cursor)?
        }
    };
    let index = usize::from_str_radix(fields[0], 16)
        .map_err(|_| rejected(cursor, "malformed graph position"))?;
    if state.index != index
        || index == 0
        || state.positive_refs.len() > MAX_SEED_TIPS
        || state
            .positive_refs
            .iter()
            .any(|oid| crate::validation::parse_repository_oid(repo, oid).is_err())
        || state.seed_filter.as_ref().is_some_and(|filter| {
            filter.solo_ref.is_some() || validate_log_hidden_refs(Some(filter)).is_err()
        })
        || state.lanes.len() > MAX_SEED_TIPS
        || !state.text_graph.is_well_formed(MAX_SEED_TIPS)
        || !state.medium_text_graph.is_well_formed(MAX_SEED_TIPS)
        || state.next_graph_commit.as_ref().is_some_and(|next| !next.is_well_formed())
        || state
            .lanes
            .iter()
            .flatten()
            .any(|oid| crate::validation::parse_repository_oid(repo, oid).is_err())
        || state.walk.as_ref().is_some_and(|walk| !walk.is_well_formed())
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
fn unresumable(snapshot_id: &str, detail: &str) -> Error {
    Error::GraphCursorRejected { snapshot_id: snapshot_id.to_owned(), detail: detail.to_owned() }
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

fn expired(cursor: &GraphCursor) -> Error {
    Error::GraphCursorExpired {
        snapshot_id: if cursor.snapshot_id.len() <= SNAPSHOT_TOKEN_LENGTH {
            cursor.snapshot_id.clone()
        } else {
            "invalid".to_string()
        },
    }
}

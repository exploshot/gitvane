use cursor::{
    decode_streamed_position, encode_streamed_position, portable_position_token,
    portable_snapshot_id, position_token, streamed_cursor_key, streamed_log_snapshot_id,
    streamed_opening_rails, token_hash,
};
pub use rendering::{
    capture_graph_render_state, capture_streamed_log_selection, render_graph_page_with_input_state,
    render_stock_log,
};
use rendering::{pin_requires_reserved_lane, visible_graph_parents_batch};
use walk::{advance_dated, advance_dated_records, dated_seen};

mod cursor;
mod desktop;
mod rendering;
mod streamed;
mod walk;

use std::collections::{
    BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque,
    hash_map::{self, RandomState},
};
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::io::{Read, Write};
use std::path::Path;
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
use crate::log_text::LogText;
use crate::log_walk::{
    LOG_OPERATION, LogOrder, LogRange, LogRecord, LogWalker, drawn_commits, walk_log,
};
use crate::repository::{git_err, open_captured_repository, open_repository};
use crate::{
    CommitGraphRefSnapshot, GitEnvironmentPolicy, caller_config, capture_commit_graph_refs_filtered,
};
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
const MAX_PAGE_NODES: u32 = 5_000;
const PAGE_LOOKAHEAD_NODES: usize = 1;
const MAX_SEED_TIPS: usize = 10_000;
const MAX_GRAPH_PARENT_WALK_TIME: Duration = Duration::from_secs(5);
const MAX_REVISION_BYTES: usize = 4096;
const MAX_LOG_PATHS: usize = 256;
const RESPONSE_ENVELOPE_BYTES: usize = 1024;
const MAX_AGE: Duration = Duration::from_secs(600);
const CHECKPOINT_INTERVAL: usize = 256;
const TOKEN_PART_LENGTH: usize = 16;
const SNAPSHOT_TOKEN_LENGTH: usize = TOKEN_PART_LENGTH * 2;
const CURSOR_SEPARATOR: char = '-';
const PAGE_OPERATION: &str = "commit_graph_page";
const MAX_FRONTIER_COMMITS: usize = 4_096;
const STREAMED_CURSOR_FIELDS: usize = 3;
const STREAMED_CURSOR_KEY_BYTES: usize = 32;
const STREAMED_CURSOR_MAC_BYTES: usize = 16;
const STREAMED_CURSOR_SEPARATOR_COUNT: usize = STREAMED_CURSOR_FIELDS - 1;
const STREAMED_CURSOR_FIXED_BYTES: usize =
    TOKEN_PART_LENGTH + STREAMED_CURSOR_SEPARATOR_COUNT + STREAMED_CURSOR_MAC_BYTES * 2;
const MAX_WALK_STATE_BYTES: usize =
    (MAX_RESPONSE_BYTES - RESPONSE_ENVELOPE_BYTES - STREAMED_CURSOR_FIXED_BYTES) / 2;
const CARRIED_GRAPH_RAILS: usize = 2;
const WALK_INCOMPLETE: &str = "log walk ended before the page boundary";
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
}

struct PinLaneWindow<'a> {
    page_limit: usize,
    node_limit: usize,
    page_oids: &'a [Oid],
}

struct StreamedPageFrame<'a> {
    pinned_sha: Option<&'a str>,
    response_envelope_bytes: usize,
    response_bytes: usize,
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
    environment: GitEnvironmentPolicy,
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
    pub environment: GitEnvironmentPolicy,
    pub time_budget: Option<Duration>,
}

impl GraphPageLimits {
    pub fn parent_walk_options(&self, environment: GitEnvironmentPolicy) -> GraphParentWalkOptions {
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
                environment: GitEnvironmentPolicy::ScrubInherited,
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
        environment: GitEnvironmentPolicy,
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
                environment,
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
                environment: GitEnvironmentPolicy::ScrubInherited,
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
            environment,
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
            caller_config::apply(&repo, environment)?;
            validate_log_hidden_refs(seed_filter)?;
            validate_log_filter(log_filter)?;
        }
        let log_order = if log_exclusions && snapshot.tips().is_empty() {
            Some(Vec::new())
        } else if log_exclusions {
            Some(commit_ids(walk_log(
                &repo,
                &LogRange {
                    positive: positive_refs,
                    hidden: seed_filter.map_or(&[][..], |seed| seed.hidden_refs.as_slice()),
                    filter: log_filter,
                    order: LogOrder::for_graph(log_graph),
                    skip: 0,
                    count: Some(MAX_NODES + 1),
                },
                &mut checkpoint,
            )?))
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
        let mut layout = engine_shared::layout_commits(&nodes, pinned_sha);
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
            layout = engine_shared::layout_commits(&nodes, pinned_sha);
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
}

fn commit_ids(records: Vec<LogRecord>) -> Vec<Oid> {
    records.into_iter().map(|(oid, _, _)| oid).collect()
}

pub(crate) fn validate_log_filter(filter: &LogFilter) -> Result<(), Error> {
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

fn git_log_failure(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: LOG_OPERATION, detail: error.to_string() }
}

pub struct GraphRenderState {
    snapshot_id: String,
    position: StreamedLogPosition,
}

enum PagePlan {
    Dated(DatedWalk),
    Topo(Option<TopoWalk>),
    Replay,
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
        Ok(Self { portable: true, ..Self::new(limits)? })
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
    ) -> Result<GraphPage, Error> {
        self.page_with_mode(repo_path, request, None, GitEnvironmentPolicy::ScrubInherited)
    }

    pub fn log_page(
        &mut self,
        repo_path: &str,
        request: &GraphPageRequest,
        positive_refs: &[String],
        log_filter: &LogFilter,
        graph: bool,
        environment: GitEnvironmentPolicy,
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
        environment: GitEnvironmentPolicy,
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
                marks: Default::default(),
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

fn bounded_cursor_snapshot_id(cursor: &GraphCursor) -> String {
    if cursor.snapshot_id.len() <= SNAPSHOT_TOKEN_LENGTH {
        cursor.snapshot_id.clone()
    } else {
        "invalid".to_string()
    }
}

fn rejected(cursor: &GraphCursor, detail: &str) -> Error {
    Error::GraphCursorRejected {
        snapshot_id: bounded_cursor_snapshot_id(cursor),
        detail: detail.to_string(),
    }
}

fn expired(cursor: &GraphCursor) -> Error {
    Error::GraphCursorExpired { snapshot_id: bounded_cursor_snapshot_id(cursor) }
}

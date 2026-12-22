use std::collections::BTreeSet;
use std::fmt;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use shared_errors::{CompanionRejection, Error, Result};
use url::{Url, form_urlencoded};

use crate::agent_runtime::{AgentRunId, RunKind, RunState, RunStepKind, RunStepState};
use crate::agent_tooling::GitVaneTool;
use crate::daemon_artifact::valid_sha256_hex;
use crate::flow::FlowExecutionState;
use crate::pr_query::PrQueryState;
use crate::text_safety::bounded_line;
use crate::{DiffFileStatus, PrReviewDecision};

pub const COMPANION_ALPN: &[u8] = b"gitvane/rpc/0";
pub const MAX_COMPANION_REQUEST_BYTES: usize = 4 * 1024;
pub const MAX_COMPANION_REPLY_BYTES: usize = 512 * 1024;
pub const COMPANION_FRAME_LENGTH_BYTES: usize = size_of::<u32>();
pub const COMPANION_CLOSE_REFUSED: u32 = 1;
pub const COMPANION_CLOSE_BUSY: u32 = 2;
pub const COMPANION_CLOSE_INTERNAL: u32 = 3;
pub const MAX_COMPANION_TEXT_CHARACTERS: usize = 200;
pub const MAX_PAIRING_ADDRESSES: usize = 4;
const MAX_PAIRING_LINK_BYTES: usize = 2 * 1024;
const PAIRING_URL: &str = "gitvane://pair";
const PAIRING_VERSION: &str = "1";
const PAIRING_QUERY: char = '?';
const PAIRING_FRAGMENT: char = '#';
const PAIRING_RELAY_SCHEMES: [&str; 2] = ["http", "https"];

pub fn companion_frame(message: &impl Serialize, limit: usize) -> Option<Vec<u8>> {
    let mut frame = Vec::with_capacity(MAX_COMPANION_REQUEST_BYTES);
    frame.extend_from_slice(&[0; COMPANION_FRAME_LENGTH_BYTES]);
    serde_json::to_writer(&mut frame, message).ok()?;
    let length = frame.len().checked_sub(COMPANION_FRAME_LENGTH_BYTES)?;
    let prefix = u32::try_from(length).ok().filter(|_| length <= limit)?.to_be_bytes();
    *frame.first_chunk_mut()? = prefix;
    Some(frame)
}

pub fn companion_frame_length(
    prefix: [u8; COMPANION_FRAME_LENGTH_BYTES],
    limit: usize,
) -> Option<usize> {
    usize::try_from(u32::from_be_bytes(prefix)).ok().filter(|length| *length <= limit)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionCapability {
    DecideApprovals,
    CancelRuns,
    SteerRuns,
    SubmitReviews,
    ReadToolOutput,
    DecideToolCalls,
}

impl CompanionCapability {
    pub const ALL: [Self; 6] = [
        Self::DecideApprovals,
        Self::CancelRuns,
        Self::SteerRuns,
        Self::SubmitReviews,
        Self::ReadToolOutput,
        Self::DecideToolCalls,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDevice {
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    pub paired_at_ms: i64,
    pub last_active_ms: Option<i64>,
    pub capabilities: BTreeSet<CompanionCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDeviceInfo {
    pub host: String,
    pub capabilities: BTreeSet<CompanionCapability>,
    pub relay: Option<String>,
    pub addresses: Vec<SocketAddr>,
}

pub fn bounded_host_addresses(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addresses
        .into_iter()
        .filter(|address| !address.ip().is_loopback())
        .take(MAX_PAIRING_ADDRESSES)
        .collect()
}

pub fn valid_relay_scheme(relay: &str) -> bool {
    Url::parse(relay).is_ok_and(|url| PAIRING_RELAY_SCHEMES.contains(&url.scheme()))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionRequest {
    Pair { secret: String, name: String },
    Repositories,
    Status { repository: String },
    Worktrees { repository: String },
    Runs { repository: String },
    Reviews { repository: String },
    ReviewSummary { repository: String, number: u64 },
    Approvals,
    PendingToolCalls,
    Device,
    WatchRun { run_id: AgentRunId },
    Actions,
    Act { sequence: u64, action: CompanionAction },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionAction {
    Decide { execution: String, revision: u64, approve: bool },
    CancelRun { run_id: AgentRunId, revision: u64 },
    TriggerAgentStep { run_id: AgentRunId, revision: u64, text: String },
    SubmitReviewDecision(CompanionReviewDecision),
    DecideToolCall { call_id: String, argument_sha256: String, approve: bool },
}

impl CompanionAction {
    pub fn capability(&self) -> CompanionCapability {
        match self {
            Self::Decide { .. } => CompanionCapability::DecideApprovals,
            Self::CancelRun { .. } => CompanionCapability::CancelRuns,
            Self::TriggerAgentStep { .. } => CompanionCapability::SteerRuns,
            Self::SubmitReviewDecision(_) => CompanionCapability::SubmitReviews,
            Self::DecideToolCall { .. } => CompanionCapability::DecideToolCalls,
        }
    }

    pub fn approves(&self) -> Option<bool> {
        match self {
            Self::Decide { approve, .. } | Self::DecideToolCall { approve, .. } => Some(*approve),
            Self::SubmitReviewDecision(decision) => Some(decision.approve),
            Self::CancelRun { .. } | Self::TriggerAgentStep { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewDecision {
    pub repository: String,
    pub number: u64,
    pub head: String,
    pub approve: bool,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionActionRecord {
    pub device: String,
    pub fingerprint: String,
    pub name: String,
    pub sequence: u64,
    pub capability: CompanionCapability,
    pub approve: Option<bool>,
    pub target: String,
    pub at_ms: i64,
    pub outcome: CompanionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionOutcome {
    Started,
    Done,
    Failed { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionReply {
    Waiting,
    Paired { host: String, capabilities: BTreeSet<CompanionCapability> },
    Repositories { repositories: Vec<CompanionRepository> },
    Status { status: CompanionStatus },
    Worktrees { worktrees: Vec<CompanionWorktree> },
    Runs { runs: Vec<CompanionRun> },
    Reviews { reviews: Vec<CompanionReview> },
    ReviewSummary { summary: CompanionReviewSummary },
    Approvals { approvals: Vec<CompanionApproval> },
    PendingToolCalls { calls: Vec<CompanionToolCall> },
    Device { device: CompanionDeviceInfo },
    Actions { actions: Vec<CompanionActionRecord> },
    Run { run: CompanionRun },
    Step { step: CompanionRunStep },
    LiveOutput { text: String },
    Output { text: String },
    Accepted,
    Refused { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRepository {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionStatus {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changed: usize,
    pub conflicted: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub files: Vec<CompanionFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFile {
    pub path: String,
    pub conflicted: bool,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionWorktree {
    pub name: String,
    pub branch: Option<String>,
    pub locked: bool,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRun {
    pub id: AgentRunId,
    pub title: Option<String>,
    pub kind: RunKind,
    pub state: RunState,
    pub revision: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRunStep {
    pub sequence: u64,
    pub kind: RunStepKind,
    pub state: RunStepState,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionApproval {
    pub execution: String,
    pub revision: u64,
    pub state: FlowExecutionState,
    pub repository: String,
    pub flow: String,
    pub title: String,
    pub target_branch: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionToolCall {
    pub call_id: String,
    pub repository: String,
    pub run_id: AgentRunId,
    pub run_title: Option<String>,
    pub fence: u64,
    pub sequence: u64,
    pub tool: GitVaneTool,
    pub argument_sha256: String,
    pub arguments: String,
    pub hidden_characters: usize,
    pub asked_at_ms: i64,
    pub deadline_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReview {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub state: PrQueryState,
    pub decision: Option<PrReviewDecision>,
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewSummary {
    pub review: CompanionReview,
    pub head: String,
    pub file_count: usize,
    pub files: Vec<CompanionReviewFile>,
    pub comment_count: usize,
    pub comments: Vec<CompanionReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewFile {
    pub path: String,
    pub kind: DiffFileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewComment {
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub thread: Option<String>,
    pub resolved: Option<bool>,
    pub created_at: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub node: String,
    pub secret: String,
    pub host: String,
    pub relay: Option<String>,
    pub addresses: Vec<SocketAddr>,
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("PairingLink").field("node", &self.node).finish_non_exhaustive()
    }
}

impl PairingLink {
    pub fn url(&self) -> Result<String> {
        let addresses = self.addresses.iter().map(ToString::to_string).collect::<Vec<_>>();
        let fields = [
            ("v", PAIRING_VERSION),
            ("node", self.node.as_str()),
            ("secret", self.secret.as_str()),
            ("name", self.host.as_str()),
        ];
        let routes = self.relay.iter().map(|relay| ("relay", relay.as_str()));
        let direct = addresses.iter().map(|address| ("addr", address.as_str()));
        Url::parse_with_params(PAIRING_URL, fields.into_iter().chain(routes).chain(direct))
            .map(Into::into)
            .map_err(|_| Error::Companion { reason: CompanionRejection::CodeUnavailable })
    }

    pub fn parse(text: &str) -> Result<Self> {
        let invalid = || Error::Companion { reason: CompanionRejection::LinkInvalid };
        let query = text
            .trim()
            .strip_prefix(PAIRING_URL)
            .and_then(|rest| rest.strip_prefix(PAIRING_QUERY))
            .filter(|_| text.len() <= MAX_PAIRING_LINK_BYTES)
            .filter(|query| !query.contains(PAIRING_FRAGMENT))
            .ok_or_else(invalid)?;
        let fields = form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>();
        let mut versions = fields.iter().filter(|(key, _)| key == "v");
        match (versions.next(), versions.next()) {
            (Some((_, version)), None) if version == PAIRING_VERSION => {}
            (Some(_), None) => {
                return Err(Error::Companion { reason: CompanionRejection::LinkUnsupported });
            }
            _ => return Err(invalid()),
        }
        let [mut node, mut secret, mut host, mut relay] = [const { None::<String> }; 4];
        let mut addresses = Vec::new();
        for (key, value) in fields {
            let single = match key.as_ref() {
                "v" => continue,
                "addr" => {
                    addresses.push(value.parse::<SocketAddr>().map_err(|_| invalid())?);
                    continue;
                }
                "node" => &mut node,
                "secret" => &mut secret,
                "name" => &mut host,
                "relay" => &mut relay,
                _ => return Err(invalid()),
            };
            if single.replace(value.into_owned()).is_some() {
                return Err(invalid());
            }
        }
        let relayed = relay.as_deref().is_none_or(valid_relay_scheme);
        if !relayed
            || addresses.len() > MAX_PAIRING_ADDRESSES
            || (relay.is_none() && addresses.is_empty())
        {
            return Err(invalid());
        }
        Ok(Self {
            node: node.filter(|node| valid_sha256_hex(node)).ok_or_else(invalid)?,
            secret: secret.filter(|secret| valid_sha256_hex(secret)).ok_or_else(invalid)?,
            host: host
                .map(|host| bounded_line(&host, MAX_COMPANION_TEXT_CHARACTERS))
                .filter(|host| !host.is_empty())
                .ok_or_else(invalid)?,
            relay,
            addresses,
        })
    }
}

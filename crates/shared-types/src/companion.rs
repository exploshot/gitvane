use std::collections::BTreeSet;
use std::fmt;
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use shared_errors::{CompanionRejection, Error, Result};
use url::Url;

use crate::agent_runtime::{AgentRunId, RunKind, RunState, RunStepKind, RunStepState};
use crate::flow::FlowExecutionState;

pub const MAX_COMPANION_TEXT_CHARACTERS: usize = 200;
const PAIRING_URL: &str = "gitvane://pair";
const PAIRING_VERSION: &str = "1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionCapability {
    DecideApprovals,
    CancelRuns,
}

impl CompanionCapability {
    pub const ALL: [Self; 2] = [Self::DecideApprovals, Self::CancelRuns];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDevice {
    pub id: String,
    pub name: String,
    pub paired_at_ms: i64,
    pub capabilities: BTreeSet<CompanionCapability>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionRequest {
    Pair { secret: String, name: String },
    Repositories,
    Status { repository: String },
    Worktrees { repository: String },
    Runs { repository: String },
    Approvals,
    WatchRun { run_id: AgentRunId },
    Decide { execution: String, revision: u64, approve: bool },
    CancelRun { run_id: AgentRunId, revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionReply {
    Paired { host: String, capabilities: BTreeSet<CompanionCapability> },
    Repositories { repositories: Vec<CompanionRepository> },
    Status { status: CompanionStatus },
    Worktrees { worktrees: Vec<CompanionWorktree> },
    Runs { runs: Vec<CompanionRun> },
    Approvals { approvals: Vec<CompanionApproval> },
    Run { run: CompanionRun },
    Step { step: CompanionRunStep },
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
    pub changed: usize,
    pub conflicted: usize,
    pub files: Vec<CompanionFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFile {
    pub path: String,
    pub conflicted: bool,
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
}

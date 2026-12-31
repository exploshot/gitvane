use serde::{Deserialize, Serialize};

use crate::agent_run_metrics::AgentRunMetrics;
use crate::agent_runtime::{AgentRun, AgentRunId, AgentRunStep, RunAttempt};
use crate::microvm::EgressDenyReason;
use crate::user_guest_layer::UserLayerAttachment;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentArtifact {
    pub id: String,
    pub run_id: AgentRunId,
    pub step_sequence: Option<u64>,
    pub kind: String,
    pub sha256_hex: String,
    pub size_bytes: u64,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentArtifactChunk {
    pub artifact_id: String,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub eof: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunLogCursor {
    pub attempt: RunAttempt,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunLog {
    pub text: String,
    pub next: AgentRunLogCursor,
    pub skipped_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRunQueueWait {
    Capacity,
    RepositoryBusy,
    SignInsInUse,
    ForkConfirmation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunDetail {
    pub run: AgentRun,
    pub repository_conflict_run_id: Option<AgentRunId>,
    pub queue_wait: Option<AgentRunQueueWait>,
    pub user_layer: Option<UserLayerAttachment>,
    pub worktree_availability: AgentHistoryWorktreeAvailability,
    pub steps: Vec<AgentRunStep>,
    pub metrics: AgentRunMetrics,
    pub artifacts: Vec<AgentArtifact>,
    pub next_step_sequence: Option<u64>,
    pub next_artifact_id: Option<String>,
    pub egress_denials: Vec<AgentEgressDenial>,
    pub egress_denial_overflow: u64,
    pub egress_allowed: Vec<AgentEgressAllowed>,
    pub egress_allowed_overflow: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEgressAllowed {
    pub host: String,
    pub status: Option<u16>,
    pub elapsed_ms: u64,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEgressDenial {
    pub host: String,
    pub port: Option<u16>,
    pub reason: EgressDenyReason,
    pub count: u64,
    pub first_seen_at_ms: i64,
    pub last_seen_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentHistoryWorktreeAvailability {
    None,
    Available,
    Removed,
    Missing,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRetentionPolicy {
    pub terminal_run_age_ms: i64,
    pub max_terminal_runs: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoolHistoryRetentionSettings {
    pub terminal_run_age_ms: i64,
    pub max_terminal_runs: u32,
    pub binding_age_ms: Option<i64>,
    pub max_bindings: Option<u32>,
    pub capacity_sample_limit: u32,
}

impl PoolHistoryRetentionSettings {
    pub fn run_policy(self) -> AgentRetentionPolicy {
        AgentRetentionPolicy {
            terminal_run_age_ms: self.terminal_run_age_ms,
            max_terminal_runs: self.max_terminal_runs,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolHistoryRetentionOutcome {
    pub settings: PoolHistoryRetentionSettings,
    pub sweep: PoolHistoryRetentionSweepStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum PoolHistoryRetentionSweepStatus {
    Completed,
    Pending,
    Failed { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRetentionSweep {
    pub removed_runs: u32,
    pub has_more: bool,
}

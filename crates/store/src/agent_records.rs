use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRun {
    pub run_id: String,
    pub run_group_id: String,
    pub repository_id: String,
    pub worktree_id: Option<String>,
    pub worktree_path: Option<String>,
    pub worktree_admin_identity: Option<String>,
    pub kind: String,
    pub task_ref: String,
    pub state: String,
    pub required_isolation: String,
    pub actual_isolation: Option<String>,
    pub attempt: i64,
    pub revision: i64,
    pub lease_id: Option<String>,
    pub lease_fence: Option<i64>,
    pub owner_instance_id: Option<String>,
    pub disposition: String,
    pub failure_code: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub input_json: Option<String>,
    pub source_worktree_path: Option<String>,
    pub waiting_reset_at_ms: Option<i64>,
    pub resume_session_id: Option<String>,
    pub display_name: Option<String>,
    pub provider: Option<String>,
    pub ticket_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunStep {
    pub event_sequence: i64,
    pub run_id: String,
    pub sequence: i64,
    pub attempt: i64,
    pub revision: i64,
    pub run_state: String,
    pub kind: String,
    pub state: String,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub failure_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunUsage {
    pub run_id: String,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cached_input_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cost_micros_usd: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunDelivery {
    pub run_id: String,
    pub repository_id: String,
    pub local_pull_request_id: String,
    pub delivered_at_ms: i64,
    pub commits: Option<StoredDeliveredCommits>,
    pub local_merge: Option<StoredDeliveryMerge>,
    pub pull_request: Option<StoredDeliveredPullRequest>,
}

impl StoredAgentRunDelivery {
    pub fn merge(&self) -> Option<&StoredDeliveryMerge> {
        match &self.pull_request {
            Some(pull_request) => pull_request.merge.as_ref(),
            None => self.local_merge.as_ref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunCommits {
    pub run_id: String,
    pub repository_id: String,
    pub written_at_ms: i64,
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDeliveredCommits {
    pub base_oid: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDeliveryMerge {
    pub oid: String,
    pub merged_at_ms: i64,
    pub edited: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDeliveredPullRequest {
    pub provider_repository_id: String,
    pub remote_id: String,
    pub number: i32,
    pub merge: Option<StoredDeliveryMerge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunProvenance {
    pub run_id: String,
    pub fence: i64,
    pub record_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunProcessIdentity {
    pub run_id: String,
    pub attempt: i64,
    pub fence: i64,
    pub identity_json: Option<String>,
    pub observed_exit: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunUserLayer {
    pub session_id: String,
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunUnreadOutput {
    pub run_id: String,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentRunInboxWake {
    pub run_id: String,
    pub delivery_id: String,
    pub wake_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentToolCall {
    pub run_id: String,
    pub sequence: i64,
    pub fence: i64,
    pub record_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentArtifact {
    pub id: String,
    pub run_id: String,
    pub step_sequence: Option<i64>,
    pub kind: String,
    pub relative_path: String,
    pub sha256_hex: String,
    pub size_bytes: i64,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentEgressDenial {
    pub run_id: String,
    pub host: String,
    pub port: i32,
    pub reason: String,
    pub count: i64,
    pub first_seen_at_ms: i64,
    pub last_seen_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredAgentEgressAllowed {
    pub run_id: String,
    pub sequence: i64,
    pub host: String,
    pub status: i32,
    pub elapsed_ms: i64,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusClockState {
    pub last_seen_ms: i64,
    pub last_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusRetentionCursor {
    pub sent_at_ms: i64,
    pub seq: i64,
    pub high_water_sent_at_ms: Option<i64>,
    pub high_water_seq: Option<i64>,
    pub receipt_message_id: Option<String>,
    pub receipt_id: Option<String>,
    pub receipt_phase: Option<String>,
    pub receipt_eligible: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusPrincipal {
    pub id: String,
    pub kind: String,
    pub run_id: Option<String>,
    pub session_id: Option<String>,
    pub repository_id: Option<String>,
    pub owner_instance: Option<String>,
    pub owner_fence: i64,
    pub created_at_ms: i64,
    pub retired_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusMailboxRow {
    pub principal_id: String,
    pub mode: String,
    pub pending_cap: i64,
    pub changed_at_ms: i64,
    pub revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusGrant {
    pub sender_id: String,
    pub recipient_id: String,
    pub scope_kind: String,
    pub scope_id: String,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusThread {
    pub id: String,
    pub kind: String,
    pub repository_id: Option<String>,
    pub review_ref: Option<String>,
    pub created_at_ms: i64,
    pub closed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusMessage {
    pub seq: i64,
    pub id: String,
    pub thread_id: String,
    pub sender_id: String,
    pub provenance: String,
    pub kind: String,
    pub body: String,
    pub body_digest: String,
    pub idempotency_key: String,
    pub parent_message_id: Option<String>,
    pub hop_count: i64,
    pub sent_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBusDeliveryRow {
    pub id: String,
    pub message_id: String,
    pub message_seq: i64,
    pub recipient_id: String,
    pub state: String,
    pub attempts: i64,
    pub claim_generation: i64,
    pub lease_owner: Option<String>,
    pub lease_fence: Option<i64>,
    pub claimed_at_ms: Option<i64>,
    pub leased_until_ms: Option<i64>,
    pub acked_at_ms: Option<i64>,
    pub refusal_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMicroVmSession {
    pub session_id: String,
    pub run_id: String,
    pub run_fence: i64,
    pub architecture: String,
    pub isolation_class: String,
    pub state: String,
    pub guest_digest: String,
    pub sidecar_digest: Option<String>,
    pub process_identity: String,
    pub scratch_path: String,
    pub worktree_identity: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub oauth_revoked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMicroVmResidue {
    pub session_id: String,
    pub kind: String,
    pub identifier: String,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredModelPoolBinding {
    pub run_id: String,
    pub generation: i64,
    pub account_id: String,
    pub model: Option<String>,
    pub lane: Option<String>,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub taken_at_ms: Option<i64>,
    pub released_at_ms: Option<i64>,
    pub limit_kind: Option<String>,
    pub limit_source: Option<String>,
    pub reset_kind: Option<String>,
    pub reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredModelPoolCapacitySample {
    pub observed_at_ms: i64,
    pub eligible_slots: i64,
    pub cooling_slots: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPoolHistoryRetention {
    pub terminal_run_age_ms: i64,
    pub max_terminal_runs: i64,
    pub binding_age_ms: Option<i64>,
    pub max_bindings: Option<i64>,
    pub capacity_sample_limit: i64,
    pub sweep_generation: i64,
    pub sweep_status: String,
    pub sweep_failure_reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSpending {
    pub used: u64,
    pub reserved: u64,
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredPoolState {
    pub state_json: String,
}

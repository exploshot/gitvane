use crate::agent_runtime::RunKind;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentTypeRunStats {
    pub kind: RunKind,
    pub run_count: u64,
    pub completed_count: u64,
    pub failed_count: u64,
    pub cancelled_count: u64,
    pub active_count: u64,
    pub total_duration_ms: u64,
    pub measured_duration_count: u64,
    pub cost_micros_usd: Option<u64>,
    pub measured_cost_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryAgentRunStats {
    pub repository_id: String,
    pub by_agent_type: Vec<AgentTypeRunStats>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", content = "value", rename_all = "camelCase")]
pub enum RepositoryAgentRunStatsOutcome {
    Ready(RepositoryAgentRunStats),
    RepositoryUnavailable,
}

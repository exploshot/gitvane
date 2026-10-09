use crate::agent_runtime::RunKind;
use serde::{Deserialize, Serialize};
use specta::Type;

pub const MAX_AGENT_RUN_TOKENS: u64 = 1_000_000_000_000;
pub const MAX_AGENT_RUN_COST_MICROS_USD: u64 = 1_000_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRunUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub cost_micros_usd: Option<u64>,
}

impl AgentRunUsage {
    pub fn valid(&self) -> bool {
        [
            self.input_tokens,
            self.output_tokens,
            self.cached_input_tokens,
            self.cache_creation_input_tokens,
        ]
        .into_iter()
        .all(|tokens| tokens.is_none_or(|count| count <= MAX_AGENT_RUN_TOKENS))
            && self.cost_micros_usd.is_none_or(|cost| cost <= MAX_AGENT_RUN_COST_MICROS_USD)
    }
}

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
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub measured_usage_count: u64,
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

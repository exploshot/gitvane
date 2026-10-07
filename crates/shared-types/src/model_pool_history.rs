use serde::{Deserialize, Serialize};
use specta::Type;

use crate::account_registry::AccountId;
use crate::agent_runtime::AgentRunId;
use crate::agent_tooling::{LimitSignal, ModelLane};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelPoolBinding {
    pub run_id: AgentRunId,
    #[specta(type = String)]
    pub account_id: AccountId,
    pub generation: u64,
    pub lane: Option<ModelLane>,
    pub vendor: Option<String>,
    pub model: Option<String>,
    pub version: Option<String>,
    pub taken_at_ms: Option<i64>,
    pub released_at_ms: Option<i64>,
    pub limit_signal: Option<LimitSignal>,
    pub limit_outcome: Option<ModelPoolLimitOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelPoolLimitOutcome {
    Requeued,
    WaitingForAccount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelAccountWindow {
    #[specta(type = String)]
    pub account_id: AccountId,
    pub window_start_ms: i64,
    pub lease_count: u32,
    pub rate_failures: u32,
    pub spend_cap_failures: u32,
    pub quota_failures: u32,
    pub unknown_failures: u32,
    pub observed_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelPoolCapacitySample {
    pub observed_at_ms: i64,
    pub eligible_slots: u32,
    pub cooling_slots: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ModelPoolObservability {
    Available {
        bindings: Vec<ModelPoolBinding>,
        accounts: Vec<ModelAccountWindow>,
        capacity: Vec<ModelPoolCapacitySample>,
    },
    Unavailable,
}

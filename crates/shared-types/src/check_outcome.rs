use serde::{Deserialize, Serialize};

use crate::provider::ProviderCheck;

pub const FORK_PIPELINE_NOT_COUNTED: &str = "fork_pipeline_not_counted";
const STARTED_BY_HAND: &str = "manual";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckOutcome {
    Passed,
    Failed,
    Cancelled,
    Neutral,
    Running,
    Pending,
    Unknown,
}

impl CheckOutcome {
    pub fn of(state: &str) -> Self {
        match state.to_ascii_lowercase().as_str() {
            "success" => Self::Passed,
            "failure" | "failed" | "error" | "timed_out" | "timedout" | "action_required"
            | "actionrequired" | "startup_failure" => Self::Failed,
            "cancelled" | "canceled" => Self::Cancelled,
            "neutral" | "skipped" | FORK_PIPELINE_NOT_COUNTED => Self::Neutral,
            "running"
            | "in_progress"
            | "preparing"
            | "waiting_for_resource"
            | "expected"
            | "pending" => Self::Running,
            "created" | "queued" | "scheduled" | "stale" | STARTED_BY_HAND => Self::Pending,
            _ => Self::Unknown,
        }
    }

    pub fn of_check(check: &ProviderCheck) -> Self {
        match &check.conclusion {
            Some(conclusion) if check.status != STARTED_BY_HAND => Self::of(conclusion),
            _ => Self::of(&check.status),
        }
    }
}

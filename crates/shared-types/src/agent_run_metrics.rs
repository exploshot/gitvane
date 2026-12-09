use serde::{Deserialize, Serialize};

use crate::agent_runtime::{AgentRunStep, RunState, RunStepKind, RunStepState};
use crate::repository_insights::AgentRunUsage;

pub const PROGRESS_STEP_KINDS: [RunStepKind; 5] = [
    RunStepKind::Admission,
    RunStepKind::WorktreeCreate,
    RunStepKind::RunnerStart,
    RunStepKind::Execution,
    RunStepKind::OutputArtifact,
];

const PERCENT_FULL: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum RunProgress {
    Unknown,
    Steps { completed: u32, total: u32 },
}

impl RunProgress {
    pub fn observe(state: RunState, steps: &[AgentRunStep]) -> Self {
        let total = PROGRESS_STEP_KINDS.len() as u32;
        if state == RunState::Completed {
            return Self::Steps { completed: total, total };
        }
        if steps.is_empty() {
            return Self::Unknown;
        }
        let completed = PROGRESS_STEP_KINDS
            .iter()
            .filter(|kind| {
                steps
                    .iter()
                    .any(|step| step.kind == **kind && step.state == RunStepState::Succeeded)
            })
            .count() as u32;
        Self::Steps { completed, total }
    }

    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Unknown => None,
            Self::Steps { completed, total } => u64::from(completed.min(total))
                .checked_mul(PERCENT_FULL)
                .and_then(|scaled| scaled.checked_div(u64::from(total)))
                .map(|percent| percent as u8),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum RunTokenUsage {
    NotReported,
    #[serde(rename_all = "camelCase")]
    Reported {
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cached_input_tokens: Option<u64>,
        cache_creation_input_tokens: Option<u64>,
    },
}

impl RunTokenUsage {
    pub fn observe(usage: Option<AgentRunUsage>) -> Self {
        match usage {
            Some(usage)
                if [
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cached_input_tokens,
                    usage.cache_creation_input_tokens,
                ]
                .iter()
                .any(Option::is_some) =>
            {
                Self::Reported {
                    input_tokens: usage.input_tokens,
                    output_tokens: usage.output_tokens,
                    cached_input_tokens: usage.cached_input_tokens,
                    cache_creation_input_tokens: usage.cache_creation_input_tokens,
                }
            }
            _ => Self::NotReported,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunMetrics {
    pub progress: RunProgress,
    pub tokens: RunTokenUsage,
}

impl AgentRunMetrics {
    pub fn observe(state: RunState, steps: &[AgentRunStep], usage: Option<AgentRunUsage>) -> Self {
        Self { progress: RunProgress::observe(state, steps), tokens: RunTokenUsage::observe(usage) }
    }
}

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::agent_runtime::{AgentRunStep, RunState, RunStepKind, RunStepState};

pub const PROGRESS_STEP_KINDS: [RunStepKind; 5] = [
    RunStepKind::Admission,
    RunStepKind::WorktreeCreate,
    RunStepKind::RunnerStart,
    RunStepKind::Execution,
    RunStepKind::OutputArtifact,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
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
            Self::Steps { completed, total } if total > 0 => {
                u8::try_from(u64::from(completed.min(total)) * 100 / u64::from(total)).ok()
            }
            Self::Steps { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunMetrics {
    pub progress: RunProgress,
}

impl AgentRunMetrics {
    pub fn observe(state: RunState, steps: &[AgentRunStep]) -> Self {
        Self { progress: RunProgress::observe(state, steps) }
    }
}

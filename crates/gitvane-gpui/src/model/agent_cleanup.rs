use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shared_types::AgentRunId;
use shared_types::agent_history::PoolHistoryRetentionSettings;
use workspace_runtime::agent_runs::KeptWorktree;

pub const HISTORY_DAY_MS: i64 = 24 * 60 * 60 * 1_000;
const DAY_STEP_MS: i64 = 5 * HISTORY_DAY_MS;
const MAX_HISTORY_MS: i64 = 3_650 * HISTORY_DAY_MS;
const RUN_STEP: u32 = 100;
const MAX_HISTORY_RUNS: u32 = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupAction {
    Days { up: bool },
    Runs { up: bool },
    Open(AgentRunId),
    AskDiscard(AgentRunId),
}

#[derive(Default)]
pub struct AgentCleanup {
    pub retention: Option<PoolHistoryRetentionSettings>,
    pub kept: Vec<KeptWorktree>,
    pub sizes: HashMap<AgentRunId, Option<u64>>,
    pub loaded_at_seconds: i64,
    measuring: Arc<AtomicBool>,
}

impl AgentCleanup {
    pub fn worktree(&self, run_id: AgentRunId) -> Option<&KeptWorktree> {
        self.kept.iter().find(|kept| kept.run_id == run_id)
    }

    pub fn step(&mut self, action: CleanupAction) -> Option<PoolHistoryRetentionSettings> {
        let settings = self.retention.as_mut()?;
        let before = *settings;
        match action {
            CleanupAction::Days { up } => {
                let step = if up { DAY_STEP_MS } else { -DAY_STEP_MS };
                let age = settings.terminal_run_age_ms.saturating_add(step);
                settings.terminal_run_age_ms = age.clamp(HISTORY_DAY_MS, MAX_HISTORY_MS);
            }
            CleanupAction::Runs { up } => {
                let runs = settings.max_terminal_runs;
                let next =
                    if up { runs.saturating_add(RUN_STEP) } else { runs.saturating_sub(RUN_STEP) };
                settings.max_terminal_runs = next.clamp(RUN_STEP, MAX_HISTORY_RUNS);
            }
            CleanupAction::Open(_) | CleanupAction::AskDiscard(_) => {}
        }
        (*settings != before).then_some(*settings)
    }

    pub fn measure(&mut self) -> Arc<AtomicBool> {
        self.cancel();
        self.measuring = Arc::default();
        Arc::clone(&self.measuring)
    }

    pub fn cancel(&self) {
        self.measuring.store(true, Ordering::Relaxed);
    }
}

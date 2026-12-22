use gpui::SharedString;
use shared_types::{AgentRun, AgentRunId};

use super::{run_state_label, run_title};
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRunEntry {
    pub run_id: AgentRunId,
    pub label: SharedString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewRunsIntent {
    Toggle(bool),
    Open(AgentRunId),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewRuns {
    entries: Vec<ReviewRunEntry>,
    open: bool,
}

impl ReviewRuns {
    pub fn set(&mut self, runs: &[AgentRun]) {
        self.entries = runs
            .iter()
            .map(|run| ReviewRunEntry {
                run_id: run.run_id,
                label: copy::review_run_label(&run_title(run), run_state_label(run.state)).into(),
            })
            .collect();
        self.open = false;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn entries(&self) -> &[ReviewRunEntry] {
        &self.entries
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn apply(&mut self, intent: ReviewRunsIntent) -> Option<AgentRunId> {
        let (open, run) = match intent {
            ReviewRunsIntent::Toggle(open) => (open, None),
            ReviewRunsIntent::Open(run) => (false, Some(run)),
        };
        self.open = open;
        run
    }
}

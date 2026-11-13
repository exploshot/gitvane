use shared_errors::{Error, Result};

use super::repository::LoadGate;

pub const SELECTION_RECHECK_LIMIT: u32 = 3;

#[derive(Debug, Default)]
pub struct SelectionChecks {
    gate: LoadGate,
    rechecks: u32,
    started_at_load: u64,
    held: Option<Vec<String>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CheckEffect {
    Stale,
    Clear,
    Keep,
    Defer,
    Recheck,
    Report(String),
}

impl SelectionChecks {
    pub fn reset(&mut self) {
        self.rechecks = 0;
    }

    pub fn started(&self) -> u64 {
        self.gate.current()
    }

    pub fn begin(&mut self, load_generation: u64) -> u64 {
        self.started_at_load = load_generation;
        self.held = None;
        self.gate.begin()
    }

    pub fn cancel(&mut self) {
        self.held = None;
        self.rechecks = 0;
        self.gate.begin();
    }

    pub fn hold(&mut self, members: Vec<String>) {
        self.held = Some(members);
    }

    pub fn release(&mut self, current: &[String]) -> bool {
        self.held.take().is_some_and(|held| held == current)
    }

    pub fn resolve(
        &mut self,
        generation: u64,
        load_generation: u64,
        members_unchanged: bool,
        outcome: Result<Vec<String>>,
    ) -> CheckEffect {
        if !self.gate.admits(generation) {
            return CheckEffect::Stale;
        }
        match outcome {
            Ok(_) if !members_unchanged => CheckEffect::Recheck,
            Ok(unreachable) if unreachable.is_empty() => {
                self.rechecks = 0;
                CheckEffect::Keep
            }
            Ok(_) if load_generation != self.started_at_load => CheckEffect::Defer,
            Ok(_) => {
                self.rechecks = 0;
                CheckEffect::Clear
            }
            Err(Error::Validation { .. } | Error::HistoryIndexRetry { .. })
                if self.rechecks < SELECTION_RECHECK_LIMIT =>
            {
                self.rechecks += 1;
                CheckEffect::Recheck
            }
            Err(error) => CheckEffect::Report(error.to_string()),
        }
    }
}

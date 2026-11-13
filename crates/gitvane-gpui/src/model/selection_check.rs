use shared_errors::{Error, Result};

use super::repository::LoadGate;

pub const SELECTION_RECHECK_LIMIT: u32 = 3;

#[derive(Debug, Default)]
pub struct SelectionChecks {
    gate: LoadGate,
    rechecks: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CheckEffect {
    Stale,
    Clear,
    Keep,
    Recheck,
    Report(String),
}

impl SelectionChecks {
    pub fn reset(&mut self) {
        self.rechecks = 0;
    }

    pub fn begin(&mut self) -> u64 {
        self.gate.begin()
    }

    pub fn resolve(
        &mut self,
        generation: u64,
        members_unchanged: bool,
        outcome: Result<Vec<String>>,
    ) -> CheckEffect {
        if !self.gate.admits(generation) {
            return CheckEffect::Stale;
        }
        match outcome {
            Ok(_) if !members_unchanged => CheckEffect::Recheck,
            Ok(unreachable) => {
                self.rechecks = 0;
                if unreachable.is_empty() { CheckEffect::Keep } else { CheckEffect::Clear }
            }
            Err(Error::Validation { .. }) if self.rechecks < SELECTION_RECHECK_LIMIT => {
                self.rechecks += 1;
                CheckEffect::Recheck
            }
            Err(error) => CheckEffect::Report(error.to_string()),
        }
    }
}

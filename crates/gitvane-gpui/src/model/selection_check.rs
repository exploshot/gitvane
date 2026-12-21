use shared_errors::{Error, Result};

use super::repository::LoadGate;
use crate::jobs::is_superseded;

pub const SELECTION_RECHECK_LIMIT: u32 = 3;

#[derive(Debug, Default)]
pub struct SelectionChecks {
    gate: LoadGate,
    rechecks: u32,
    deferred: bool,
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
    pub fn defer(&mut self) {
        self.rechecks = 0;
        self.deferred = true;
    }

    pub fn started(&self) -> u64 {
        self.gate.current()
    }

    pub fn begin(&mut self) -> u64 {
        self.deferred = false;
        self.gate.begin()
    }

    pub fn cancel(&mut self) {
        self.deferred = false;
        self.rechecks = 0;
        self.gate.begin();
    }

    pub fn take_deferred(&mut self) -> bool {
        std::mem::take(&mut self.deferred)
    }

    pub fn resolve(
        &mut self,
        generation: u64,
        load_in_flight: bool,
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
            Ok(_) if load_in_flight => {
                self.deferred = true;
                CheckEffect::Defer
            }
            Ok(_) => {
                self.rechecks = 0;
                CheckEffect::Clear
            }
            Err(error) if load_in_flight && is_superseded(&error) => {
                self.deferred = true;
                CheckEffect::Defer
            }
            Err(error)
                if self.rechecks < SELECTION_RECHECK_LIMIT
                    && (is_superseded(&error)
                        || matches!(
                            error,
                            Error::Validation { .. } | Error::HistoryIndexRetry { .. }
                        )) =>
            {
                self.rechecks += 1;
                CheckEffect::Recheck
            }
            Err(error) => CheckEffect::Report(error.to_string()),
        }
    }
}

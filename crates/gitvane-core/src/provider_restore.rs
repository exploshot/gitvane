use std::sync::atomic::{AtomicU8, Ordering};

use shared_types::provider::ProviderAccountListing;

const RESTORE_NOT_STARTED: u8 = 0;
const RESTORE_RUNNING: u8 = 1;
const RESTORE_FINISHED: u8 = 2;

#[derive(Debug, Clone)]
pub enum ProviderRestoreOutcome {
    Restored(ProviderAccountListing),
    AlreadyClaimed,
}

#[derive(Debug)]
pub struct ProviderRestoreGate {
    state: AtomicU8,
}

impl Default for ProviderRestoreGate {
    fn default() -> Self {
        Self { state: AtomicU8::new(RESTORE_NOT_STARTED) }
    }
}

impl ProviderRestoreGate {
    pub fn claim(&self) -> Option<ProviderRestoreClaim<'_>> {
        self.begin().then_some(ProviderRestoreClaim { gate: self, settled: false })
    }

    pub fn begin(&self) -> bool {
        self.transition(RESTORE_NOT_STARTED, RESTORE_RUNNING)
    }

    pub fn finish(&self, succeeded: bool) {
        let next = if succeeded { RESTORE_FINISHED } else { RESTORE_NOT_STARTED };
        self.state.store(next, Ordering::Release);
    }

    pub fn allow_retry(&self) -> bool {
        self.transition(RESTORE_FINISHED, RESTORE_NOT_STARTED)
    }

    fn transition(&self, from: u8, to: u8) -> bool {
        self.state.compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
}

#[derive(Debug)]
pub struct ProviderRestoreClaim<'a> {
    gate: &'a ProviderRestoreGate,
    settled: bool,
}

impl ProviderRestoreClaim<'_> {
    pub fn settle(mut self, succeeded: bool) {
        self.gate.finish(succeeded);
        self.settled = true;
    }
}

impl Drop for ProviderRestoreClaim<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.gate.finish(false);
        }
    }
}

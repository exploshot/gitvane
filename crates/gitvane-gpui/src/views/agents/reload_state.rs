use std::time::{Duration, Instant};

use super::AgentsView;
use crate::copy;
use crate::pull_requests::PollBackoff;

#[derive(Clone, Copy)]
pub(super) struct RunsJob {
    pub label: Option<&'static str>,
    pub failure: &'static str,
    pub group: &'static str,
    pub reload: bool,
    pub failed: Option<fn(&mut AgentsView)>,
}

impl RunsJob {
    pub fn new(label: Option<&'static str>, failure: &'static str, group: &'static str) -> Self {
        Self { label, failure, group, reload: false, failed: None }
    }

    pub fn load(label: Option<&'static str>) -> Self {
        Self::new(label, copy::AGENT_RUNS_LOAD_FAILED, copy::AGENT_RUNS_LOAD_GROUP)
    }

    pub fn failing(self, failed: fn(&mut AgentsView)) -> Self {
        Self { failed: Some(failed), ..self }
    }

    pub fn refreshing(label: Option<&'static str>) -> Self {
        Self::new(label, copy::AGENT_RUNS_LOAD_FAILED, copy::AGENT_RUNS_METRICS_GROUP)
    }

    pub fn reloading(self) -> Self {
        Self { reload: true, ..self }
    }
}

#[derive(Clone, Copy)]
pub(super) struct FlowJob {
    pub label: &'static str,
    pub failure: &'static str,
    pub group: &'static str,
    pub pending: bool,
}

impl FlowJob {
    pub fn pending(label: &'static str, failure: &'static str, group: &'static str) -> Self {
        Self { label, failure, group, pending: true }
    }

    pub fn action(label: &'static str, failure: &'static str) -> Self {
        Self::pending(label, failure, copy::FLOWS_ACTION_GROUP)
    }

    pub fn quiet(label: &'static str, failure: &'static str, group: &'static str) -> Self {
        Self { label, failure, group, pending: false }
    }
}

pub(super) struct ReloadState {
    in_flight: bool,
    wait: Duration,
    retry_after: Option<Instant>,
}

impl Default for ReloadState {
    fn default() -> Self {
        Self { in_flight: false, wait: PollBackoff::DEFAULT.initial, retry_after: None }
    }
}

impl ReloadState {
    pub fn in_flight(&self) -> bool {
        self.in_flight
    }

    pub fn begin(&mut self) {
        self.in_flight = true;
    }

    pub fn succeeded(&mut self) {
        *self = Self::default();
    }

    pub fn failed(&mut self, now: Instant) {
        self.in_flight = false;
        self.retry_after = Some(now + self.wait);
        self.wait = PollBackoff::DEFAULT.next(self.wait);
    }

    pub fn due(&self, now: Instant) -> bool {
        !self.in_flight && self.retry_after.is_none_or(|at| now >= at)
    }
}

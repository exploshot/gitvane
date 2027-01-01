use crate::element_ids;
use std::time::{Duration, Instant};

use super::AgentsView;
use crate::copy;
use crate::model::PendingAgentStart;
use crate::pull_requests::PollBackoff;

#[derive(Clone)]
pub(super) struct RunsJob {
    pub label: Option<::texts::Text>,
    pub failure: ::texts::Text,
    pub group: &'static str,
    pub reload: bool,
    pub flow: bool,
    pub pending: bool,
    pub of_listed_run: bool,
    pub failed: Option<fn(&mut AgentsView)>,
    pub start: Option<PendingAgentStart>,
}

impl RunsJob {
    pub fn new(label: Option<::texts::Text>, failure: ::texts::Text, group: &'static str) -> Self {
        Self {
            label,
            failure,
            group,
            reload: false,
            flow: false,
            pending: false,
            of_listed_run: false,
            failed: None,
            start: None,
        }
    }

    pub fn of_listed_run(self) -> Self {
        Self { of_listed_run: true, ..self }
    }

    pub fn starting(self, start: PendingAgentStart) -> Self {
        Self { start: Some(start), ..self }
    }

    pub fn load(label: Option<::texts::Text>) -> Self {
        Self::new(label, copy::AGENT_RUNS_LOAD_FAILED, element_ids::AGENT_RUNS_LOAD_GROUP)
    }

    pub fn failing(self, failed: fn(&mut AgentsView)) -> Self {
        Self { failed: Some(failed), ..self }
    }

    pub fn flow(label: ::texts::Text, failure: ::texts::Text, group: &'static str) -> Self {
        Self { flow: true, ..Self::new(Some(label), failure, group) }
    }

    pub fn pending(label: ::texts::Text, failure: ::texts::Text, group: &'static str) -> Self {
        Self { pending: true, ..Self::flow(label, failure, group) }
    }

    pub fn action(label: ::texts::Text, failure: ::texts::Text) -> Self {
        Self::pending(label, failure, element_ids::FLOWS_ACTION_GROUP)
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

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared_types::agent_runtime::AgentRunId;
use tokio::time::Instant;

pub const DISPATCH_BACKOFF_INITIAL: Duration = Duration::from_millis(250);
pub const DISPATCH_BACKOFF_MAX: Duration = Duration::from_secs(30);
const DISPATCH_BACKOFF_FACTOR: u32 = 2;

struct BackoffEntry {
    delay: Duration,
    retry_at: Instant,
}

#[derive(Default)]
pub struct DispatchBackoff {
    entries: HashMap<AgentRunId, BackoffEntry>,
}

impl DispatchBackoff {
    pub fn is_waiting(&self, run_id: AgentRunId, now: Instant) -> bool {
        self.entries.get(&run_id).is_some_and(|entry| now < entry.retry_at)
    }

    pub fn record_conflict(&mut self, run_id: AgentRunId, now: Instant) {
        let delay = self.entries.get(&run_id).map_or(DISPATCH_BACKOFF_INITIAL, |entry| {
            entry.delay.saturating_mul(DISPATCH_BACKOFF_FACTOR).min(DISPATCH_BACKOFF_MAX)
        });
        self.entries.insert(run_id, BackoffEntry { delay, retry_at: now + delay });
    }

    pub fn delay(&self, run_id: AgentRunId) -> Option<Duration> {
        self.entries.get(&run_id).map(|entry| entry.delay)
    }

    pub fn clear(&mut self, run_id: AgentRunId) {
        self.entries.remove(&run_id);
    }

    pub fn retain_queued(&mut self, queued: &HashSet<AgentRunId>) {
        self.entries.retain(|run_id, _| queued.contains(run_id));
    }

    pub fn tracked_runs(&self) -> usize {
        self.entries.len()
    }
}

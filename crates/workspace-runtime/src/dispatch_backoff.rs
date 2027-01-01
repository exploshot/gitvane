use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::AgentRunId;
use tokio::time::Instant;

pub const DISPATCH_BACKOFF_INITIAL: Duration = Duration::from_millis(250);
pub const DISPATCH_BACKOFF_MAX: Duration = Duration::from_secs(30);
pub const HELD_FAILS_AFTER: Duration = Duration::from_secs(60);
const DISPATCH_BACKOFF_FACTOR: u32 = 2;

struct BackoffEntry {
    delay: Duration,
    retry_at: Instant,
    held: Option<(String, Instant)>,
}

#[derive(Default)]
pub struct DispatchBackoff {
    entries: HashMap<AgentRunId, BackoffEntry>,
    sign_in_waits: HashSet<AgentRunId>,
    supply: Option<(HashSet<AgentRunId>, HashMap<AccountId, usize>)>,
}

impl DispatchBackoff {
    pub fn is_waiting(&self, run_id: AgentRunId, now: Instant) -> bool {
        self.entries.get(&run_id).is_some_and(|entry| now < entry.retry_at)
    }

    pub fn record_conflict(&mut self, run_id: AgentRunId, now: Instant) {
        self.record(run_id, now, None);
    }

    pub fn record_held(&mut self, run_id: AgentRunId, now: Instant, holders: &str) -> bool {
        let since = match self.entries.get(&run_id).and_then(|entry| entry.held.as_ref()) {
            Some((held, since)) if held == holders => *since,
            Some(_) | None => now,
        };
        self.record(run_id, now, Some((holders.to_owned(), since)));
        now.duration_since(since) >= HELD_FAILS_AFTER
    }

    fn record(&mut self, run_id: AgentRunId, now: Instant, held: Option<(String, Instant)>) {
        let delay = self.entries.get(&run_id).map_or(DISPATCH_BACKOFF_INITIAL, |entry| {
            entry.delay.saturating_mul(DISPATCH_BACKOFF_FACTOR).min(DISPATCH_BACKOFF_MAX)
        });
        self.entries.insert(run_id, BackoffEntry { delay, retry_at: now + delay, held });
    }

    pub fn delay(&self, run_id: AgentRunId) -> Option<Duration> {
        self.entries.get(&run_id).map(|entry| entry.delay)
    }

    pub fn clear(&mut self, run_id: AgentRunId) {
        self.entries.remove(&run_id);
    }

    pub fn set_sign_in_wait(&mut self, run_id: AgentRunId, waits: bool) {
        if waits {
            self.sign_in_waits.insert(run_id);
        } else {
            self.sign_in_waits.remove(&run_id);
        }
    }

    pub fn waits_for_sign_in(&self, run_id: AgentRunId) -> bool {
        self.sign_in_waits.contains(&run_id)
    }

    pub fn observe_sign_ins(
        &mut self,
        held: HashSet<AgentRunId>,
        sign_ins: HashMap<AccountId, usize>,
    ) {
        let freed = self.supply.as_ref().is_some_and(|(seen_held, seen_sign_ins)| {
            !seen_held.is_subset(&held) || *seen_sign_ins != sign_ins
        });
        if freed {
            self.entries.retain(|run_id, _| !self.sign_in_waits.contains(run_id));
        }
        self.supply = Some((held, sign_ins));
    }

    pub fn retain_queued(&mut self, queued: &HashSet<AgentRunId>) {
        self.sign_in_waits.retain(|run_id| queued.contains(run_id));
        self.entries.retain(|run_id, _| queued.contains(run_id));
    }
}

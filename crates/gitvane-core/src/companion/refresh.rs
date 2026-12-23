use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

const MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
const READ_WINDOW: Duration = Duration::from_secs(60);
const READS_PER_WINDOW: usize = 30;

#[derive(Default)]
struct Slot {
    finished: Arc<Mutex<Option<Instant>>>,
    started: Mutex<Option<Instant>>,
    failed: AtomicBool,
}

pub(super) struct Turn {
    slot: Arc<Slot>,
    finished: OwnedMutexGuard<Option<Instant>>,
}

impl Turn {
    pub(super) fn finish(self, failed: bool) {
        self.slot.failed.store(failed, Ordering::Release);
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *self.finished = Some(Instant::now());
    }
}

pub(super) enum Claim {
    Turn(Turn),
    Recent,
    Spent,
}

#[derive(Default)]
pub(super) struct Refreshes {
    slots: Mutex<BTreeMap<String, Arc<Slot>>>,
    reads: Mutex<VecDeque<Instant>>,
}

impl Refreshes {
    pub(super) async fn turn(&self, key: &str) -> Claim {
        let slot = Arc::clone(self.slots.lock().await.entry(key.to_owned()).or_default());
        let Ok(finished) = Arc::clone(&slot.finished).try_lock_owned() else {
            return Claim::Recent;
        };
        if finished.is_some_and(|at| at.elapsed() < MIN_REFRESH_INTERVAL) {
            return Claim::Recent;
        }
        if !self.admit().await {
            return Claim::Spent;
        }
        *slot.started.lock().await = Some(Instant::now());
        Claim::Turn(Turn { slot, finished })
    }

    pub(super) async fn admit(&self) -> bool {
        self.admit_within(READS_PER_WINDOW).await
    }

    pub(super) async fn admit_within(&self, limit: usize) -> bool {
        let mut reads = self.reads.lock().await;
        let now = Instant::now();
        while reads.front().is_some_and(|at| now.duration_since(*at) >= READ_WINDOW) {
            reads.pop_front();
        }
        if reads.len() >= limit {
            return false;
        }
        reads.push_back(now);
        true
    }

    pub(super) async fn tried(&self, key: &str) -> bool {
        let Some(slot) = self.slot(key).await else { return false };
        match slot.finished.try_lock() {
            Ok(finished) => finished.is_some(),
            Err(_) => true,
        }
    }

    pub(super) async fn troubled(
        &self,
        key: &str,
        patience: Duration,
        stored_age: Option<Duration>,
    ) -> bool {
        let Some(slot) = self.slot(key).await else { return false };
        let failed = slot.failed.load(Ordering::Acquire);
        match slot.finished.try_lock() {
            Ok(finished) => {
                failed
                    && !finished.is_some_and(|at| stored_age.is_some_and(|age| age < at.elapsed()))
            }
            Err(_) => {
                failed || slot.started.lock().await.is_some_and(|at| at.elapsed() >= patience)
            }
        }
    }

    pub(super) async fn forget(&self, prefix: &str) {
        self.slots.lock().await.retain(|key, _| !key.starts_with(prefix));
    }

    async fn slot(&self, key: &str) -> Option<Arc<Slot>> {
        self.slots.lock().await.get(key).map(Arc::clone)
    }
}

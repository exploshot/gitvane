use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

const MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(30);

type Slot = Arc<Mutex<Option<Instant>>>;

pub(super) type Turn = OwnedMutexGuard<Option<Instant>>;

#[derive(Default)]
pub(super) struct Refreshes {
    slots: Mutex<BTreeMap<String, Slot>>,
}

impl Refreshes {
    pub(super) async fn turn(&self, key: &str) -> Option<Turn> {
        let slot = Arc::clone(self.slots.lock().await.entry(key.to_owned()).or_default());
        let mut turn = slot.try_lock_owned().ok()?;
        if turn.is_some_and(|at| at.elapsed() < MIN_REFRESH_INTERVAL) {
            return None;
        }
        *turn = Some(Instant::now());
        Some(turn)
    }

    pub(super) async fn tried(&self, key: &str) -> bool {
        self.slots.lock().await.contains_key(key)
    }

    pub(super) async fn forget(&self, prefix: &str) {
        self.slots.lock().await.retain(|key, _| !key.starts_with(prefix));
    }
}

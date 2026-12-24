use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use shared_errors::{Error, Result};
use team_docs::{RelayedPresence, SpaceId};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use crate::presence::PRESENCE_LOCK_POISONED;

const RECEIVED_FRAMES: usize = 256;
const STALE_AFTER: Duration = Duration::from_secs(1);

type Waiting = HashMap<SpaceId, (Instant, Option<Vec<u8>>)>;

pub struct RelayLink {
    waiting: Mutex<Waiting>,
    posted: Notify,
    sink: mpsc::Sender<RelayedPresence>,
    received: tokio::sync::Mutex<mpsc::Receiver<RelayedPresence>>,
}

impl Default for RelayLink {
    fn default() -> Self {
        let (sink, received) = mpsc::channel(RECEIVED_FRAMES);
        Self {
            waiting: Mutex::default(),
            posted: Notify::new(),
            sink,
            received: tokio::sync::Mutex::new(received),
        }
    }
}

impl RelayLink {
    fn waiting(&self) -> Result<MutexGuard<'_, Waiting>> {
        self.waiting
            .lock()
            .map_err(|_| Error::Validation { reason: PRESENCE_LOCK_POISONED.to_owned() })
    }

    pub fn post(&self, space: SpaceId, frame: Option<Vec<u8>>) -> Result<()> {
        self.waiting()?.insert(space, (Instant::now(), frame));
        self.posted.notify_one();
        Ok(())
    }

    pub async fn posted(&self) {
        self.posted.notified().await;
    }

    pub fn take(&self) -> Result<Vec<(SpaceId, Option<Vec<u8>>)>> {
        Ok(self
            .waiting()?
            .drain()
            .filter(|(_, (since, frame))| frame.is_none() || since.elapsed() < STALE_AFTER)
            .map(|(space, (_, frame))| (space, frame))
            .collect())
    }

    pub fn clear(&self) -> Result<()> {
        self.waiting()?.clear();
        Ok(())
    }

    pub fn sink(&self) -> mpsc::Sender<RelayedPresence> {
        self.sink.clone()
    }

    pub async fn received(&self) -> Option<RelayedPresence> {
        self.received.lock().await.recv().await
    }
}

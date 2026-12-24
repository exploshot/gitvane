use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use shared_errors::{Error, Result};
use team_docs::{Anchor, RelayedPresence, SpaceId};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use crate::presence::PRESENCE_LOCK_POISONED;

const RECEIVED_FRAMES: usize = 256;
const STALE_AFTER: Duration = Duration::from_secs(1);

type Waiting = HashMap<(SpaceId, Option<Anchor>), (Instant, Option<Vec<u8>>)>;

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

    pub(crate) fn post(&self, space: SpaceId, document: Anchor, frame: Vec<u8>) -> Result<()> {
        let mut waiting = self.waiting()?;
        waiting.remove(&(space, None));
        waiting.insert((space, Some(document)), (Instant::now(), Some(frame)));
        drop(waiting);
        self.posted.notify_one();
        Ok(())
    }

    pub(crate) fn leave(&self, space: SpaceId) -> Result<()> {
        let mut waiting = self.waiting()?;
        waiting.retain(|(held, _), _| *held != space);
        waiting.insert((space, None), (Instant::now(), None));
        drop(waiting);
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
            .map(|((space, _), (_, frame))| (space, frame))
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

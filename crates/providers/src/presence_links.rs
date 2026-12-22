use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use iroh::endpoint::{Connection, VarInt};
use shared_errors::{Error, Result};
use team_docs::{DeviceId, PRESENCE_FRAME_BYTES, PresenceExchange};
use tokio::time::Instant;

const FRAME_WINDOW: Duration = Duration::from_secs(1);
const MAX_FRAMES_PER_WINDOW: u32 = 60;
const CLOSE_LEFT: u32 = 0;
const CLOSE_REFUSED: u32 = 1;
const REASON_LEFT: &[u8] = b"left";
const REASON_REFUSED: &[u8] = b"not here";
const LINKS_LOCK_POISONED: &str = "presence link lock poisoned";
const FRAME_REFUSED: &str = "a presence frame was refused";
const FRAME_NOT_SENT: &str = "a presence frame was not sent";

struct Link {
    connection: Connection,
    dialled_by: DeviceId,
}

pub struct PresenceLinks {
    own: DeviceId,
    held: Mutex<HashMap<DeviceId, Link>>,
}

struct FrameBudget {
    since: Instant,
    taken: u32,
}

impl FrameBudget {
    fn take(&mut self) -> bool {
        if self.since.elapsed() >= FRAME_WINDOW {
            *self = Self { since: Instant::now(), taken: 0 };
        }
        self.taken = self.taken.saturating_add(1);
        self.taken <= MAX_FRAMES_PER_WINDOW
    }
}

impl PresenceLinks {
    pub(crate) fn new(own: DeviceId) -> Self {
        Self { own, held: Mutex::default() }
    }

    pub(crate) fn own(&self) -> DeviceId {
        self.own
    }

    fn held(&self) -> Result<MutexGuard<'_, HashMap<DeviceId, Link>>> {
        self.held.lock().map_err(|_| Error::Validation { reason: LINKS_LOCK_POISONED.to_owned() })
    }

    pub fn linked(&self) -> Result<HashSet<DeviceId>> {
        Ok(self.held()?.keys().copied().collect())
    }

    pub fn retain(&self, wanted: &HashSet<DeviceId>) -> Result<()> {
        for (_, link) in self.held()?.extract_if(|peer, _| !wanted.contains(peer)) {
            link.connection.close(VarInt::from_u32(CLOSE_LEFT), REASON_LEFT);
        }
        Ok(())
    }

    pub fn send(&self, peers: &[DeviceId], frame: &[u8]) -> Result<()> {
        let held = self.held()?;
        for (peer, link) in peers.iter().filter_map(|peer| Some((peer, held.get(peer)?))) {
            if let Err(error) = link.connection.send_datagram(frame.to_vec().into()) {
                tracing::debug!(peer = %peer.to_hex(), %error, "{FRAME_NOT_SENT}");
            }
        }
        Ok(())
    }

    fn keep(&self, peer: DeviceId, connection: &Connection, dialled_by: DeviceId) -> Result<bool> {
        let mut held = self.held()?;
        let first = if self.own.as_bytes() < peer.as_bytes() { self.own } else { peer };
        let replaces = held.get(&peer).is_none_or(|link| {
            link.connection.close_reason().is_some()
                || link.dialled_by == dialled_by
                || dialled_by == first
        });
        if replaces {
            let link = Link { connection: connection.clone(), dialled_by };
            if let Some(older) = held.insert(peer, link) {
                older.connection.close(VarInt::from_u32(CLOSE_LEFT), REASON_LEFT);
            }
        }
        Ok(replaces)
    }

    fn release(&self, peer: &DeviceId, connection: &Connection) -> Result<bool> {
        let mut held = self.held()?;
        let current = held
            .get(peer)
            .is_some_and(|link| link.connection.stable_id() == connection.stable_id());
        if current {
            held.remove(peer);
        }
        Ok(current)
    }

    pub(crate) async fn hold<P: PresenceExchange>(
        &self,
        peer: DeviceId,
        connection: Connection,
        dialled_by: DeviceId,
        presence: &P,
    ) -> Result<()> {
        if !presence.admits(&peer)? || !self.keep(peer, &connection, dialled_by)? {
            connection.close(VarInt::from_u32(CLOSE_REFUSED), REASON_REFUSED);
            return Ok(());
        }
        let mut budget = FrameBudget { since: Instant::now(), taken: 0 };
        while let Ok(frame) = connection.read_datagram().await {
            if frame.len() != PRESENCE_FRAME_BYTES || !budget.take() {
                continue;
            }
            if let Err(error) = presence.hear(&peer, &frame) {
                tracing::debug!(peer = %peer.to_hex(), %error, "{FRAME_REFUSED}");
            }
        }
        if self.release(&peer, &connection)? { presence.gone(&peer) } else { Ok(()) }
    }
}

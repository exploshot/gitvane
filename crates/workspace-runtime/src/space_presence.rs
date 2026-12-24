use std::collections::{BTreeMap, HashMap, HashSet};
use std::mem::take;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use shared_errors::{Error, RelaySpaceError, Result};
use shared_types::PointerSharing;
use store::SqlStore;
use team_docs::{
    Anchor, AnchoredPoint, DeviceId, KeyVault, LivePresence, PresenceFrame, RelayedPresence,
    SpaceId, SpaceIdentity, SpaceKeys, refuse,
};
use tokio::sync::{Notify, OnceCell};
use tokio::time::{Instant, sleep_until};

use crate::live_spaces::space_identity;
use crate::multiplan::now_ms;
use crate::operational_settings::app_settings;
use crate::presence::PRESENCE_LOCK_POISONED;
use crate::relay_presence::RelayLink;
use crate::space_programmes::{
    ProgrammeAuthor, ProgrammeChannel, is_in_a_space, programme_channels,
};

const SEND_INTERVAL: Duration = Duration::from_millis(50);
const HEARTBEAT: Duration = Duration::from_secs(2);
const SILENT_AFTER: Duration = Duration::from_secs(10);
const POINTER_IDLE: Duration = Duration::from_secs(30);
const MOVED_AFTER: Duration = Duration::from_secs(5);
const TYPING_HOLD: Duration = Duration::from_secs(3);
const COUNTER_KEPT: Duration = Duration::from_secs(120);
const COUNTERS_PER_AUTHOR: usize = 64;
const RELAY_CLOCK_WINDOW_MS: u64 = 60_000;
const CLOCK_APART: &str = "a member stays unseen over the relay: the clocks differ too much";
const RELAY_NOT_CLOSED: &str = "the state of relayed presence was not cleared";
const PLAN_REACH: i32 = 20 * PLAN_POINT_UNIT;
pub const PLAN_POINT_UNIT: i32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPoint {
    pub plan: String,
    pub across: i32,
    pub down: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanPresence {
    pub cursor: Option<PlanPoint>,
    pub selection: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresentMember {
    pub author: ProgrammeAuthor,
    pub shown: PlanPresence,
    pub typing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followed {
    Joined,
    Unanswered,
    Apart,
}

pub struct PresenceDelivery {
    pub devices: Vec<DeviceId>,
    pub frame: Vec<u8>,
}

struct Channel {
    identity: Arc<SpaceIdentity>,
    keys: Arc<SpaceKeys>,
    document: Anchor,
    anchors: BTreeMap<String, Anchor>,
    plans: BTreeMap<Anchor, String>,
}

impl Channel {
    fn new(source: ProgrammeChannel, identity: Arc<SpaceIdentity>) -> Result<Self> {
        let ProgrammeChannel { keys, document, plans: named, .. } = source;
        let mut anchors = BTreeMap::new();
        let mut plans = BTreeMap::new();
        for (shown, plan) in named {
            let anchor = Anchor::of(&plan)?;
            plans.insert(anchor, shown.clone());
            anchors.insert(shown, anchor);
        }
        Ok(Self { identity, keys, document: Anchor::of(&document)?, anchors, plans })
    }

    fn others(&self) -> impl Iterator<Item = (DeviceId, &str)> {
        let own = self.identity.device_id();
        self.keys.present_devices().filter(move |(device, _)| *device != own)
    }

    fn anchored(&self, shown: &PlanPresence, typing: bool) -> LivePresence {
        let anchor = |plan: &String| self.anchors.get(plan).copied();
        LivePresence {
            cursor: shown.cursor.as_ref().and_then(|point| {
                let PlanPoint { plan, across, down } = point;
                Some(AnchoredPoint { anchor: anchor(plan)?, across: *across, down: *down })
            }),
            selection: shown.selection.as_ref().and_then(anchor),
            typing,
        }
    }

    fn covers(&self, plan: Option<&str>) -> bool {
        plan.is_none_or(|plan| self.anchors.contains_key(plan))
    }

    fn named(&self, state: &LivePresence) -> PlanPresence {
        let plan = |anchor: Anchor| self.plans.get(&anchor).cloned();
        PlanPresence {
            cursor: state.cursor.and_then(|AnchoredPoint { anchor, across, down }| {
                let within = |offset: i32| offset.clamp(-PLAN_REACH, PLAN_REACH);
                Some(PlanPoint { plan: plan(anchor)?, across: within(across), down: within(down) })
            }),
            selection: state.selection.and_then(plan),
        }
    }
}

struct Typed {
    plan: Option<String>,
    at: Instant,
}

struct Heard {
    at: Instant,
    state: LivePresence,
}

#[derive(Default)]
struct Trust {
    counters: HashMap<(Anchor, DeviceId), (u64, Instant)>,
    devices: HashMap<String, (DeviceId, Instant)>,
    clock_apart: HashSet<DeviceId>,
}

impl Trust {
    fn newer(&mut self, frame: &PresenceFrame, now: Instant) -> bool {
        self.counters.retain(|_, (_, at)| now.duration_since(*at) < COUNTER_KEPT);
        let key = (frame.document, frame.author);
        let held = self.counters.get(&key).map(|(counter, _)| *counter);
        let newer = held.is_none_or(|held| held < frame.counter);
        if held.is_none() {
            self.make_room(frame.author);
        }
        if newer {
            self.counters.insert(key, (frame.counter, now));
        }
        newer
    }

    fn make_room(&mut self, author: DeviceId) {
        let own = self.counters.iter().filter(|((_, held), _)| *held == author);
        if own.clone().count() < COUNTERS_PER_AUTHOR {
            return;
        }
        if let Some(oldest) = own.min_by_key(|(_, (_, at))| *at).map(|(key, _)| *key) {
            self.counters.remove(&oldest);
        }
    }

    fn seat(&mut self, device: String, author: DeviceId, now: Instant) {
        let live_elsewhere = self.devices.iter().any(|(other, (held, at))| {
            *held == author && *other != device && now.duration_since(*at) < SILENT_AFTER
        });
        if !live_elsewhere {
            self.devices.retain(|_, (held, _)| *held != author);
            self.devices.insert(device, (author, now));
        }
    }
}

#[derive(Default)]
struct Room {
    programme: Option<String>,
    channels: Vec<Channel>,
    failure: Option<Error>,
    shown: PlanPresence,
    pointed_at: Option<Instant>,
    typed: Option<Typed>,
    changed: bool,
    sent_at: Option<Instant>,
    counter: u64,
    heard: HashMap<(Anchor, DeviceId), Heard>,
    trust: Trust,
}

fn within(at: Option<Instant>, hold: Duration, now: Instant) -> bool {
    at.is_some_and(|at| now.duration_since(at) < hold)
}

impl Room {
    fn typing(&self, now: Instant) -> Option<&Typed> {
        self.typed.as_ref().filter(|typed| within(Some(typed.at), TYPING_HOLD, now))
    }

    fn next_send(&self) -> Option<Instant> {
        if self.channels.is_empty() {
            return None;
        }
        let paced = self.channels.iter().map(|_| SEND_INTERVAL).sum();
        let wait = if self.changed { paced } else { HEARTBEAT };
        Some(self.sent_at.map_or_else(Instant::now, |sent| sent + wait))
    }
}

pub struct RelayOpen<'a>(&'a SpacePresence);

impl Drop for RelayOpen<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.relay_closed() {
            tracing::warn!(%error, "{RELAY_NOT_CLOSED}");
        }
    }
}

pub struct SpacePresence {
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    identity: OnceCell<Arc<SpaceIdentity>>,
    room: Mutex<Room>,
    aimed: Notify,
    due: Notify,
    heard: Notify,
    relay: RelayLink,
}

impl SpacePresence {
    pub fn new(store: Arc<SqlStore>, vault: Arc<dyn KeyVault + Send + Sync>) -> Self {
        Self {
            store,
            vault,
            identity: OnceCell::new(),
            room: Mutex::default(),
            aimed: Notify::new(),
            due: Notify::new(),
            heard: Notify::new(),
            relay: RelayLink::default(),
        }
    }

    fn room(&self) -> Result<MutexGuard<'_, Room>> {
        self.room
            .lock()
            .map_err(|_| Error::Validation { reason: PRESENCE_LOCK_POISONED.to_owned() })
    }

    pub fn follow(&self, programme: Option<&str>) -> Result<Followed> {
        let sharing = match programme {
            Some(_) => app_settings(&self.store).map(|settings| settings.presence.show_pointer),
            None => Ok(PointerSharing::Off),
        };
        self.aim(programme.filter(|_| matches!(sharing, Ok(PointerSharing::On))))?;
        Ok(match (sharing?, programme) {
            (PointerSharing::On, _) => Followed::Joined,
            (PointerSharing::Ask, Some(shown)) if is_in_a_space(&self.store, shown)? => {
                Followed::Unanswered
            }
            (PointerSharing::Ask | PointerSharing::Off, _) => Followed::Apart,
        })
    }

    pub fn aim(&self, programme: Option<&str>) -> Result<()> {
        let mut room = self.room()?;
        if room.programme.as_deref() == programme {
            return Ok(());
        }
        for channel in &room.channels {
            self.relay.leave(channel.keys.space())?;
        }
        *room = Room {
            programme: programme.map(str::to_owned),
            counter: room.counter,
            trust: take(&mut room.trust),
            ..Room::default()
        };
        drop(room);
        self.aimed.notify_one();
        self.heard.notify_one();
        Ok(())
    }

    pub async fn aimed(&self) {
        self.aimed.notified().await;
    }

    pub async fn resolve(&self) -> Result<()> {
        let programme = self.room()?.programme.clone();
        let resolved = match &programme {
            Some(shown) => self.channels(shown.clone()).await,
            None => Ok(Vec::new()),
        };
        let mut room = self.room()?;
        if room.programme != programme {
            return Ok(());
        }
        room.changed = true;
        let outcome = match resolved {
            Ok(channels) => {
                (room.channels, room.failure) = (channels, None);
                Ok(())
            }
            Err(error) => {
                (room.channels, room.failure) = (Vec::new(), Some(error.clone()));
                Err(error)
            }
        };
        let Room { channels, heard, .. } = &mut *room;
        heard.retain(|(document, author), _| {
            channels.iter().any(|channel| {
                channel.document == *document && channel.keys.role_of(*author).is_some()
            })
        });
        drop(room);
        self.due.notify_one();
        self.heard.notify_one();
        outcome
    }

    async fn channels(&self, shown: String) -> Result<Vec<Channel>> {
        let identity =
            self.identity.get_or_try_init(|| space_identity(Arc::clone(&self.vault))).await?;
        let channels = programme_channels(&self.store, Arc::clone(identity), shown).await?;
        channels.into_iter().map(|source| Channel::new(source, Arc::clone(identity))).collect()
    }

    pub fn failure(&self) -> Result<Option<Error>> {
        Ok(self.room()?.failure.clone())
    }

    pub fn show(&self, shown: PlanPresence) -> Result<()> {
        let mut room = self.room()?;
        let (mut changed, mut moved) = (false, false);
        for channel in &room.channels {
            let (before, after) =
                (channel.anchored(&room.shown, false), channel.anchored(&shown, false));
            changed |= before != after;
            moved |= before.cursor != after.cursor;
        }
        room.shown = shown;
        if moved {
            room.pointed_at = Some(Instant::now());
        }
        if changed {
            self.wake(room);
        }
        Ok(())
    }

    pub fn typed(&self, plan: Option<&str>) -> Result<()> {
        let mut room = self.room()?;
        if !room.channels.iter().any(|channel| channel.covers(plan)) {
            return Ok(());
        }
        let now = Instant::now();
        let held = room.typing(now).is_some_and(|typed| typed.plan.as_deref() == plan);
        room.typed = Some(Typed { plan: plan.map(str::to_owned), at: now });
        if !held {
            self.wake(room);
        }
        Ok(())
    }

    fn wake(&self, mut room: MutexGuard<'_, Room>) {
        room.changed = true;
        drop(room);
        self.due.notify_one();
    }

    pub async fn due(&self) -> Result<()> {
        loop {
            let next = self.room()?.next_send();
            match next {
                Some(at) if at <= Instant::now() => return Ok(()),
                Some(at) => tokio::select! {
                    () = sleep_until(at) => {}
                    () = self.due.notified() => {}
                },
                None => self.due.notified().await,
            }
        }
    }

    pub fn deliveries(&self) -> Result<Vec<PresenceDelivery>> {
        let now = Instant::now();
        let mut room = self.room()?;
        (room.changed, room.sent_at) = (false, Some(now));
        let clock = u64::try_from(now_ms()?).map_err(|_| refuse(RelaySpaceError::Malformed))?;
        room.counter = clock.max(room.counter.saturating_add(1));
        let mut shown = room.shown.clone();
        if !within(room.pointed_at, POINTER_IDLE, now) {
            shown.cursor = None;
        }
        let typing = room.typing(now);
        room.channels
            .iter()
            .map(|channel| {
                let typed = typing.is_some_and(|typed| channel.covers(typed.plan.as_deref()));
                let state = channel.anchored(&shown, typed);
                let (keys, document) = (&channel.keys, channel.document);
                let frame =
                    PresenceFrame::seal(keys, &channel.identity, room.counter, document, &state)?;
                let devices = channel.others().map(|(device, _)| device).collect();
                self.relay.post(keys.space(), document, frame.clone())?;
                Ok(PresenceDelivery { devices, frame })
            })
            .collect()
    }

    pub fn devices(&self) -> Result<HashSet<DeviceId>> {
        let room = self.room()?;
        Ok(room.channels.iter().flat_map(Channel::others).map(|(device, _)| device).collect())
    }

    pub fn hear(&self, from: &DeviceId, bytes: &[u8]) -> Result<()> {
        let (space, frame) = self.opened(bytes)?;
        if frame.author != *from {
            return Err(refuse(RelaySpaceError::UnknownAuthor));
        }
        let mut room = self.room()?;
        let now = Instant::now();
        if room.trust.newer(&frame, now) {
            self.take_in(&mut room, space, &frame, now);
        }
        Ok(())
    }

    pub fn hear_relayed(&self, relayed: RelayedPresence, direct: &HashSet<DeviceId>) -> Result<()> {
        let RelayedPresence { space, device, data } = relayed;
        let Some(data) = data else {
            let left = self.room()?.trust.devices.remove(&device);
            return match left {
                Some((author, _)) if !direct.contains(&author) => self.forget(&author),
                Some(_) | None => Ok(()),
            };
        };
        let (sealed_for, frame) = self.opened(&data)?;
        if sealed_for != space {
            return Err(refuse(RelaySpaceError::WrongSpace));
        }
        let clock = u64::try_from(now_ms()?).map_err(|_| refuse(RelaySpaceError::Malformed))?;
        let mut room = self.room()?;
        if clock.abs_diff(frame.counter) > RELAY_CLOCK_WINDOW_MS {
            if room.trust.clock_apart.insert(frame.author) {
                tracing::warn!(author = %frame.author.fingerprint(), "{CLOCK_APART}");
            }
            return Ok(());
        }
        let now = Instant::now();
        if room.trust.newer(&frame, now) {
            room.trust.seat(device, frame.author, now);
            self.take_in(&mut room, space, &frame, now);
        }
        Ok(())
    }

    fn opened(&self, bytes: &[u8]) -> Result<(SpaceId, PresenceFrame)> {
        let space = PresenceFrame::space(bytes)?;
        let keys = {
            let room = self.room()?;
            let known = room.channels.iter().find(|channel| channel.keys.space() == space);
            known.map(|channel| Arc::clone(&channel.keys))
        };
        let keys = keys.ok_or_else(|| refuse(RelaySpaceError::WrongSpace))?;
        Ok((space, PresenceFrame::open(bytes, &keys)?))
    }

    fn take_in(&self, room: &mut Room, space: SpaceId, frame: &PresenceFrame, now: Instant) {
        let shown = room.channels.iter().any(|channel| {
            channel.document == frame.document
                && channel.keys.space() == space
                && channel.keys.role_of(frame.author).is_some()
        });
        let changed = if shown {
            let key = (frame.document, frame.author);
            let changed = room.heard.get(&key).is_none_or(|held| held.state != frame.state);
            room.heard.insert(key, Heard { at: now, state: frame.state });
            changed
        } else {
            let known = room.heard.len();
            room.heard.retain(|(_, author), heard| {
                *author != frame.author || now.duration_since(heard.at) < MOVED_AFTER
            });
            known != room.heard.len()
        };
        if changed {
            self.heard.notify_one();
        }
    }

    pub fn relay(&self) -> &RelayLink {
        &self.relay
    }

    pub fn relay_opened(&self) -> Result<RelayOpen<'_>> {
        self.wake(self.room()?);
        Ok(RelayOpen(self))
    }

    fn relay_closed(&self) -> Result<()> {
        self.room()?.trust.devices.clear();
        self.relay.clear()
    }

    pub fn forget(&self, device: &DeviceId) -> Result<()> {
        self.room()?.heard.retain(|(_, author), _| author != device);
        self.heard.notify_one();
        Ok(())
    }

    pub async fn heard(&self) {
        self.heard.notified().await;
    }

    pub fn present(&self) -> Result<Vec<PresentMember>> {
        let now = Instant::now();
        let mut room = self.room()?;
        room.heard.retain(|_, heard| now.duration_since(heard.at) < SILENT_AFTER);
        let mut listed = HashSet::new();
        let mut members = Vec::new();
        for channel in &room.channels {
            for (device, label) in channel.others() {
                let Some(heard) = room.heard.get(&(channel.document, device)) else {
                    continue;
                };
                if listed.insert(device) {
                    members.push(PresentMember {
                        author: ProgrammeAuthor {
                            device_id: device.to_hex(),
                            label: Some(label.to_owned()),
                        },
                        shown: channel.named(&heard.state),
                        typing: heard.state.typing,
                    });
                }
            }
        }
        Ok(members)
    }
}

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, RelayRefusal, RelaySpaceError, RelayWatchError, Result};
use shared_types::SpaceStatus;
use store::{ProfileChanges, SpaceHash, SpaceKey, SqlStore};
use team_docs::{KeyVault, PROGRAMME_FACTS_INTERVAL_MS, SpaceId, SpaceIdentity};
use tokio::sync::broadcast;
use tokio::time::{Instant, sleep_until};

use crate::blocking::run_blocking;
use crate::gitvane_account::{WATCH_RETRY_CAP, WATCH_SLOW_RETRY};
use crate::space_admin::{AccessCut, Notices, SpaceAccount, error_text, notices, resume};
use crate::space_log::SpaceLog;
use crate::space_programmes::programme_digest;
use crate::space_replica::SpaceReplica;
use crate::space_sync::{PublishOutcome, make_room, publish, pull};
use crate::space_weekly_totals::totals_digest;
use crate::team_identity::local_device;

pub const SPACE_COLLECT_DELAY: Duration = Duration::from_secs(2);
const FACTS_DELAY: Duration = Duration::from_millis(PROGRAMME_FACTS_INTERVAL_MS as u64);
const NOTICE_CAPACITY: usize = 64;
const OPERATION: &str = "live_spaces";
const SYNCED: &str = "synced";
const UNHEARD_NOTICE: &str = "nobody listens to the notices of a space";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceTransfer {
    PullOnly,
    PullAndPublish,
    MakeRoom,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceReport {
    pub outcome: PublishOutcome,
    #[serde(serialize_with = "error_text")]
    pub access_refused: Option<Error>,
    #[serde(serialize_with = "error_text")]
    pub access_pending: Option<Error>,
    pub dropped_cuts: Vec<AccessCut>,
    pub notices: Notices,
}

#[derive(Debug, Clone)]
pub enum SpaceEvent {
    Synced(Box<SpaceReport>),
    Failed(Error),
    Stopped(Error),
}

#[derive(Debug, Clone)]
pub struct SpaceNotice {
    pub space: SpaceId,
    pub event: SpaceEvent,
}

pub async fn space_identity(vault: Arc<dyn KeyVault + Send + Sync>) -> Result<Arc<SpaceIdentity>> {
    run_blocking(OPERATION, move || {
        SpaceIdentity::of_device(&local_device(vault.as_ref())?).map(Arc::new)
    })
    .await
}

pub async fn space_status(replica: &mut SpaceReplica) -> Result<SpaceStatus> {
    replica.run(|open| Ok(open.keys.status())).await
}

pub async fn synchronize(
    replica: &mut SpaceReplica,
    transfer: SpaceTransfer,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
) -> Result<SpaceReport> {
    transact(replica, transfer, false, account, log).await
}

async fn transact(
    replica: &mut SpaceReplica,
    transfer: SpaceTransfer,
    listed: bool,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
) -> Result<SpaceReport> {
    replica
        .run(move |open| {
            open.reconnect(listed);
            Ok(())
        })
        .await?;
    let report = exchange(replica, transfer, account, log).await;
    let full = matches!(
        report,
        Err(Error::RelaySpace {
            reason: RelaySpaceError::Relay(RelayRefusal::StorageQuotaExceeded)
        })
    );
    if full && !log.owns(replica.space()).await? {
        return Err(Error::RelaySpace { reason: RelaySpaceError::OwnerMakesRoom });
    }
    report
}

async fn exchange(
    replica: &mut SpaceReplica,
    transfer: SpaceTransfer,
    account: &mut dyn SpaceAccount,
    log: &mut dyn SpaceLog,
) -> Result<SpaceReport> {
    let admin = resume(replica, account, log).await?;
    let outcome = match transfer {
        SpaceTransfer::PullAndPublish => publish(replica, log).await?,
        SpaceTransfer::MakeRoom => make_room(replica, log).await?,
        SpaceTransfer::PullOnly => {
            PublishOutcome { pulled: pull(replica, log).await?, ..PublishOutcome::default() }
        }
    };
    let notices = notices(replica).await?;
    Ok(SpaceReport {
        outcome,
        access_refused: admin.access_refused,
        access_pending: admin.access_pending,
        dropped_cuts: admin.dropped_cuts,
        notices,
    })
}

pub struct LiveSpaces {
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    notices: broadcast::Sender<SpaceNotice>,
}

impl LiveSpaces {
    pub fn new(store: Arc<SqlStore>, vault: Arc<dyn KeyVault + Send + Sync>) -> Self {
        Self { store, vault, notices: broadcast::channel(NOTICE_CAPACITY).0 }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SpaceNotice> {
        self.notices.subscribe()
    }

    fn announce(&self, space: SpaceKey, event: SpaceEvent) {
        let space = SpaceId::from_bytes(space);
        let outcome = match &event {
            SpaceEvent::Synced(_) => SYNCED,
            SpaceEvent::Failed(error) | SpaceEvent::Stopped(error) => error.code(),
        };
        if self.notices.send(SpaceNotice { space, event }).is_err() {
            tracing::warn!(space = %space.to_hex(), outcome, "{UNHEARD_NOTICE}");
        }
    }
}

enum Fault {
    Connection(RelayWatchError),
    Forgotten,
    Full,
    NoRoom,
    Stopped,
    Retry,
}

fn fault_of(error: &Error) -> Fault {
    let reason = match error {
        Error::RelayWatch { reason } => return Fault::Connection(*reason),
        Error::RelaySpace { reason } => *reason,
        _ => return Fault::Retry,
    };
    match reason {
        RelaySpaceError::NotStored => Fault::Forgotten,
        RelaySpaceError::OwnerMakesRoom | RelaySpaceError::OutdatedRelay => Fault::NoRoom,
        RelaySpaceError::DeviceRemoved
        | RelaySpaceError::NotAdmitted
        | RelaySpaceError::ForeignBranch
        | RelaySpaceError::SlotRefused
        | RelaySpaceError::UnsupportedVersion => Fault::Stopped,
        RelaySpaceError::Relay(refusal) => match refusal {
            RelayRefusal::Forbidden => Fault::Stopped,
            RelayRefusal::StorageQuotaExceeded => Fault::Full,
            RelayRefusal::Unauthorized => Fault::Connection(RelayWatchError::Unauthorized),
            RelayRefusal::SyncSessionsExceeded => {
                Fault::Connection(RelayWatchError::SessionsExceeded)
            }
            RelayRefusal::SyncMessagesExceeded => {
                Fault::Connection(RelayWatchError::MessagesExceeded)
            }
            RelayRefusal::SyncSessionExpired | RelayRefusal::InvalidSeqs => {
                Fault::Connection(RelayWatchError::Transport)
            }
            RelayRefusal::PoolExhausted => Fault::Connection(RelayWatchError::PoolExhausted),
            RelayRefusal::Internal => Fault::Connection(RelayWatchError::Internal),
            _ => Fault::Retry,
        },
        _ => Fault::Retry,
    }
}

struct Observed {
    space: SpaceKey,
    adoption: u64,
    contents: SpaceHash,
}

fn observe(store: &SqlStore) -> Result<Vec<Observed>> {
    let mut observed = Vec::new();
    for (space, record) in store::list_spaces(store)? {
        let mut contents = Sha256::new();
        for document in store::list_space_documents(store, &space)? {
            contents.update(Sha256::digest(document.name.as_bytes()));
            for change in store::list_team_changes(store, &document.name)? {
                contents.update(Sha256::digest(change));
            }
        }
        let contents = contents.finalize().into();
        observed.push(Observed { space, adoption: record.adoption(), contents });
    }
    Ok(observed)
}

struct Track {
    adoption: u64,
    contents: Option<SpaceHash>,
    due: Option<Instant>,
    facts_due: Option<Instant>,
    full_until: Option<Instant>,
    stopped: bool,
    reported: Option<&'static str>,
    listed: bool,
    unfinished: Option<SpaceReplica>,
}

impl Track {
    fn new(adoption: u64) -> Self {
        Self {
            adoption,
            contents: None,
            due: None,
            facts_due: None,
            full_until: None,
            stopped: false,
            reported: None,
            listed: false,
            unfinished: None,
        }
    }

    fn next_due(&self) -> Option<Instant> {
        self.due.into_iter().chain(self.facts_due).min()
    }

    fn retry_pending(&self) -> bool {
        self.due.is_some() && self.full_until.is_none()
    }
}

pub(crate) struct SpaceSchedule<'a> {
    live: &'a LiveSpaces,
    changes: ProfileChanges,
    following: bool,
    identity: Option<Arc<SpaceIdentity>>,
    everything: bool,
    scan_at: Option<Instant>,
    tracks: BTreeMap<SpaceKey, Track>,
}

impl<'a> SpaceSchedule<'a> {
    pub(crate) fn new(live: &'a LiveSpaces) -> Self {
        Self {
            live,
            changes: live.store.follow_profile_changes(),
            following: true,
            identity: None,
            everything: false,
            scan_at: None,
            tracks: BTreeMap::new(),
        }
    }

    pub(crate) fn refresh(&mut self) {
        self.everything = true;
        self.scan_at = Some(Instant::now());
        for track in self.tracks.values_mut() {
            track.listed = false;
        }
    }

    pub(crate) fn log_moved(&mut self, space: SpaceId) {
        if let Some(track) = self.tracks.get_mut(space.as_bytes())
            && !track.stopped
        {
            let at = Instant::now() + SPACE_COLLECT_DELAY;
            track.due = Some(track.due.map_or(at, |due| due.min(at)));
        }
    }

    pub(crate) async fn ready(&mut self) {
        loop {
            let due = self.tracks.values().filter_map(Track::next_due);
            let next = self.scan_at.into_iter().chain(due).min();
            let wait = async move {
                match next {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = wait => return,
                changed = self.changes.changed(), if self.following && self.scan_at.is_none() => {
                    if let Err(error) = changed {
                        tracing::warn!(%error);
                        self.following = false;
                    } else {
                        self.scan_at = Some(Instant::now() + SPACE_COLLECT_DELAY);
                    }
                }
            }
        }
    }

    pub(crate) async fn work(
        &mut self,
        account: &mut dyn SpaceAccount,
        log: &mut dyn SpaceLog,
    ) -> Result<()> {
        if self.scan_at.is_some_and(|at| at <= Instant::now()) {
            self.scan_at = None;
            if let Err(error) = self.scan().await {
                tracing::warn!(%error);
                self.scan_at = Some(Instant::now() + WATCH_RETRY_CAP);
            }
        }
        match self.next_due() {
            Some(space) => self.attempt(space, account, log).await,
            None => Ok(()),
        }
    }

    async fn scan(&mut self) -> Result<()> {
        let store = Arc::clone(&self.live.store);
        let mut observed = run_blocking(OPERATION, move || observe(&store)).await?;
        for Observed { space, contents, .. } in &mut observed {
            let space = SpaceId::from_bytes(*space);
            let programmes = programme_digest(&self.live.store, space).await?;
            let totals = totals_digest(&self.live.store, space).await?;
            *contents = Sha256::new()
                .chain_update(*contents)
                .chain_update(programmes)
                .chain_update(totals)
                .finalize()
                .into();
        }
        let everything = std::mem::take(&mut self.everything);
        let now = Instant::now();
        let mut held = std::mem::take(&mut self.tracks);
        for Observed { space, adoption, contents } in observed {
            let mut track = match held.remove(&space) {
                Some(track) if track.adoption == adoption => track,
                _ => Track::new(adoption),
            };
            let changed = track.contents != Some(contents);
            track.contents = Some(contents);
            if !track.stopped && !track.retry_pending() && (everything || changed) {
                track.due = Some(now);
            }
            self.tracks.insert(space, track);
        }
        Ok(())
    }

    fn next_due(&mut self) -> Option<SpaceKey> {
        let now = Instant::now();
        let (space, track) = self
            .tracks
            .iter_mut()
            .filter(|(_, track)| track.next_due().is_some_and(|due| due <= now))
            .min_by_key(|(_, track)| track.next_due())?;
        (track.due, track.facts_due) = (None, None);
        Some(*space)
    }

    async fn run(
        &mut self,
        space: SpaceKey,
        transfer: SpaceTransfer,
        account: &mut dyn SpaceAccount,
        log: &mut dyn SpaceLog,
    ) -> Result<SpaceReport> {
        let (unfinished, listed) = match self.tracks.get_mut(&space) {
            Some(track) => (track.unfinished.take(), std::mem::take(&mut track.listed)),
            None => (None, false),
        };
        let mut replica = match unfinished {
            Some(replica) => replica,
            None => self.open(SpaceId::from_bytes(space)).await?,
        };
        let report = transact(&mut replica, transfer, listed, account, log).await;
        if let Some(track) = self.tracks.get_mut(&space) {
            track.listed = report.is_ok();
            track.unfinished = Some(replica).filter(|open| report.is_err() && open.is_intact());
        }
        report
    }

    async fn open(&mut self, space: SpaceId) -> Result<SpaceReplica> {
        let identity = match &self.identity {
            Some(identity) => Arc::clone(identity),
            None => {
                let identity = space_identity(Arc::clone(&self.live.vault)).await?;
                self.identity.insert(identity).clone()
            }
        };
        SpaceReplica::open(Arc::clone(&self.live.store), identity, space).await
    }

    async fn attempt(
        &mut self,
        space: SpaceKey,
        account: &mut dyn SpaceAccount,
        log: &mut dyn SpaceLog,
    ) -> Result<()> {
        let transfer = match self.tracks.get(&space).and_then(|track| track.full_until) {
            Some(until) if until > Instant::now() => SpaceTransfer::PullOnly,
            Some(_) => SpaceTransfer::MakeRoom,
            None => SpaceTransfer::PullAndPublish,
        };
        let outcome = self.run(space, transfer, account, log).await;
        let live = self.live;
        let Some(track) = self.tracks.get_mut(&space) else {
            return Ok(());
        };
        let error = match outcome {
            Ok(report) => {
                if transfer == SpaceTransfer::PullOnly {
                    track.due = track.full_until;
                } else {
                    track.full_until = None;
                    track.reported = None;
                }
                if report.outcome.facts_wait {
                    track.facts_due = Some(Instant::now() + FACTS_DELAY);
                }
                if report.access_pending.is_some() {
                    track.due = Some(Instant::now() + WATCH_RETRY_CAP);
                }
                live.announce(space, SpaceEvent::Synced(Box::new(report)));
                return Ok(());
            }
            Err(error) => error,
        };
        let now = Instant::now();
        match fault_of(&error) {
            Fault::Connection(reason) => {
                track.due = Some(now + WATCH_RETRY_CAP);
                return Err(Error::RelayWatch { reason });
            }
            Fault::Forgotten => {
                self.tracks.remove(&space);
                return Ok(());
            }
            Fault::Stopped => {
                track.stopped = true;
                track.unfinished = None;
                live.announce(space, SpaceEvent::Stopped(error));
                return Ok(());
            }
            Fault::Full if transfer == SpaceTransfer::PullAndPublish => {
                (track.full_until, track.due) = (Some(now), Some(now));
                return Ok(());
            }
            Fault::Full | Fault::NoRoom => {
                track.full_until = Some(now + WATCH_SLOW_RETRY);
                track.due = track.full_until;
            }
            Fault::Retry => track.due = Some(now + WATCH_RETRY_CAP),
        }
        if track.reported != Some(error.code()) {
            track.reported = Some(error.code());
            live.announce(space, SpaceEvent::Failed(error));
        }
        Ok(())
    }
}

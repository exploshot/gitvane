use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::live_spaces::{LiveSpaces, SpaceSchedule};
use crate::pull_request_sync_coordinator::{PullRequestSyncCoordinator, SaasState};
use crate::space_admin::SpaceAccount;
use crate::space_log::SpaceLog;
use crate::space_presence::SpacePresence;
use shared_errors::{Error, RelayWatchError, Result};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollment, GitVaneEnrollmentPoll,
    RelayWatchEvent, RepositoryHint, SLOW_DOWN_INCREMENT_SECONDS,
};
use team_docs::{RelayedPresence, SpaceId};
use tokio::sync::{Mutex, Notify, broadcast, mpsc, watch};
use tokio::time::Instant;

const REDACTED_CREDENTIAL: &str = "<redacted>";
const ERASED_BYTE: u8 = 0;
const MAX_CONSECUTIVE_POLL_FAILURES: u32 = 3;
const UNKNOWN_ATTEMPT: &str = "GitVane account connection attempt is not active";

pub type RelayFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub struct AttemptCredential(String);

impl AttemptCredential {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for AttemptCredential {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(ERASED_BYTE);
        std::hint::black_box(&mut bytes);
    }
}

impl fmt::Debug for AttemptCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED_CREDENTIAL)
    }
}

#[derive(Debug)]
pub struct EnrolledAttempt {
    pub credential: AttemptCredential,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_seconds: u32,
    pub poll_interval_seconds: u32,
}

pub trait AccountRelay: Send + Sync + 'static {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt>;
    fn poll<'a>(
        &'a self,
        credential: &'a AttemptCredential,
    ) -> RelayFuture<'a, GitVaneEnrollmentPoll>;
    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus>;
    fn disconnect(&self) -> RelayFuture<'_, ()>;
    fn local_status(&self) -> Result<GitVaneAccountStatus>;
    fn watch(&self, hints: broadcast::Sender<WatchHint>) -> RelayFuture<'_, Box<dyn AccountWatch>>;
    fn watch_jitter(&self) -> u64 {
        use std::hash::BuildHasher;
        std::collections::hash_map::RandomState::new().hash_one(())
    }
}

enum AttemptPhase {
    Pending,
    Finished(GitVaneConnectionState),
}

enum Decision {
    Approved(String),
    Denied,
    Expired,
}

struct Attempt {
    enrollment: GitVaneEnrollment,
    phase: AttemptPhase,
    failure: Option<Error>,
    cancel: Arc<Notify>,
}

type AttemptSlot = Arc<Mutex<Option<Attempt>>>;

struct EnrollingGuard<'a>(&'a AtomicBool);

impl<'a> EnrollingGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Result<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::GitVaneAccountBusy)?;
        Ok(Self(flag))
    }
}

impl Drop for EnrollingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct GitVaneAccountService {
    relay: Arc<dyn AccountRelay>,
    slot: AttemptSlot,
    next_attempt: AtomicU64,
    enrolling: AtomicBool,
    account: watch::Sender<GitVaneAccountStatus>,
    generation: AtomicU64,
    watch_session: Mutex<Option<WatchSession>>,
    presence: OnceLock<Arc<SpacePresence>>,
}

impl GitVaneAccountService {
    pub fn new(relay: Arc<dyn AccountRelay>) -> Self {
        Self {
            relay,
            slot: Arc::new(Mutex::new(None)),
            next_attempt: AtomicU64::new(1),
            enrolling: AtomicBool::new(false),
            account: watch::channel(account_status(GitVaneConnectionState::Disconnected, None)).0,
            generation: AtomicU64::new(0),
            watch_session: Mutex::new(None),
            presence: OnceLock::new(),
        }
    }

    pub fn carry_presence(&self, room: Arc<SpacePresence>) {
        self.presence.get_or_init(|| room);
    }

    pub async fn begin(&self) -> Result<GitVaneEnrollment> {
        let _enrolling = EnrollingGuard::acquire(&self.enrolling)?;
        let pending = matches!(
            self.slot.lock().await.as_ref().map(|attempt| &attempt.phase),
            Some(AttemptPhase::Pending)
        );
        if pending {
            return Err(Error::GitVaneAccountBusy);
        }
        let enrolled = self.relay.enroll().await?;
        let enrollment = GitVaneEnrollment {
            attempt_id: self.next_attempt.fetch_add(1, Ordering::Relaxed).to_string(),
            user_code: enrolled.user_code,
            verification_url: enrolled.verification_url,
            expires_in_seconds: enrolled.expires_in_seconds,
            poll_interval_seconds: enrolled.poll_interval_seconds,
        };
        let cancel = Arc::new(Notify::new());
        let mut slot = self.slot.lock().await;
        *slot = Some(Attempt {
            enrollment: enrollment.clone(),
            phase: AttemptPhase::Pending,
            failure: None,
            cancel: cancel.clone(),
        });
        tokio::spawn(run_attempt(
            self.relay.clone(),
            self.slot.clone(),
            enrollment.clone(),
            enrolled.credential,
            cancel,
            self.account.clone(),
        ));
        drop(slot);
        Ok(enrollment)
    }

    pub async fn status(&self) -> Result<GitVaneAccountStatus> {
        let generation = self.generation.load(Ordering::Acquire);
        let status = self.read_status().await?;
        let _slot = self.slot.lock().await;
        if self.generation.load(Ordering::Acquire) != generation {
            return Ok(self.account.borrow().clone());
        }
        publish_account(&self.account, status.clone());
        Ok(status)
    }

    async fn read_status(&self) -> Result<GitVaneAccountStatus> {
        let mut slot = self.slot.lock().await;
        let Some(attempt) = slot.as_mut() else {
            drop(slot);
            return self.relay.status().await;
        };
        if let Some(error) = attempt.failure.take() {
            return Err(error);
        }
        match attempt.phase {
            AttemptPhase::Pending => Ok(pending_status(&attempt.enrollment)),
            AttemptPhase::Finished(
                GitVaneConnectionState::Connected | GitVaneConnectionState::Disconnected,
            ) => {
                drop(slot);
                self.relay.status().await
            }
            AttemptPhase::Finished(state) => {
                drop(slot);
                let existing = self.relay.status().await?;
                if matches!(
                    existing.state,
                    GitVaneConnectionState::Connected | GitVaneConnectionState::Revoked
                ) {
                    return Ok(existing);
                }
                Ok(account_status(state, None))
            }
        }
    }

    pub async fn cancel(&self, attempt_id: &str) -> Result<GitVaneAccountStatus> {
        let mut slot = self.slot.lock().await;
        let attempt = slot
            .as_mut()
            .filter(|attempt| {
                attempt.enrollment.attempt_id == attempt_id
                    && matches!(attempt.phase, AttemptPhase::Pending)
            })
            .ok_or_else(|| Error::Validation { reason: UNKNOWN_ATTEMPT.to_owned() })?;
        attempt.cancel.notify_one();
        attempt.phase = AttemptPhase::Finished(GitVaneConnectionState::Cancelled);
        Ok(account_status(GitVaneConnectionState::Cancelled, None))
    }

    pub async fn disconnect(&self) -> Result<()> {
        let mut slot = self.slot.lock().await;
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(attempt) = slot.take() {
            attempt.cancel.notify_one();
        }
        publish_account(&self.account, account_status(GitVaneConnectionState::Disconnected, None));
        self.relay.disconnect().await
    }

    pub async fn start_watch(
        &self,
        coordinator: Arc<PullRequestSyncCoordinator>,
        spaces: Arc<LiveSpaces>,
    ) -> Result<WatchHints> {
        let mut session = self.watch_session.lock().await;
        if session.as_ref().is_some_and(|session| session.task.is_finished())
            && let Some(finished) = session.take()
            && let Err(error) = finished
                .task
                .await
                .map_err(|error| Error::Validation { reason: error.to_string() })
                .and_then(|outcome| outcome)
        {
            tracing::warn!(%error);
        }
        if let Some(session) = session.as_ref() {
            return Ok(WatchHints(session.events.subscribe(), true));
        }
        let slot = self.slot.lock().await;
        publish_account(&self.account, self.relay.local_status()?);
        drop(slot);
        let permit = EnrollingGuard::acquire(&WATCH_ACTIVE)?;
        let (events, receiver) = broadcast::channel(WATCH_HINT_CAPACITY);
        let (cancel, cancelled) = watch::channel(false);
        let task = tokio::spawn(run_watch(
            self.relay.clone(),
            self.account.subscribe(),
            cancelled,
            coordinator,
            (spaces, self.presence.get().cloned()),
            events.clone(),
            permit,
        ));
        *session = Some(WatchSession { events, cancel, task });
        Ok(WatchHints(receiver, true))
    }

    pub async fn stop_watch(&self) -> Result<()> {
        if let Some(session) = self.watch_session.lock().await.take() {
            session.cancel.send_replace(true);
            match session.task.await {
                Ok(outcome) => outcome?,
                Err(error) if error.is_cancelled() => {}
                Err(error) => return Err(Error::Validation { reason: error.to_string() }),
            }
        }
        Ok(())
    }
}

impl Drop for GitVaneAccountService {
    fn drop(&mut self) {
        if let Some(session) = self.watch_session.get_mut().take() {
            session.cancel.send_replace(true);
            session.task.abort();
        }
    }
}

fn pending_status(enrollment: &GitVaneEnrollment) -> GitVaneAccountStatus {
    GitVaneAccountStatus {
        state: GitVaneConnectionState::Pending,
        device_id: None,
        enrollment: Some(enrollment.clone()),
        endpoint: None,
    }
}

async fn poll_until_decided(
    relay: &dyn AccountRelay,
    credential: &AttemptCredential,
    enrollment: &GitVaneEnrollment,
) -> Result<Decision> {
    let deadline = Instant::now() + Duration::from_secs(u64::from(enrollment.expires_in_seconds));
    let mut interval = Duration::from_secs(u64::from(enrollment.poll_interval_seconds));
    let mut failures = 0;
    loop {
        tokio::time::sleep(interval).await;
        if Instant::now() >= deadline {
            return Ok(Decision::Expired);
        }
        let polled = match relay.poll(credential).await {
            Ok(polled) => {
                failures = 0;
                polled
            }
            Err(error) => {
                failures += 1;
                if failures >= MAX_CONSECUTIVE_POLL_FAILURES {
                    return Err(error);
                }
                continue;
            }
        };
        match polled {
            GitVaneEnrollmentPoll::Pending => {}
            GitVaneEnrollmentPoll::SlowDown => {
                interval += Duration::from_secs(SLOW_DOWN_INCREMENT_SECONDS);
            }
            GitVaneEnrollmentPoll::Denied => return Ok(Decision::Denied),
            GitVaneEnrollmentPoll::Expired => return Ok(Decision::Expired),
            GitVaneEnrollmentPoll::Approved { device_id } => {
                return Ok(Decision::Approved(device_id));
            }
        }
    }
}

async fn run_attempt(
    relay: Arc<dyn AccountRelay>,
    slot: AttemptSlot,
    enrollment: GitVaneEnrollment,
    credential: AttemptCredential,
    cancel: Arc<Notify>,
    account: watch::Sender<GitVaneAccountStatus>,
) {
    let outcome = tokio::select! {
        () = cancel.notified() => return,
        outcome = poll_until_decided(relay.as_ref(), &credential, &enrollment) => outcome,
    };
    let (state, failure, device_id) = match outcome {
        Ok(Decision::Approved(device_id)) => {
            (GitVaneConnectionState::Connected, None, Some(device_id))
        }
        Ok(Decision::Denied) => (GitVaneConnectionState::Denied, None, None),
        Ok(Decision::Expired) => (GitVaneConnectionState::Expired, None, None),
        Err(error) => (GitVaneConnectionState::Disconnected, Some(error), None),
    };
    let mut slot = slot.lock().await;
    if let Some(attempt) = slot.as_mut().filter(|attempt| {
        attempt.enrollment.attempt_id == enrollment.attempt_id
            && matches!(attempt.phase, AttemptPhase::Pending)
    }) {
        attempt.phase = AttemptPhase::Finished(state);
        attempt.failure = failure;
        if let Some(device_id) = device_id {
            publish_account(&account, account_status(state, Some(device_id)));
        }
    }
}

pub const WATCH_HINT_CAPACITY: usize = 64;
pub const WATCH_RETRY_BASE: Duration = Duration::from_secs(1);
pub const WATCH_RETRY_CAP: Duration = Duration::from_secs(60);
pub const WATCH_STABLE_UPTIME: Duration = Duration::from_secs(30);
pub const WATCH_SLOW_RETRY: Duration = Duration::from_secs(300);
const WATCH_DOWN_FAILURES: u32 = 3;
const WATCH_JITTER_DIVISOR: u64 = 4;
static WATCH_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountEvent {
    Watch(RelayWatchEvent),
    SpaceLog(SpaceId),
}

pub trait AccountWatch: Send {
    fn next_event(&mut self) -> RelayFuture<'_, Option<AccountEvent>>;
    fn hand_presence_to(&mut self, sink: mpsc::Sender<RelayedPresence>) -> bool;
    fn send_presence<'a>(
        &'a mut self,
        space: SpaceId,
        frame: Option<&'a [u8]>,
    ) -> RelayFuture<'a, ()>;
    fn spaces(&mut self) -> (&mut dyn SpaceAccount, &mut dyn SpaceLog);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchHint {
    Repository(RepositoryHint),
    RefreshEverything,
    Spaces,
}

pub struct WatchHints(broadcast::Receiver<WatchHint>, bool);

impl WatchHints {
    pub async fn recv(&mut self) -> Result<WatchHint> {
        if std::mem::take(&mut self.1) {
            return Ok(WatchHint::RefreshEverything);
        }
        match self.0.recv().await {
            Ok(hint) => Ok(hint),
            Err(broadcast::error::RecvError::Lagged(_)) => Ok(WatchHint::RefreshEverything),
            Err(broadcast::error::RecvError::Closed) => Err(Error::GitVaneAccountNotConnected),
        }
    }
}

struct WatchSession {
    events: broadcast::Sender<WatchHint>,
    cancel: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<()>>,
}

pub fn account_status(
    state: GitVaneConnectionState,
    device_id: Option<String>,
) -> GitVaneAccountStatus {
    GitVaneAccountStatus { state, device_id, enrollment: None, endpoint: None }
}

fn publish_account(account: &watch::Sender<GitVaneAccountStatus>, next: GitVaneAccountStatus) {
    account.send_if_modified(|current| {
        if current.state == next.state && current.device_id == next.device_id {
            return false;
        }
        *current = next;
        true
    });
}

async fn run_watch(
    relay: Arc<dyn AccountRelay>,
    mut account: watch::Receiver<GitVaneAccountStatus>,
    mut cancel: watch::Receiver<bool>,
    coordinator: Arc<PullRequestSyncCoordinator>,
    (spaces, presence): (Arc<LiveSpaces>, Option<Arc<SpacePresence>>),
    events: broadcast::Sender<WatchHint>,
    _permit: EnrollingGuard<'static>,
) -> Result<()> {
    let relay = relay.as_ref();
    let mut authorized = true;
    loop {
        let connected = account.borrow().state == GitVaneConnectionState::Connected;
        if !connected {
            coordinator.report_saas(SaasState::SignedOut)?;
        }
        tokio::select! {
            biased;
            _ = cancel.changed() => return Ok(()),
            changed = account.changed() => {
                if changed.is_err() { return Ok(()); }
                authorized = true;
            }
            outcome = watch_connected(relay, &coordinator, &spaces, presence.as_deref(), &events), if connected && authorized => {
                outcome?;
                authorized = false;
            }
        }
    }
}

async fn watch_connected(
    relay: &dyn AccountRelay,
    coordinator: &PullRequestSyncCoordinator,
    spaces: &LiveSpaces,
    presence: Option<&SpacePresence>,
    events: &broadcast::Sender<WatchHint>,
) -> Result<()> {
    let mut spaces = SpaceSchedule::new(spaces);
    let mut failures: u32 = 0;
    let mut errors: u32 = 0;
    loop {
        let mut watching_since = None;
        let result: Result<()> = async {
            let mut session = relay.watch(events.clone()).await?;
            spaces.refresh();
            let carried = presence.filter(|room| session.hand_presence_to(room.relay().sink()));
            if let Some(room) = carried {
                room.relay_opened()?;
            }
            loop {
                let event = tokio::select! {
                    biased;
                    event = session.next_event() => event?,
                    room = posted(carried) => {
                        for (space, frame) in room.relay().take()? {
                            session.send_presence(space, frame.as_deref()).await?;
                        }
                        continue;
                    }
                    () = spaces.ready() => {
                        let (account, log) = session.spaces();
                        spaces.work(account, log).await?;
                        continue;
                    }
                };
                match event {
                    None => return Ok(()),
                    Some(AccountEvent::Watch(RelayWatchEvent::Watching)) => {
                        watching_since.get_or_insert_with(Instant::now);
                        coordinator.report_saas(SaasState::Ok)?;
                        drop(events.send(WatchHint::RefreshEverything));
                    }
                    Some(AccountEvent::Watch(RelayWatchEvent::Hint(hint))) => {
                        drop(events.send(WatchHint::Repository(hint)));
                    }
                    Some(AccountEvent::Watch(RelayWatchEvent::Lagged)) => {
                        spaces.refresh();
                        drop(events.send(WatchHint::RefreshEverything));
                    }
                    Some(AccountEvent::Watch(RelayWatchEvent::Spaces)) => {
                        drop(events.send(WatchHint::Spaces));
                    }
                    Some(AccountEvent::SpaceLog(space)) => spaces.log_moved(space),
                }
            }
        }
        .await;
        if let Some(room) = presence {
            room.relay_closed()?;
        }
        if watching_since.is_some_and(|since| since.elapsed() >= WATCH_STABLE_UPTIME) {
            failures = 0;
        }
        let reason = match &result {
            Err(Error::RelayWatch { reason }) => Some(*reason),
            _ => None,
        };
        if reason == Some(RelayWatchError::Unauthorized) {
            coordinator.report_saas(SaasState::Refused)?;
            return Ok(());
        }
        let unsupported = reason == Some(RelayWatchError::WatchNotSupported);
        if unsupported {
            errors = 0;
            coordinator.report_saas(SaasState::Ok)?;
        } else {
            failures = failures.saturating_add(1);
            errors = if result.is_err() { errors.saturating_add(1) } else { 0 };
            if errors >= WATCH_DOWN_FAILURES {
                coordinator.report_saas(SaasState::Down)?;
            }
        }
        let delay = if unsupported
            || matches!(
                reason,
                Some(RelayWatchError::SessionsExceeded | RelayWatchError::MessagesExceeded)
            ) {
            WATCH_SLOW_RETRY + jitter(WATCH_SLOW_RETRY, relay.watch_jitter())
        } else {
            retry_delay(failures, relay.watch_jitter())
        };
        tokio::time::sleep(delay).await;
    }
}

async fn posted(room: Option<&SpacePresence>) -> &SpacePresence {
    match room {
        Some(room) => {
            room.relay().posted().await;
            room
        }
        None => std::future::pending().await,
    }
}

fn retry_delay(failures: u32, seed: u64) -> Duration {
    let exponent = failures.saturating_sub(1).min(u64::BITS - 1);
    let ceiling = WATCH_RETRY_BASE
        .as_millis()
        .saturating_mul(1_u128 << exponent)
        .min(WATCH_RETRY_CAP.as_millis()) as u64;
    let ceiling = Duration::from_millis(ceiling);
    ceiling - jitter(ceiling, seed)
}

fn jitter(delay: Duration, seed: u64) -> Duration {
    Duration::from_millis(1 + seed % (delay.as_millis() as u64 / WATCH_JITTER_DIVISOR))
}

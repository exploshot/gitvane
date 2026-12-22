use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;

use iroh::endpoint::{Connection, VarInt};
use iroh::{Endpoint, SecretKey};
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{
    CompanionAction, CompanionActionRecord, CompanionApproval, CompanionCapability,
    CompanionDeviceInfo, CompanionReply, CompanionRepository, CompanionRequest, CompanionReview,
    CompanionReviewSummary, CompanionRun, CompanionStatus, CompanionToolCall, CompanionWorktree,
    MAX_COMPANION_TEXT_CHARACTERS, bounded_host_addresses, valid_relay_scheme,
};
use tokio::sync::{Mutex, Notify, watch};
use zeroize::Zeroize;

use crate::host::{LOST_AFTER, PairedHost, Route, lost, rejected};
use crate::wire::{Answers, RunEvent, RunWatch, accepted, encode, failure};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);
const REPLY_LIMIT: Duration = Duration::from_secs(30);
const CLIENT_CLOSE: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Silent,
    Unreachable,
    Busy,
    HostFailed,
    NotPaired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedComputer {
    pub host: String,
    pub capabilities: BTreeSet<CompanionCapability>,
}

#[derive(Clone)]
enum Phase {
    Connecting,
    Connected(Connection),
    Silent,
    Unreachable,
    Busy,
    HostFailed,
    NotPaired,
}

impl Phase {
    fn state(&self) -> ConnectionState {
        match self {
            Self::Connecting => ConnectionState::Connecting,
            Self::Connected(_) => ConnectionState::Connected,
            Self::Silent => ConnectionState::Silent,
            Self::Unreachable => ConnectionState::Unreachable,
            Self::Busy => ConnectionState::Busy,
            Self::HostFailed => ConnectionState::HostFailed,
            Self::NotPaired => ConnectionState::NotPaired,
        }
    }
}

fn after_dial_failure(error: &Error) -> Phase {
    match error {
        Error::Companion { reason: CompanionRejection::Busy } => Phase::Busy,
        Error::Companion { reason: CompanionRejection::HostUnavailable } => Phase::HostFailed,
        Error::Companion { reason: CompanionRejection::NotPaired } => Phase::NotPaired,
        _ => Phase::Unreachable,
    }
}

fn after_hold_loss(error: &Error) -> Phase {
    match error {
        Error::Companion { reason: CompanionRejection::Busy } => Phase::Busy,
        Error::Companion { reason: CompanionRejection::HostUnavailable } => Phase::HostFailed,
        Error::Companion { reason: CompanionRejection::NotPaired } => Phase::NotPaired,
        Error::Transport { cause: TransportCause::TimedOut, .. } => Phase::Silent,
        _ => Phase::Unreachable,
    }
}

fn locked<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct Link {
    phone_key: [u8; 32],
    host: Mutex<PairedHost>,
    fingerprint: String,
    phase: watch::Sender<Phase>,
    address: watch::Sender<Option<CompanionDeviceInfo>>,
    wake: Notify,
    running: AtomicBool,
    closed: AtomicBool,
}

enum DialOutcome {
    Suspended,
    Failed(Phase),
}

enum HoldOutcome {
    Suspended,
    Lost(Phase),
}

impl Link {
    fn resting(&self) -> bool {
        self.closed.load(Ordering::Acquire) || !self.running.load(Ordering::Acquire)
    }

    async fn apply_device(&self, mut device: CompanionDeviceInfo) {
        device.relay = device.relay.filter(|relay| valid_relay_scheme(relay));
        device.addresses = bounded_host_addresses(device.addresses);
        if device.relay.is_some() || !device.addresses.is_empty() {
            let mut host = self.host.lock().await;
            host.relay = device.relay.clone();
            host.addresses = device.addresses.clone();
        }
        self.address.send_replace(Some(device));
    }

    async fn dial(
        &self,
        secret: &SecretKey,
    ) -> std::result::Result<(Endpoint, Connection), DialOutcome> {
        let host = self.host.lock().await.clone();
        let route =
            Route::new(&host).map_err(|error| DialOutcome::Failed(after_dial_failure(&error)))?;
        let endpoint = route
            .bind(secret)
            .await
            .map_err(|error| DialOutcome::Failed(after_dial_failure(&error)))?;
        if self.resting() {
            endpoint.close().await;
            return Err(DialOutcome::Suspended);
        }
        let connection = match route.dial(&endpoint).await {
            Ok(connection) => connection,
            Err(error) => {
                endpoint.close().await;
                return Err(DialOutcome::Failed(after_dial_failure(&error)));
            }
        };
        let admitted = self.admit(&connection, &route.fingerprint).await;
        match admitted {
            Ok(device) => {
                self.apply_device(device).await;
                Ok((endpoint, connection))
            }
            Err(error) => {
                endpoint.close().await;
                Err(DialOutcome::Failed(after_dial_failure(&error)))
            }
        }
    }

    async fn admit(
        &self,
        connection: &Connection,
        fingerprint: &str,
    ) -> Result<CompanionDeviceInfo> {
        let frame = encode(&CompanionRequest::Device)?;
        let admission = async {
            let answers = Answers::ask(connection, fingerprint, &frame).await?;
            answers.one().await
        };
        let reply = tokio::time::timeout(LOST_AFTER, admission)
            .await
            .map_err(|_| lost(fingerprint, TransportCause::TimedOut))??;
        match accepted(reply)? {
            CompanionReply::Device { device } => Ok(device),
            _ => Err(lost(fingerprint, TransportCause::Protocol)),
        }
    }

    async fn hold(&self, connection: &Connection) -> HoldOutcome {
        self.phase.send_replace(Phase::Connected(connection.clone()));
        loop {
            tokio::select! {
                _ = connection.closed() => {
                    let error = failure(connection, &self.fingerprint);
                    return HoldOutcome::Lost(after_hold_loss(&error));
                }
                () = self.wake.notified() => {
                    if self.resting() {
                        connection.close(VarInt::from_u32(CLIENT_CLOSE), &[]);
                        return HoldOutcome::Suspended;
                    }
                }
            }
        }
    }

    async fn run(self: Arc<Self>) {
        let secret = SecretKey::from_bytes(&self.phone_key);
        let mut retry = FIRST_RETRY;
        loop {
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            if !self.running.load(Ordering::Acquire) {
                self.wake.notified().await;
                continue;
            }
            self.phase.send_replace(Phase::Connecting);
            match self.dial(&secret).await {
                Ok((endpoint, connection)) => {
                    retry = FIRST_RETRY;
                    let outcome = self.hold(&connection).await;
                    endpoint.close().await;
                    match outcome {
                        HoldOutcome::Suspended => continue,
                        HoldOutcome::Lost(phase) => {
                            let stop = matches!(phase, Phase::NotPaired);
                            self.phase.send_replace(phase);
                            if stop {
                                self.running.store(false, Ordering::Release);
                                continue;
                            }
                        }
                    }
                }
                Err(DialOutcome::Suspended) => continue,
                Err(DialOutcome::Failed(phase)) => {
                    self.phase.send_replace(phase);
                }
            }
            if !self.running.load(Ordering::Acquire) {
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep(retry) => retry = LAST_RETRY.min(retry * 2),
                () = self.wake.notified() => retry = FIRST_RETRY,
            }
        }
    }

    fn activate(&self) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if !self.running.swap(true, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }
}

struct Announcement {
    endpoint: Endpoint,
    answers: Answers,
}

struct WatchSlot {
    watch: RunWatch,
    cancel: Notify,
}

pub struct CompanionClient {
    link: Arc<Link>,
    pairing: StdMutex<Option<Arc<Announcement>>>,
    watches: StdMutex<HashMap<u64, Arc<WatchSlot>>>,
    next_watch: AtomicU64,
    state_cursor: Mutex<Option<watch::Receiver<Phase>>>,
    address_cursor: Mutex<Option<watch::Receiver<Option<CompanionDeviceInfo>>>>,
}

impl CompanionClient {
    pub fn new(phone_key: [u8; 32], host: PairedHost) -> Result<Self> {
        let route = Route::new(&host)?;
        let link = Arc::new(Link {
            phone_key,
            host: Mutex::new(host),
            fingerprint: route.fingerprint,
            phase: watch::Sender::new(Phase::Unreachable),
            address: watch::Sender::new(None),
            wake: Notify::new(),
            running: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        });
        let driver = Arc::clone(&link);
        tokio::spawn(async move { driver.run().await });
        Ok(Self {
            link,
            pairing: StdMutex::new(None),
            watches: StdMutex::new(HashMap::new()),
            next_watch: AtomicU64::new(1),
            state_cursor: Mutex::new(None),
            address_cursor: Mutex::new(None),
        })
    }

    pub async fn pair(&self, secret: String, phone_name: String) -> Result<()> {
        if phone_name.chars().count() > MAX_COMPANION_TEXT_CHARACTERS {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let mut request = CompanionRequest::Pair { secret, name: phone_name };
        let encoded = encode(&request);
        if let CompanionRequest::Pair { secret, .. } = &mut request {
            secret.zeroize();
        }
        let frame = encoded?;
        let host = self.link.host.lock().await.clone();
        let route = Route::new(&host)?;
        let secret_key = SecretKey::from_bytes(&self.link.phone_key);
        let endpoint = route.bind(&secret_key).await?;
        let announced = async {
            let connection = route.dial(&endpoint).await?;
            let answers = Answers::ask(&connection, &route.fingerprint, &frame).await?;
            let reply = tokio::time::timeout(LOST_AFTER, answers.one())
                .await
                .map_err(|_| lost(&route.fingerprint, TransportCause::TimedOut))??;
            match accepted(reply)? {
                CompanionReply::Waiting => Ok(answers),
                _ => Err(lost(&route.fingerprint, TransportCause::Protocol)),
            }
        };
        match announced.await {
            Ok(answers) => {
                *locked(&self.pairing) = Some(Arc::new(Announcement { endpoint, answers }));
                Ok(())
            }
            Err(error) => {
                endpoint.close().await;
                Err(unpaired(error))
            }
        }
    }

    pub async fn pairing_answer(&self) -> Result<PairedComputer> {
        let not_announced = || rejected(CompanionRejection::PairingRefused);
        let announcement = locked(&self.pairing).clone().ok_or_else(not_announced)?;
        let reply = announcement.answers.one().await.and_then(accepted);
        let outcome = match reply {
            Ok(CompanionReply::Paired { host, capabilities }) => {
                Ok(PairedComputer { host, capabilities })
            }
            Ok(_) => Err(announcement.answers.protocol()),
            Err(error) => Err(unpaired(error)),
        };
        announcement.endpoint.close().await;
        *locked(&self.pairing) = None;
        outcome
    }

    pub fn start(&self) {
        self.link.activate();
    }

    pub fn resume(&self) {
        self.link.activate();
    }

    pub fn suspend(&self) {
        self.link.running.store(false, Ordering::Release);
        self.link.wake.notify_one();
    }

    pub fn close(&self) {
        self.link.closed.store(true, Ordering::Release);
        self.link.running.store(false, Ordering::Release);
        self.link.wake.notify_one();
        self.link.phase.send_modify(|_| {});
        self.link.address.send_modify(|_| {});
        if let Some(announcement) = locked(&self.pairing).take() {
            tokio::spawn(async move { announcement.endpoint.close().await });
        }
        for (_, slot) in locked(&self.watches).drain() {
            slot.cancel.notify_waiters();
        }
    }

    pub async fn next_state(&self) -> Option<ConnectionState> {
        let mut cursor = self.state_cursor.lock().await;
        let first_subscription = cursor.is_none();
        let receiver = cursor.get_or_insert_with(|| self.link.phase.subscribe());
        if !first_subscription && receiver.changed().await.is_err() {
            return None;
        }
        if self.link.closed.load(Ordering::Acquire) {
            return None;
        }
        Some(receiver.borrow().state())
    }

    pub async fn next_address(&self) -> Option<CompanionDeviceInfo> {
        loop {
            let mut cursor = self.address_cursor.lock().await;
            let first_subscription = cursor.is_none();
            let receiver = cursor.get_or_insert_with(|| self.link.address.subscribe());
            if !first_subscription && receiver.changed().await.is_err() {
                return None;
            }
            if self.link.closed.load(Ordering::Acquire) {
                return None;
            }
            let current = receiver.borrow().clone();
            if current.is_some() {
                return current;
            }
        }
    }

    fn live_connection(&self) -> Result<Connection> {
        match &*self.link.phase.borrow() {
            Phase::Connected(connection) if !self.link.resting() => Ok(connection.clone()),
            Phase::NotPaired => Err(rejected(CompanionRejection::NotPaired)),
            Phase::Connected(_)
            | Phase::Connecting
            | Phase::Silent
            | Phase::Unreachable
            | Phase::Busy
            | Phase::HostFailed => Err(rejected(CompanionRejection::NotConnected)),
        }
    }

    async fn request(&self, request: CompanionRequest) -> Result<CompanionReply> {
        let connection = self.live_connection()?;
        let frame = encode(&request)?;
        let answers = Answers::ask(&connection, &self.link.fingerprint, &frame).await?;
        let reply = tokio::time::timeout(REPLY_LIMIT, answers.one())
            .await
            .map_err(|_| lost(&self.link.fingerprint, TransportCause::TimedOut))??;
        accepted(reply)
    }

    fn unexpected<T>(&self) -> Result<T> {
        Err(lost(&self.link.fingerprint, TransportCause::Protocol))
    }

    pub async fn repositories(&self) -> Result<Vec<CompanionRepository>> {
        match self.request(CompanionRequest::Repositories).await? {
            CompanionReply::Repositories { repositories } => Ok(repositories),
            _ => self.unexpected(),
        }
    }

    pub async fn status(&self, repository: String) -> Result<CompanionStatus> {
        match self.request(CompanionRequest::Status { repository }).await? {
            CompanionReply::Status { status } => Ok(status),
            _ => self.unexpected(),
        }
    }

    pub async fn worktrees(&self, repository: String) -> Result<Vec<CompanionWorktree>> {
        match self.request(CompanionRequest::Worktrees { repository }).await? {
            CompanionReply::Worktrees { worktrees } => Ok(worktrees),
            _ => self.unexpected(),
        }
    }

    pub async fn runs(&self, repository: String) -> Result<Vec<CompanionRun>> {
        match self.request(CompanionRequest::Runs { repository }).await? {
            CompanionReply::Runs { runs } => Ok(runs),
            _ => self.unexpected(),
        }
    }

    pub async fn approvals(&self) -> Result<Vec<CompanionApproval>> {
        match self.request(CompanionRequest::Approvals).await? {
            CompanionReply::Approvals { approvals } => Ok(approvals),
            _ => self.unexpected(),
        }
    }

    pub async fn pending_tool_calls(&self) -> Result<Vec<CompanionToolCall>> {
        match self.request(CompanionRequest::PendingToolCalls).await? {
            CompanionReply::PendingToolCalls { calls } => Ok(calls),
            _ => self.unexpected(),
        }
    }

    pub async fn reviews(&self, repository: String) -> Result<Vec<CompanionReview>> {
        match self.request(CompanionRequest::Reviews { repository }).await? {
            CompanionReply::Reviews { reviews } => Ok(reviews),
            _ => self.unexpected(),
        }
    }

    pub async fn review_summary(
        &self,
        repository: String,
        number: u64,
    ) -> Result<CompanionReviewSummary> {
        match self.request(CompanionRequest::ReviewSummary { repository, number }).await? {
            CompanionReply::ReviewSummary { summary } => Ok(summary),
            _ => self.unexpected(),
        }
    }

    pub async fn actions(&self) -> Result<Vec<CompanionActionRecord>> {
        match self.request(CompanionRequest::Actions).await? {
            CompanionReply::Actions { actions } => Ok(actions),
            _ => self.unexpected(),
        }
    }

    pub async fn act(&self, sequence: u64, action: CompanionAction) -> Result<()> {
        let connection = self.live_connection()?;
        let frame = encode(&CompanionRequest::Act { sequence, action })?;
        let (send, answers) = Answers::open(&connection, &self.link.fingerprint).await?;
        let exchange = async {
            answers.send(send, &frame).await?;
            answers.one().await
        };
        let reply = tokio::time::timeout(REPLY_LIMIT, exchange)
            .await
            .map_err(|_| lost(&self.link.fingerprint, TransportCause::TimedOut))??;
        match reply {
            CompanionReply::Accepted => Ok(()),
            other => accepted(other).map(drop),
        }
    }

    pub async fn watch_run(&self, run_id: AgentRunId) -> Result<u64> {
        let connection = self.live_connection()?;
        let frame = encode(&CompanionRequest::WatchRun { run_id })?;
        let answers = Answers::ask(&connection, &self.link.fingerprint, &frame).await?;
        let id = self.next_watch.fetch_add(1, Ordering::Relaxed);
        let slot = Arc::new(WatchSlot { watch: RunWatch { answers }, cancel: Notify::new() });
        locked(&self.watches).insert(id, slot);
        Ok(id)
    }

    pub async fn next_run_event(&self, watch: u64) -> Result<Option<RunEvent>> {
        let Some(slot) = locked(&self.watches).get(&watch).map(Arc::clone) else {
            return Ok(None);
        };
        tokio::select! {
            event = slot.watch.next() => event,
            () = slot.cancel.notified() => Ok(None),
        }
    }

    pub fn end_watch(&self, watch: u64) {
        if let Some(slot) = locked(&self.watches).remove(&watch) {
            slot.cancel.notify_waiters();
        }
    }
}

fn unpaired(error: Error) -> Error {
    match error {
        Error::Companion { reason: CompanionRejection::NotPaired } => {
            rejected(CompanionRejection::PairingRefused)
        }
        error => error,
    }
}

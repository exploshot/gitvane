use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use iroh::endpoint::{Connection, VarInt};
use iroh::{Endpoint, SecretKey};
use parking_lot::Mutex as SyncMutex;
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{
    COMPANION_PROTOCOL, CompanionAction, CompanionActionRecord, CompanionAgentOptions,
    CompanionApproval, CompanionCapability, CompanionChanges, CompanionDashboard,
    CompanionDeviceInfo, CompanionFileDiff, CompanionHistory, CompanionHistoryCursor,
    CompanionInbox, CompanionIssue, CompanionIssueList, CompanionIssueQuery, CompanionJobLog,
    CompanionPullBranches, CompanionPullRequest, CompanionRefs, CompanionReply,
    CompanionRepository, CompanionRequest, CompanionReview, CompanionReviewSummary,
    CompanionRewrite, CompanionRewritePreview, CompanionRuns, CompanionStashes, CompanionStatus,
    CompanionToolCall, CompanionWorkspace, CompanionWorktree, MAX_COMPANION_TEXT_CHARACTERS,
    bounded_host_addresses, valid_relay_scheme,
};
use shared_types::provider::ProviderReviewerCandidate;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, Notify, watch};
use zeroize::Zeroize;

use crate::host::{LOST_AFTER, PairedHost, Route, lost, rejected};
use crate::wire::{Answers, RunEvent, RunWatch, accepted, encode, failure};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);
const PROBE_LIMIT: Duration = Duration::from_secs(2);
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
        Error::Companion {
            reason: CompanionRejection::HostUnavailable | CompanionRejection::HostRefused,
        }
        | Error::RemoteCall { .. } => Phase::HostFailed,
        Error::Companion { reason: CompanionRejection::NotPaired } => Phase::NotPaired,
        _ => Phase::Unreachable,
    }
}

fn after_hold_loss(error: &Error) -> Phase {
    match error {
        Error::Transport { cause: TransportCause::TimedOut, .. } => Phase::Silent,
        error => after_dial_failure(error),
    }
}

fn request_unknown_to_older_computer(error: &Error) -> bool {
    let malformed = rejected(CompanionRejection::MalformedRequest);
    matches!(error, Error::RemoteCall { code, .. } if *code == malformed.code())
}

fn unanswered(fingerprint: &str) -> Error {
    lost(fingerprint, TransportCause::Unreachable)
}

struct Link {
    secret: SecretKey,
    host: Mutex<PairedHost>,
    fingerprint: String,
    phase: watch::Sender<Phase>,
    address: watch::Sender<Option<CompanionDeviceInfo>>,
    wake: Notify,
    network: watch::Sender<()>,
    running: AtomicBool,
    closed: AtomicBool,
    open_requests: AtomicUsize,
    driver_started: AtomicBool,
}

enum DialOutcome {
    Suspended,
    Failed(Phase),
}

enum HoldOutcome {
    Suspended,
    Lost(Phase),
    Moved,
}

struct OpenRequest(Arc<Link>);

impl OpenRequest {
    fn new(link: &Arc<Link>) -> Self {
        link.open_requests.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(link))
    }
}

impl Drop for OpenRequest {
    fn drop(&mut self) {
        self.0.open_requests.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn following_network<T>(
    endpoint: &Endpoint,
    network: &mut watch::Receiver<()>,
    moved: &mut bool,
    work: impl Future<Output = T>,
) -> T {
    tokio::pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return done,
            Ok(()) = network.changed() => {
                *moved = true;
                endpoint.network_change().await;
            }
        }
    }
}

impl Link {
    fn resting(&self) -> bool {
        self.closed.load(Ordering::Acquire) || !self.running.load(Ordering::Acquire)
    }

    fn publish(&self, next: Phase) -> bool {
        self.phase.send_if_modified(|phase| {
            let active = !self.resting();
            if active {
                *phase = next;
            }
            active
        })
    }

    fn ensure_driver(self: &Arc<Self>) {
        if !self.driver_started.swap(true, Ordering::AcqRel) {
            let driver = Arc::clone(self);
            tokio::spawn(async move { driver.run().await });
        }
    }

    async fn apply_device(&self, mut device: CompanionDeviceInfo) {
        device.relay = device.relay.filter(|relay| valid_relay_scheme(relay));
        device.addresses = bounded_host_addresses(device.addresses);
        self.host.lock().await.learn(device.relay.as_deref(), &device.addresses);
        self.address.send_replace(Some(device));
    }

    async fn dial(
        &self,
        network: &mut watch::Receiver<()>,
    ) -> std::result::Result<(Endpoint, Connection), DialOutcome> {
        let host = self.host.lock().await.clone();
        let route =
            Route::new(&host).map_err(|error| DialOutcome::Failed(after_dial_failure(&error)))?;
        let endpoint = route
            .bind(&self.secret)
            .await
            .map_err(|error| DialOutcome::Failed(after_dial_failure(&error)))?;
        if self.resting() {
            endpoint.close().await;
            return Err(DialOutcome::Suspended);
        }
        let mut moved = false;
        let dialed = following_network(&endpoint, network, &mut moved, async {
            let connection = route.dial(&endpoint).await?;
            self.exchange(&connection, &CompanionRequest::Repositories, LOST_AFTER).await?;
            Ok::<_, Error>(connection)
        })
        .await;
        if moved {
            network.mark_changed();
        }
        match dialed {
            Ok(connection) => Ok((endpoint, connection)),
            Err(error) => {
                endpoint.close().await;
                Err(DialOutcome::Failed(after_dial_failure(&error)))
            }
        }
    }

    async fn exchange(
        &self,
        connection: &Connection,
        request: &CompanionRequest,
        limit: Duration,
    ) -> Result<CompanionReply> {
        let frame = encode(request)?;
        let answered = async {
            let answers = Answers::ask(connection, &self.fingerprint, &frame).await?;
            answers.one().await
        };
        let reply = tokio::time::timeout(limit, answered)
            .await
            .map_err(|_| lost(&self.fingerprint, TransportCause::TimedOut))??;
        accepted(reply)
    }

    async fn probe(&self, connection: &Connection) -> Result<CompanionReply> {
        let request = CompanionRequest::Repositories;
        match self.exchange(connection, &request, PROBE_LIMIT).await {
            Err(Error::Transport { .. }) if self.open_requests.load(Ordering::Acquire) > 0 => {
                self.exchange(connection, &request, LOST_AFTER).await
            }
            answer => answer,
        }
    }

    async fn learn_device(&self, connection: &Connection) -> Result<()> {
        let request = CompanionRequest::Device {
            knows: CompanionCapability::ALL.into(),
            protocol: COMPANION_PROTOCOL,
        };
        match self.exchange(connection, &request, REPLY_LIMIT).await {
            Ok(CompanionReply::Device { device }) => {
                self.apply_device(device).await;
                Ok(())
            }
            Ok(_) => Err(lost(&self.fingerprint, TransportCause::Protocol)),
            Err(error) if request_unknown_to_older_computer(&error) => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn hold(
        &self,
        endpoint: &Endpoint,
        connection: &Connection,
        network: &mut watch::Receiver<()>,
    ) -> HoldOutcome {
        if !self.publish(Phase::Connected(connection.clone())) {
            connection.close(VarInt::from_u32(CLIENT_CLOSE), &[]);
            return HoldOutcome::Suspended;
        }
        let learning = self.learn_device(connection);
        tokio::pin!(learning);
        let mut learned = false;
        loop {
            tokio::select! {
                _ = connection.closed() => {
                    let error = failure(connection, &self.fingerprint);
                    return HoldOutcome::Lost(after_hold_loss(&error));
                }
                answer = &mut learning, if !learned => match answer {
                    Ok(()) => learned = true,
                    Err(error) => return HoldOutcome::Lost(after_hold_loss(&error)),
                },
                () = self.wake.notified() => {
                    if !self.publish(Phase::Connected(connection.clone())) {
                        connection.close(VarInt::from_u32(CLIENT_CLOSE), &[]);
                        return HoldOutcome::Suspended;
                    }
                }
                Ok(()) = network.changed() => {
                    endpoint.network_change().await;
                    match self.probe(connection).await {
                        Ok(_) => {}
                        Err(Error::Transport { .. }) => {
                            connection.close(VarInt::from_u32(CLIENT_CLOSE), &[]);
                            return HoldOutcome::Moved;
                        }
                        Err(error) => return HoldOutcome::Lost(after_hold_loss(&error)),
                    }
                }
            }
        }
    }

    fn settle(&self, phase: Phase) {
        if matches!(phase, Phase::NotPaired) {
            self.running.store(false, Ordering::Release);
        }
        self.phase.send_replace(phase);
    }

    async fn run(self: Arc<Self>) {
        let mut retry = FIRST_RETRY;
        let mut network = self.network.subscribe();
        loop {
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            if !self.running.load(Ordering::Acquire) {
                self.wake.notified().await;
                network.mark_unchanged();
                continue;
            }
            if !self.publish(Phase::Connecting) {
                continue;
            }
            match self.dial(&mut network).await {
                Ok((endpoint, connection)) => {
                    retry = FIRST_RETRY;
                    match self.hold(&endpoint, &connection, &mut network).await {
                        HoldOutcome::Suspended => {
                            endpoint.close().await;
                            continue;
                        }
                        HoldOutcome::Lost(phase) => {
                            endpoint.close().await;
                            self.settle(phase);
                        }
                        HoldOutcome::Moved => {
                            tokio::spawn(async move { endpoint.close().await });
                            continue;
                        }
                    }
                }
                Err(DialOutcome::Suspended) => continue,
                Err(DialOutcome::Failed(phase)) => self.settle(phase),
            }
            if !self.running.load(Ordering::Acquire) {
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep(retry) => retry = LAST_RETRY.min(retry * 2),
                () = self.wake.notified() => retry = FIRST_RETRY,
                Ok(()) = network.changed() => retry = FIRST_RETRY,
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
    runtime: Handle,
}

struct WatchSlot {
    watch: RunWatch,
    cancel: Notify,
}

pub struct CompanionClient {
    link: Arc<Link>,
    pairing: SyncMutex<Option<Arc<Announcement>>>,
    pairing_cancel: Notify,
    watches: SyncMutex<HashMap<u64, Arc<WatchSlot>>>,
    next_watch: AtomicU64,
    state_cursor: Mutex<Option<watch::Receiver<Phase>>>,
    address_cursor: Mutex<Option<watch::Receiver<Option<CompanionDeviceInfo>>>>,
}

impl CompanionClient {
    pub fn new(phone_key: &[u8; 32], host: PairedHost) -> Result<Self> {
        let route = Route::new(&host)?;
        let link = Arc::new(Link {
            secret: SecretKey::from_bytes(phone_key),
            host: Mutex::new(host),
            fingerprint: route.fingerprint,
            phase: watch::Sender::new(Phase::Connecting),
            address: watch::Sender::new(None),
            wake: Notify::new(),
            network: watch::Sender::new(()),
            running: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            open_requests: AtomicUsize::new(0),
            driver_started: AtomicBool::new(false),
        });
        Ok(Self {
            link,
            pairing: SyncMutex::new(None),
            pairing_cancel: Notify::new(),
            watches: SyncMutex::new(HashMap::new()),
            next_watch: AtomicU64::new(1),
            state_cursor: Mutex::new(None),
            address_cursor: Mutex::new(None),
        })
    }

    pub async fn pair(&self, mut secret: String, phone_name: String) -> Result<()> {
        if phone_name.chars().count() > MAX_COMPANION_TEXT_CHARACTERS {
            secret.zeroize();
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
        let endpoint = route.bind(&self.link.secret).await?;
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
        let outcome = tokio::select! {
            outcome = announced => outcome,
            () = self.pairing_cancel.notified() => Err(rejected(CompanionRejection::PairingRefused)),
        };
        match outcome {
            Ok(answers) => {
                *self.pairing.lock() =
                    Some(Arc::new(Announcement { endpoint, answers, runtime: Handle::current() }));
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
        let announcement = self.pairing.lock().clone().ok_or_else(not_announced)?;
        let reply = tokio::select! {
            reply = announcement.answers.one() => reply.and_then(accepted),
            () = self.pairing_cancel.notified() => Err(rejected(CompanionRejection::PairingRefused)),
        };
        let outcome = match reply {
            Ok(CompanionReply::Paired { host, capabilities }) => {
                Ok(PairedComputer { host, capabilities })
            }
            Ok(_) => Err(announcement.answers.protocol()),
            Err(error) => Err(unpaired(error)),
        };
        announcement.endpoint.close().await;
        *self.pairing.lock() = None;
        outcome
    }

    pub fn start(&self) {
        self.link.activate();
    }

    pub fn resume(&self) {
        self.link.activate();
    }

    pub fn network_changed(&self) {
        self.link.network.send_replace(());
    }

    pub fn suspend(&self) {
        self.link.running.store(false, Ordering::Release);
        self.link.phase.send_if_modified(|phase| {
            let connected = matches!(phase, Phase::Connected(_) | Phase::Connecting);
            if connected {
                *phase = Phase::Unreachable;
            }
            connected
        });
        self.link.wake.notify_one();
    }

    pub fn close(&self) {
        self.link.closed.store(true, Ordering::Release);
        self.link.running.store(false, Ordering::Release);
        self.link.wake.notify_one();
        self.link.phase.send_modify(|_| {});
        self.link.address.send_modify(|_| {});
        self.pairing_cancel.notify_one();
        if let Some(announcement) = self.pairing.lock().take() {
            let runtime = announcement.runtime.clone();
            runtime.spawn(async move { announcement.endpoint.close().await });
        }
        for (_, slot) in self.watches.lock().drain() {
            slot.cancel.notify_one();
        }
    }

    pub async fn next_state(&self) -> Option<ConnectionState> {
        self.link.ensure_driver();
        if self.link.closed.load(Ordering::Acquire) {
            return None;
        }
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
        self.link.ensure_driver();
        loop {
            if self.link.closed.load(Ordering::Acquire) {
                return None;
            }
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
        self.link.ensure_driver();
        let connection = self.live_connection()?;
        let _open = OpenRequest::new(&self.link);
        self.link.exchange(&connection, &request, REPLY_LIMIT).await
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

    pub async fn worktrees(&self, repository: String) -> Result<(Vec<CompanionWorktree>, usize)> {
        match self.request(CompanionRequest::Worktrees { repository }).await? {
            CompanionReply::Worktrees { worktrees, count } => Ok((worktrees, count)),
            _ => self.unexpected(),
        }
    }

    pub async fn runs(&self, repository: String) -> Result<CompanionRuns> {
        match self.request(CompanionRequest::Runs { repository }).await? {
            CompanionReply::Runs { runs } => Ok(runs),
            _ => self.unexpected(),
        }
    }

    pub async fn approvals(&self) -> Result<(Vec<CompanionApproval>, usize)> {
        match self.request(CompanionRequest::Approvals).await? {
            CompanionReply::Approvals { approvals, count } => Ok((approvals, count)),
            _ => self.unexpected(),
        }
    }

    pub async fn pending_tool_calls(&self) -> Result<Vec<CompanionToolCall>> {
        match self.request(CompanionRequest::PendingToolCalls).await? {
            CompanionReply::PendingToolCalls { calls } => Ok(calls),
            _ => self.unexpected(),
        }
    }

    pub async fn reviews(&self, repository: String) -> Result<(Vec<CompanionReview>, usize)> {
        match self.request(CompanionRequest::Reviews { repository }).await? {
            CompanionReply::Reviews { reviews, count } => Ok((reviews, count)),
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

    pub async fn review_file(
        &self,
        repository: String,
        number: u64,
        head: String,
        file: String,
        from: u64,
    ) -> Result<CompanionFileDiff> {
        let request = CompanionRequest::ReviewFile { repository, number, head, file, from };
        match self.request(request).await? {
            CompanionReply::ReviewFile { file } => Ok(file),
            _ => self.unexpected(),
        }
    }

    pub async fn history(
        &self,
        repository: String,
        reference: Option<String>,
        after: Option<CompanionHistoryCursor>,
    ) -> Result<CompanionHistory> {
        match self.request(CompanionRequest::History { repository, reference, after }).await? {
            CompanionReply::History { history } => Ok(history),
            _ => self.unexpected(),
        }
    }

    pub async fn changes(
        &self,
        repository: String,
        commit: String,
        stash: bool,
    ) -> Result<CompanionChanges> {
        match self.request(CompanionRequest::Changes { repository, commit, stash }).await? {
            CompanionReply::Changes { changes } => Ok(changes),
            _ => self.unexpected(),
        }
    }

    pub async fn change_file(
        &self,
        repository: String,
        commit: String,
        stash: bool,
        file: String,
        from: u64,
    ) -> Result<CompanionFileDiff> {
        let request = CompanionRequest::ChangeFile { repository, commit, stash, file, from };
        match self.request(request).await? {
            CompanionReply::ReviewFile { file } => Ok(file),
            _ => self.unexpected(),
        }
    }

    pub async fn file_history(
        &self,
        repository: String,
        revision: Option<String>,
        file: String,
    ) -> Result<CompanionHistory> {
        match self.request(CompanionRequest::FileHistory { repository, revision, file }).await? {
            CompanionReply::History { history } => Ok(history),
            _ => self.unexpected(),
        }
    }

    pub async fn refs(&self, repository: String) -> Result<CompanionRefs> {
        match self.request(CompanionRequest::Refs { repository }).await? {
            CompanionReply::Refs { refs } => Ok(refs),
            _ => self.unexpected(),
        }
    }

    pub async fn workspace(&self, repository: String) -> Result<CompanionWorkspace> {
        match self.request(CompanionRequest::Workspace { repository }).await? {
            CompanionReply::Workspace { workspace } => Ok(workspace),
            _ => self.unexpected(),
        }
    }

    pub async fn rewrite_preview(
        &self,
        repository: String,
        rewrite: CompanionRewrite,
    ) -> Result<CompanionRewritePreview> {
        match self
            .request(CompanionRequest::RewritePreview {
                repository,
                rewrite,
                shows_unchecked_protection: true,
            })
            .await?
        {
            CompanionReply::RewritePreview { preview } => Ok(preview),
            _ => self.unexpected(),
        }
    }

    pub async fn agent_options(
        &self,
        repository: String,
        executions_only: bool,
    ) -> Result<CompanionAgentOptions> {
        let request = CompanionRequest::AgentOptions { repository, executions_only };
        match self.request(request).await? {
            CompanionReply::AgentOptions { options } => Ok(options),
            _ => self.unexpected(),
        }
    }

    pub async fn stashes(&self, repository: String) -> Result<CompanionStashes> {
        match self.request(CompanionRequest::Stashes { repository }).await? {
            CompanionReply::Stashes { stashes } => Ok(stashes),
            _ => self.unexpected(),
        }
    }

    pub async fn pull_request(
        &self,
        repository: String,
        number: u64,
    ) -> Result<CompanionPullRequest> {
        match self.request(CompanionRequest::PullRequest { repository, number }).await? {
            CompanionReply::PullRequest { pull_request } => Ok(pull_request),
            _ => self.unexpected(),
        }
    }

    pub async fn job_log(&self, repository: String, check: String) -> Result<CompanionJobLog> {
        match self.request(CompanionRequest::JobLog { repository, check }).await? {
            CompanionReply::JobLog { log } => Ok(log),
            _ => self.unexpected(),
        }
    }

    pub async fn reviewer_candidates(
        &self,
        repository: String,
        query: String,
    ) -> Result<Vec<ProviderReviewerCandidate>> {
        match self.request(CompanionRequest::ReviewerCandidates { repository, query }).await? {
            CompanionReply::ReviewerCandidates { candidates } => Ok(candidates),
            _ => self.unexpected(),
        }
    }

    pub async fn pull_request_branches(&self, repository: String) -> Result<CompanionPullBranches> {
        match self.request(CompanionRequest::PullRequestBranches { repository }).await? {
            CompanionReply::PullRequestBranches { branches } => Ok(branches),
            _ => self.unexpected(),
        }
    }

    pub async fn inbox(&self, from: u32, refresh: bool) -> Result<CompanionInbox> {
        match self.request(CompanionRequest::Inbox { from, refresh }).await? {
            CompanionReply::Inbox { inbox } => Ok(inbox),
            _ => self.unexpected(),
        }
    }

    pub async fn dashboard(&self, refresh: bool) -> Result<CompanionDashboard> {
        match self.request(CompanionRequest::Dashboard { refresh }).await? {
            CompanionReply::Dashboard { dashboard } => Ok(dashboard),
            _ => self.unexpected(),
        }
    }

    pub async fn issues(&self, query: CompanionIssueQuery) -> Result<CompanionIssueList> {
        match self.request(CompanionRequest::Issues(query)).await? {
            CompanionReply::Issues { issues } => Ok(issues),
            _ => self.unexpected(),
        }
    }

    pub async fn issue(
        &self,
        repository: String,
        tracker: Option<String>,
        key: String,
    ) -> Result<CompanionIssue> {
        match self.request(CompanionRequest::Issue { repository, tracker, key }).await? {
            CompanionReply::Issue { issue } => Ok(issue),
            _ => self.unexpected(),
        }
    }

    pub async fn actions(&self) -> Result<(Vec<CompanionActionRecord>, usize)> {
        match self.request(CompanionRequest::Actions).await? {
            CompanionReply::Actions { actions, count } => Ok((actions, count)),
            _ => self.unexpected(),
        }
    }

    pub async fn act(&self, sequence: u64, action: CompanionAction) -> Result<()> {
        self.link.ensure_driver();
        let connection = self.live_connection()?;
        let frame = encode(&CompanionRequest::Act { sequence, action })?;
        let _open = OpenRequest::new(&self.link);
        let (send, answers) = Answers::open(&connection, &self.link.fingerprint).await?;
        answers.send(send, &frame).await?;
        match tokio::time::timeout(REPLY_LIMIT, answers.one()).await {
            Ok(Ok(CompanionReply::Accepted)) => Ok(()),
            Ok(Ok(refused @ CompanionReply::Refused { .. })) => accepted(refused).map(drop),
            Ok(_) | Err(_) => Err(unanswered(&self.link.fingerprint)),
        }
    }

    pub async fn watch_run(&self, run_id: AgentRunId) -> Result<u64> {
        self.link.ensure_driver();
        let connection = self.live_connection()?;
        let frame = encode(&CompanionRequest::WatchRun { run_id })?;
        let answers = Answers::ask(&connection, &self.link.fingerprint, &frame).await?;
        let id = self.next_watch.fetch_add(1, Ordering::Relaxed);
        let slot = Arc::new(WatchSlot { watch: RunWatch { answers }, cancel: Notify::new() });
        self.watches.lock().insert(id, slot);
        Ok(id)
    }

    pub async fn next_run_event(&self, watch: u64) -> Result<Option<RunEvent>> {
        let Some(slot) = self.watches.lock().get(&watch).map(Arc::clone) else {
            return Ok(None);
        };
        tokio::select! {
            event = slot.watch.next() => event,
            () = slot.cancel.notified() => Ok(None),
        }
    }

    pub fn end_watch(&self, watch: u64) {
        if let Some(slot) = self.watches.lock().remove(&watch) {
            slot.cancel.notify_one();
        }
    }
}

impl Drop for CompanionClient {
    fn drop(&mut self) {
        self.close();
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

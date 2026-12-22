use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::endpoint::Connection;
use iroh::{Endpoint, SecretKey};
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{
    CompanionAction, CompanionActionRecord, CompanionApproval, CompanionReply, CompanionRepository,
    CompanionRequest, CompanionReview, CompanionReviewSummary, CompanionRun, CompanionStatus,
    CompanionWorktree,
};
use team_docs::DeviceKey;
use tokio::sync::{Mutex, Notify, oneshot, watch};
use tokio::task::JoinHandle;

use crate::host::{LOST_AFTER, PairedHost, Route, rejected};
use crate::wire::{Answers, RunWatch, accepted, encode, failure};

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);
const REPLY_LIMIT: Duration = Duration::from_secs(30);
const SEQUENCE_UNAVAILABLE: &str = "no further action number is available";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Reconnecting,
    Offline,
    Busy,
    NotPaired,
}

#[derive(Clone)]
enum Phase {
    Connected(Connection),
    Reconnecting,
    Offline,
    Busy,
    NotPaired,
}

impl Phase {
    fn state(&self) -> ConnectionState {
        match self {
            Self::Connected(_) => ConnectionState::Connected,
            Self::Reconnecting => ConnectionState::Reconnecting,
            Self::Offline => ConnectionState::Offline,
            Self::Busy => ConnectionState::Busy,
            Self::NotPaired => ConnectionState::NotPaired,
        }
    }

    fn after(error: &Error, otherwise: Self) -> Self {
        match error {
            Error::Companion { reason: CompanionRejection::NotPaired } => Self::NotPaired,
            Error::Companion { reason: CompanionRejection::Busy } => Self::Busy,
            _ => otherwise,
        }
    }
}

struct Link {
    secret: SecretKey,
    route: Route,
    phase: watch::Sender<Phase>,
    wake: Notify,
}

struct Driver {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

pub struct CompanionClient {
    link: Arc<Link>,
    driver: Mutex<Option<Driver>>,
    acting: Mutex<()>,
    last_sequence: AtomicU64,
}

impl CompanionClient {
    pub async fn connect(key: &DeviceKey, host: PairedHost, last_sequence: u64) -> Result<Self> {
        let link = Link {
            secret: SecretKey::from_bytes(key.secret_bytes()),
            route: Route::new(&host)?,
            phase: watch::Sender::new(Phase::Offline),
            wake: Notify::new(),
        };
        let client = Self {
            link: Arc::new(link),
            driver: Mutex::default(),
            acting: Mutex::default(),
            last_sequence: AtomicU64::new(last_sequence),
        };
        client.resume().await?;
        Ok(client)
    }

    pub async fn resume(&self) -> Result<()> {
        let mut driver = self.driver.lock().await;
        if driver.is_some() && self.state() != ConnectionState::NotPaired {
            self.link.phase.send_if_modified(|phase| {
                let waiting = matches!(phase, Phase::Offline | Phase::Busy);
                if waiting {
                    *phase = Phase::Reconnecting;
                }
                waiting
            });
            self.link.wake.notify_one();
            return Ok(());
        }
        self.stop(driver.take()).await?;
        self.link.phase.send_replace(Phase::Reconnecting);
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(Arc::clone(&self.link).run(stopped));
        *driver = Some(Driver { stop, task });
        Ok(())
    }

    pub async fn suspend(&self) -> Result<()> {
        let mut driver = self.driver.lock().await;
        self.stop(driver.take()).await?;
        self.link.phase.send_replace(Phase::Offline);
        Ok(())
    }

    async fn stop(&self, driver: Option<Driver>) -> Result<()> {
        let Some(Driver { stop, task }) = driver else {
            return Ok(());
        };
        drop(stop);
        task.await.map_err(|_| self.link.route.lost(TransportCause::Other))
    }

    pub fn state(&self) -> ConnectionState {
        self.link.phase.borrow().state()
    }

    pub async fn next_state(&self, seen: ConnectionState) -> Result<ConnectionState> {
        self.settled(|phase| phase.state() != seen).await.map(|phase| phase.state())
    }

    async fn settled(&self, reached: impl FnMut(&Phase) -> bool) -> Result<Phase> {
        let mut phases = self.link.phase.subscribe();
        let phase = phases
            .wait_for(reached)
            .await
            .map_err(|_| self.link.route.lost(TransportCause::Unreachable))?;
        Ok(phase.clone())
    }

    async fn connection(&self) -> Result<Connection> {
        match self.settled(|phase| !matches!(phase, Phase::Reconnecting)).await? {
            Phase::Connected(connection) => Ok(connection),
            Phase::Busy => Err(rejected(CompanionRejection::Busy)),
            Phase::NotPaired => Err(rejected(CompanionRejection::NotPaired)),
            Phase::Offline | Phase::Reconnecting => {
                Err(self.link.route.lost(TransportCause::Unreachable))
            }
        }
    }

    async fn open(&self, request: &CompanionRequest) -> Result<Answers> {
        let frame = encode(request)?;
        let connection = self.connection().await?;
        Answers::ask(&connection, &self.link.route.fingerprint, &frame).await
    }

    async fn request(&self, request: CompanionRequest) -> Result<CompanionReply> {
        let answers = self.open(&request).await?;
        let reply = tokio::time::timeout(REPLY_LIMIT, answers.one())
            .await
            .map_err(|_| self.link.route.lost(TransportCause::TimedOut))??;
        accepted(reply)
    }

    fn unexpected<T>(&self) -> Result<T> {
        Err(self.link.route.lost(TransportCause::Protocol))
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

    pub async fn watch_run(&self, run_id: AgentRunId) -> Result<RunWatch> {
        let answers = self.open(&CompanionRequest::WatchRun { run_id }).await?;
        Ok(RunWatch { answers })
    }

    pub fn reserve_sequence(&self) -> Result<u64> {
        let unavailable = || Error::Validation { reason: SEQUENCE_UNAVAILABLE.to_owned() };
        let since_epoch =
            SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| unavailable())?;
        let now = u64::try_from(since_epoch.as_millis()).map_err(|_| unavailable())?;
        let mut last = self.last_sequence.load(Ordering::SeqCst);
        loop {
            let next = last.checked_add(1).ok_or_else(unavailable)?.max(now);
            match self.last_sequence.compare_exchange(
                last,
                next,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Ok(next),
                Err(held) => last = held,
            }
        }
    }

    pub async fn act(&self, sequence: u64, action: CompanionAction) -> Result<()> {
        let frame = encode(&CompanionRequest::Act { sequence, action })?;
        let _acting = self.acting.lock().await;
        let connection = self.connection().await?;
        let (send, answers) = Answers::open(&connection, &self.link.route.fingerprint).await?;
        let exchange = async {
            answers.send(send, &frame).await?;
            answers.one().await
        };
        match tokio::time::timeout(REPLY_LIMIT, exchange).await {
            Ok(Ok(CompanionReply::Accepted)) => Ok(()),
            Ok(Ok(reply @ CompanionReply::Refused { .. })) => accepted(reply).map(drop),
            Ok(_) | Err(_) => Err(rejected(CompanionRejection::ActionUnconfirmed)),
        }
    }
}

impl Link {
    async fn run(self: Arc<Self>, stopped: oneshot::Receiver<()>) {
        let mut bound = None;
        tokio::select! {
            () = self.drive(&mut bound) => {}
            _ = stopped => {}
        }
        if let Some(endpoint) = bound {
            endpoint.close().await;
        }
    }

    async fn drive(&self, bound: &mut Option<Endpoint>) {
        let mut retry = FIRST_RETRY;
        loop {
            let phase = match self.open(bound).await {
                Ok((endpoint, connection)) => {
                    retry = FIRST_RETRY;
                    self.hold(&endpoint, connection).await
                }
                Err(error) => Phase::after(&error, Phase::Offline),
            };
            let state = phase.state();
            self.phase.send_replace(phase);
            if state == ConnectionState::NotPaired {
                return;
            }
            if let Some(endpoint) = bound.as_ref() {
                endpoint.close().await;
            }
            tokio::select! {
                () = tokio::time::sleep(retry) => retry = LAST_RETRY.min(retry * 2),
                () = self.wake.notified() => {
                    retry = FIRST_RETRY;
                    self.phase.send_replace(Phase::Reconnecting);
                }
            }
        }
    }

    async fn open(&self, bound: &mut Option<Endpoint>) -> Result<(Endpoint, Connection)> {
        let endpoint = self.route.bind(&self.secret).await?;
        *bound = Some(endpoint.clone());
        let connection = self.route.dial(&endpoint).await?;
        let frame = encode(&CompanionRequest::Repositories)?;
        let admission =
            async { Answers::ask(&connection, &self.route.fingerprint, &frame).await?.one().await };
        let admitted = tokio::time::timeout(LOST_AFTER, admission)
            .await
            .map_err(|_| self.route.lost(TransportCause::TimedOut))??;
        accepted(admitted)?;
        Ok((endpoint, connection))
    }

    async fn hold(&self, endpoint: &Endpoint, connection: Connection) -> Phase {
        self.phase.send_replace(Phase::Connected(connection.clone()));
        loop {
            tokio::select! {
                _ = connection.closed() => {
                    let error = failure(&connection, &self.route.fingerprint);
                    return Phase::after(&error, Phase::Reconnecting);
                }
                () = self.wake.notified() => endpoint.network_change().await,
            }
        }
    }
}

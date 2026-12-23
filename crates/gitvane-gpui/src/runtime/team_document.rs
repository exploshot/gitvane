use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use git_engine::Converged;
use gitvane_core::space_presence::drive_presence;
use gitvane_core::team_document_endpoint::{
    PeerDocumentReplica, TeamDocumentFailure, bind_team_endpoint, local_key_vault,
    skipped_entry_text,
};
use providers::team_document_iroh::{DeviceId, TeamDocumentEndpoint, TeamDocumentReplica};
use shared_errors::{Error, Result, TeamDocumentRejection, TransportCause};
use store::{ReboundTeamDocuments, SqlStore};
use tokio::runtime::Handle;
use tokio::sync::Mutex;
use tokio::task::{JoinHandle, JoinSet};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::operational_settings::answer_pointer_question;
use workspace_runtime::presence::{
    PresenceContext, PresenceHost, PresenceState, programme_document,
};
use workspace_runtime::space_presence::{Followed, PlanPresence, PresentMember, SpacePresence};
use workspace_runtime::team_document_sync::{document_repository, peer_routes};
use workspace_runtime::team_identity::{
    RebindPlan, create_graph_document, local_device, rebind_documents, rebind_plan,
};

use super::{RepositoryRuntime, RuntimeFuture, run_on};

const TEAM_DOCUMENT_SYNC_INTERVAL: Duration = Duration::from_secs(15);
const TEAM_DOCUMENT_OPERATION: &str = "team_document";
const PRESENCE_NAME_HEX_CHARS: usize = 8;
const SERVE_ENDED: &str = "team document endpoint stopped serving";
const PRESENCE_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);
const PRESENCE_REFRESH: Duration = Duration::from_secs(1);
const PRESENCE_SETTLE: Duration = Duration::from_millis(33);
const SERVE_RESTART_BACKOFF: Duration = Duration::from_secs(5);

struct ServeState {
    task: Option<JoinHandle<Result<()>>>,
    retry_at: Option<Instant>,
    failure: Option<Error>,
}

struct ActiveReplica {
    current: Mutex<Option<ActiveDocument>>,
    changed: AtomicBool,
}

struct ActiveDocument {
    repository: PathBuf,
    document: String,
    replica: Arc<PeerDocumentReplica>,
    snapshot: Option<Vec<u8>>,
}

impl ActiveReplica {
    async fn retain(&self, document: Option<&str>) {
        let mut current = self.current.lock().await;
        if current.as_ref().is_some_and(|active| Some(active.document.as_str()) != document) {
            *current = None;
            self.changed.store(false, Ordering::SeqCst);
        }
    }
}

impl TeamDocumentReplica for ActiveReplica {
    async fn converge(
        &self,
        document: String,
        requester: DeviceId,
        remote: Option<Vec<u8>>,
    ) -> Result<Converged> {
        let replica = {
            let current = self.current.lock().await;
            let refused =
                || Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch };
            let active = current.as_ref().ok_or_else(refused)?;
            if active.document != document {
                return Err(refused());
            }
            Arc::clone(&active.replica)
        };
        let converged = replica.converge(document.clone(), requester, remote).await?;
        let mut current = self.current.lock().await;
        if let Some(active) = current.as_mut()
            && active.document == document
        {
            let previous = active.snapshot.replace(converged.snapshot.clone());
            if previous.is_some_and(|previous| previous != converged.snapshot) {
                self.changed.store(true, Ordering::SeqCst);
            }
        }
        Ok(converged)
    }

    async fn trusted_devices(&self) -> Result<Vec<String>> {
        match self.current.lock().await.as_ref() {
            Some(active) => active.replica.0.trusted_devices(),
            None => Ok(Vec::new()),
        }
    }
}

struct Session {
    endpoint: Arc<TeamDocumentEndpoint>,
    host: Arc<PresenceHost>,
    replica: Arc<ActiveReplica>,
    serving: Mutex<ServeState>,
    document: Mutex<Option<String>>,
}

#[derive(Default)]
pub struct PresenceTick {
    pub names: Vec<String>,
    pub pointer_unanswered: bool,
    pub serve_failure: Option<TeamDocumentFailure>,
    pub peer_failures: Vec<TeamDocumentFailure>,
}

#[derive(Default)]
pub struct SyncTick {
    pub changed: bool,
    pub failures: Vec<TeamDocumentFailure>,
    pub skipped: Vec<String>,
}

pub struct TeamDocumentRuntime {
    handle: Handle,
    store: Arc<SqlStore>,
    session: Mutex<Option<Arc<Session>>>,
    room: Arc<SpacePresence>,
}

impl TeamDocumentRuntime {
    pub fn new(handle: Handle, store: Arc<SqlStore>) -> Self {
        let room = SpacePresence::new(Arc::clone(&store), Arc::new(local_key_vault()));
        Self { handle, store, session: Mutex::new(None), room: Arc::new(room) }
    }

    fn spawn_serve(&self, session: &Session) -> JoinHandle<Result<()>> {
        let endpoint = Arc::clone(&session.endpoint);
        let replica = Arc::clone(&session.replica);
        let host = Arc::clone(&session.host);
        let presence = drive_presence(
            Arc::clone(&endpoint),
            Arc::clone(&host),
            Arc::clone(&self.room),
            Arc::clone(&self.store),
        );
        self.handle.spawn(async move {
            tokio::select! {
                served = endpoint.serve(replica, host) => served,
                () = presence => Ok(()),
            }
        })
    }

    async fn open(&self) -> Result<Session> {
        let key =
            run_blocking(TEAM_DOCUMENT_OPERATION, move || local_device(&local_key_vault())).await?;
        let trusted = Arc::clone(&self.store);
        let (endpoint, host) = bind_team_endpoint(
            &key,
            move || store::list_all_trusted_devices(&trusted),
            Some(Arc::clone(&self.room)),
            Arc::clone(&self.store),
            crate::managed::BUILD_ACCOUNT_RELAY_URL,
        )
        .await?;
        let session = Session {
            endpoint: Arc::new(endpoint),
            host,
            replica: Arc::new(ActiveReplica {
                current: Mutex::new(None),
                changed: AtomicBool::new(false),
            }),
            serving: Mutex::new(ServeState { task: None, retry_at: None, failure: None }),
            document: Mutex::new(None),
        };
        session.serving.lock().await.task = Some(self.spawn_serve(&session));
        Ok(session)
    }

    async fn session(&self) -> Result<Arc<Session>> {
        let mut slot = self.session.lock().await;
        if let Some(session) = slot.as_ref() {
            return Ok(Arc::clone(session));
        }
        let session = Arc::new(self.open().await?);
        *slot = Some(Arc::clone(&session));
        Ok(session)
    }

    pub(super) async fn endpoint(&self) -> Result<(Arc<TeamDocumentEndpoint>, DeviceId)> {
        let session = self.session().await?;
        Ok((Arc::clone(&session.endpoint), session.host.hub().own()))
    }

    pub(super) async fn opened(&self) -> Option<Arc<TeamDocumentEndpoint>> {
        self.session.lock().await.as_ref().map(|session| Arc::clone(&session.endpoint))
    }

    pub(super) async fn close(&self) {
        let Some(session) = self.session.lock().await.take() else {
            return;
        };
        let mut serving = session.serving.lock().await;
        serving.retry_at = None;
        if let Some(task) = serving.task.take() {
            task.abort();
        }
        session.endpoint.close().await;
    }

    async fn supervise_serve(&self, session: &Session) -> Option<TeamDocumentFailure> {
        let mut serving = session.serving.lock().await;
        if serving.task.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(ended) = serving.task.take()
        {
            let failure = match ended.await {
                Ok(Ok(())) => Error::Ipc { detail: SERVE_ENDED.to_owned() },
                Ok(Err(error)) => error,
                Err(error) => Error::Ipc { detail: error.to_string() },
            };
            serving.failure = Some(failure);
            serving.retry_at = Some(Instant::now() + SERVE_RESTART_BACKOFF);
        }
        if serving.task.is_none() && serving.retry_at.is_some_and(|at| Instant::now() >= at) {
            serving.task = Some(self.spawn_serve(session));
            serving.retry_at = None;
            serving.failure = None;
        }
        serving.failure.clone().map(Into::into)
    }

    async fn switch_document(&self, session: &Session, next: Option<&str>) -> Result<()> {
        let mut current = session.document.lock().await;
        if current.as_deref() != next {
            if let Some(previous) = current.take() {
                session.host.hub().leave(&previous)?;
            }
            *current = next.map(str::to_owned);
        }
        Ok(())
    }

    async fn has_no_counterpart(&self) -> Result<bool> {
        Ok(self.store.list_provider_accounts().await?.is_empty()
            && store::list_spaces(&self.store)?.is_empty())
    }

    async fn exchange(
        &self,
        programme: Option<String>,
        shown: Option<String>,
    ) -> Result<PresenceTick> {
        if self.has_no_counterpart().await? {
            return Ok(PresenceTick::default());
        }
        let (room, asked) = (Arc::clone(&self.room), shown.clone());
        let followed =
            run_blocking(TEAM_DOCUMENT_OPERATION, move || room.follow(asked.as_deref())).await?;
        let shown = shown.filter(|_| followed == Followed::Joined);
        let pointer_unanswered = followed == Followed::Unanswered;
        let opened = self.session.lock().await.clone();
        let session = match (opened, programme.as_ref().or(shown.as_ref())) {
            (Some(session), _) => session,
            (None, Some(_)) => self.session().await?,
            (None, None) => {
                return Ok(PresenceTick { pointer_unanswered, ..PresenceTick::default() });
            }
        };
        let serve_failure = self.supervise_serve(&session).await;
        let serve_failure = match serve_failure {
            Some(failure) => Some(failure),
            None => self.room.failure()?.map(Into::into),
        };
        let document = programme.as_deref().map(programme_document);
        session.replica.retain(document.as_deref()).await;
        if document.is_none() {
            session.endpoint.drain_exchange_failures().await;
        }
        self.switch_document(&session, document.as_deref()).await?;
        let (Some(programme), Some(document)) = (programme, document) else {
            return Ok(PresenceTick {
                pointer_unanswered,
                serve_failure,
                ..PresenceTick::default()
            });
        };
        let hub = session.host.hub();
        let own = hub.own();
        let display_name = own.to_hex().chars().take(PRESENCE_NAME_HEX_CHARS).collect();
        hub.set_local(
            &document,
            PresenceState { display_name, context: PresenceContext::Programme(programme) },
        )?;
        let mut exchanges = JoinSet::new();
        let trusted = store::list_all_trusted_devices(&self.store)?;
        for (peer, addresses) in peer_routes(&self.store, trusted, own)? {
            let endpoint = Arc::clone(&session.endpoint);
            let host = Arc::clone(&session.host);
            let document = document.clone();
            exchanges.spawn(async move {
                let result = tokio::time::timeout(
                    PRESENCE_EXCHANGE_TIMEOUT,
                    endpoint.exchange_presence(&*host, &document, &peer, &addresses),
                )
                .await
                .map_err(|_| Error::Transport {
                    host: peer.to_hex(),
                    username: None,
                    cause: TransportCause::TimedOut,
                })
                .and_then(std::convert::identity);
                result.map_err(|error| TeamDocumentFailure { peer: Some(peer), error })
            });
        }
        let mut peer_failures = Vec::new();
        while let Some(finished) = exchanges.join_next().await {
            match finished {
                Ok(Ok(())) => {}
                Ok(Err(failure)) => peer_failures.push(failure),
                Err(error) => peer_failures.push(Error::Ipc { detail: error.to_string() }.into()),
            }
        }
        let names =
            hub.members(&document)?.into_iter().map(|member| member.state.display_name).collect();
        Ok(PresenceTick { names, pointer_unanswered, serve_failure, peer_failures })
    }

    pub fn tick(
        self: &Arc<Self>,
        programme: Option<String>,
        shown: Option<String>,
    ) -> RuntimeFuture<PresenceTick> {
        let runtime = Arc::clone(self);
        run_on(&self.handle, async move { runtime.exchange(programme, shown).await })
    }

    pub fn answer_pointer(&self, show: bool) -> RuntimeFuture<()> {
        let store = Arc::clone(&self.store);
        run_on(
            &self.handle,
            run_blocking(TEAM_DOCUMENT_OPERATION, move || {
                answer_pointer_question(&store, show).map(drop)
            }),
        )
    }

    pub fn show(&self, shown: PlanPresence) -> Result<()> {
        self.room.show(shown)
    }

    pub fn typed(&self, plan: Option<&str>) -> Result<()> {
        self.room.typed(plan)
    }

    pub fn present_members(&self, occupied: bool) -> RuntimeFuture<Vec<PresentMember>> {
        let room = Arc::clone(&self.room);
        run_on(&self.handle, async move {
            tokio::select! {
                () = room.heard() => tokio::time::sleep(PRESENCE_SETTLE).await,
                () = tokio::time::sleep(PRESENCE_REFRESH), if occupied => {}
            }
            room.present()
        })
    }

    async fn activate_replica(
        &self,
        session: &Session,
        dashboard: Arc<DashboardSession>,
        repository: PathBuf,
        document: String,
    ) -> Result<()> {
        let mut current = session.replica.current.lock().await;
        if let Some(active) = current.as_mut()
            && active.repository == repository
        {
            if active.document != document {
                let replica = &active.replica.0;
                replica.converge(document.clone(), replica.key().device_id(), None).await?;
                active.document = document;
                active.snapshot = None;
            }
            return Ok(());
        }
        let opening = repository.clone();
        let replica = run_blocking(TEAM_DOCUMENT_OPERATION, move || {
            dashboard.peer_document_replica(&opening, &local_key_vault())
        })
        .await?;
        replica.converge(document.clone(), replica.key().device_id(), None).await?;
        *current = Some(ActiveDocument {
            repository,
            document,
            replica: Arc::new(PeerDocumentReplica(replica)),
            snapshot: None,
        });
        Ok(())
    }

    async fn synchronise(
        &self,
        programme: String,
        repository: PathBuf,
        dashboard: Arc<DashboardSession>,
    ) -> Result<SyncTick> {
        if self.has_no_counterpart().await? {
            return Ok(SyncTick::default());
        }
        let session = self.session().await?;
        let document = programme_document(&programme);
        let (store, scope) = (Arc::clone(&self.store), dashboard.repository_scope());
        let name = document.clone();
        let repository = run_blocking(TEAM_DOCUMENT_OPERATION, move || {
            document_repository(&store, &scope, &name, repository)
        })
        .await?;
        self.activate_replica(&session, dashboard, repository, document.clone()).await?;
        let routes = match session.replica.current.lock().await.as_ref() {
            Some(active) => active.replica.0.peer_routes()?,
            None => Vec::new(),
        };
        let outcomes =
            session.endpoint.sync_peers(session.replica.as_ref(), &document, &routes).await;
        let mut tick = SyncTick::default();
        for outcome in outcomes {
            match outcome.result {
                Ok(skipped) => {
                    for entry in skipped.iter().map(skipped_entry_text) {
                        if !tick.skipped.contains(&entry) {
                            tick.skipped.push(entry);
                        }
                    }
                }
                Err(Error::TeamDocument { reason: TeamDocumentRejection::DocumentMismatch }) => {}
                Err(error) => {
                    tick.failures.push(TeamDocumentFailure { peer: Some(outcome.peer), error })
                }
            }
        }
        tick.changed = session.replica.changed.swap(false, Ordering::SeqCst);
        tick.failures
            .extend(session.endpoint.drain_exchange_failures().await.into_iter().map(Into::into));
        Ok(tick)
    }

    pub fn wait_for_sync(&self) -> RuntimeFuture<()> {
        let wake = self.store.multiplan_changes();
        run_on(&self.handle, async move {
            tokio::select! {
                _ = wake.notified() => {},
                _ = tokio::time::sleep(TEAM_DOCUMENT_SYNC_INTERVAL) => {},
            }
            Ok(())
        })
    }

    pub fn sync(
        self: &Arc<Self>,
        programme: String,
        repository: PathBuf,
        dashboard: Arc<DashboardSession>,
    ) -> RuntimeFuture<SyncTick> {
        let runtime = Arc::clone(self);
        run_on(
            &self.handle,
            async move { runtime.synchronise(programme, repository, dashboard).await },
        )
    }
}

impl RepositoryRuntime {
    pub fn create_team_document(&self, path: PathBuf, document: String) -> RuntimeFuture<()> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            run_blocking(TEAM_DOCUMENT_OPERATION, move || {
                let admission = session.repository_scope().admit(&path)?;
                create_graph_document(&session.store(), &local_key_vault(), &admission, &document)
                    .map(drop)
            })
            .await
        })
    }

    pub fn team_document_rebind_plan(
        &self,
        path: PathBuf,
        document: String,
    ) -> RuntimeFuture<Option<RebindPlan>> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            run_blocking(TEAM_DOCUMENT_OPERATION, move || {
                let admission = session.repository_scope().admit(&path)?;
                rebind_plan(&session.store(), &admission, &document)
            })
            .await
        })
    }

    pub fn rebind_team_documents(
        &self,
        path: PathBuf,
        confirmed: RebindPlan,
    ) -> RuntimeFuture<ReboundTeamDocuments> {
        let session = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            run_blocking(TEAM_DOCUMENT_OPERATION, move || {
                let admission = session.repository_scope().admit(&path)?;
                rebind_documents(&session.store(), &admission, &confirmed)
            })
            .await
        })
    }
}

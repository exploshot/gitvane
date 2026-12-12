use std::sync::Arc;
use std::time::{Duration, Instant};

use providers::device_key_vault::KeychainKeyVault;
use providers::team_document_iroh::TeamDocumentEndpoint;
use shared_errors::{Error, Result, TransportCause};
use store::SqlStore;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, OnceCell};
use tokio::task::{JoinHandle, JoinSet};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::presence::{
    PresenceContext, PresenceHost, PresenceState, programme_document,
};
use workspace_runtime::team_document_sync::peer_routes;
use workspace_runtime::team_identity::{LOCAL_DEVICE_ACCOUNT, local_device_key};

use super::{RuntimeFuture, run_on};

const PRESENCE_OPERATION: &str = "team_presence";
const PRESENCE_NAME_HEX_CHARS: usize = 8;
const SERVE_ENDED: &str = "team presence endpoint stopped serving";
const PRESENCE_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(5);
const SERVE_RESTART_BACKOFF: Duration = Duration::from_secs(5);

struct ServeState {
    task: Option<JoinHandle<Result<()>>>,
    retry_at: Option<Instant>,
    failure: Option<String>,
}

struct Session {
    endpoint: Arc<TeamDocumentEndpoint>,
    host: Arc<PresenceHost>,
    serving: Mutex<ServeState>,
    document: Mutex<Option<String>>,
}

#[derive(Default)]
pub struct PresenceTick {
    pub names: Vec<String>,
    pub serve_failure: Option<String>,
    pub peer_failures: Vec<String>,
}

pub struct PresenceRuntime {
    handle: Handle,
    store: Arc<SqlStore>,
    session: OnceCell<Session>,
}

impl PresenceRuntime {
    pub fn new(handle: Handle, store: Arc<SqlStore>) -> Self {
        Self { handle, store, session: OnceCell::new() }
    }

    fn spawn_serve(
        &self,
        endpoint: &Arc<TeamDocumentEndpoint>,
        host: &Arc<PresenceHost>,
    ) -> JoinHandle<Result<()>> {
        let endpoint = Arc::clone(endpoint);
        let host = Arc::clone(host);
        self.handle.spawn(async move { endpoint.serve_presence(host).await })
    }

    async fn open(&self) -> Result<Session> {
        let keyed = Arc::clone(&self.store);
        let key = run_blocking(PRESENCE_OPERATION, move || {
            local_device_key(&keyed, &KeychainKeyVault::new(LOCAL_DEVICE_ACCOUNT))
        })
        .await?;
        let endpoint = Arc::new(TeamDocumentEndpoint::bind_presence(&key, None).await?);
        let trusted = Arc::clone(&self.store);
        let host = Arc::new(PresenceHost::new(key.device_id(), move || {
            store::list_trusted_devices(&trusted)
        }));
        let task = self.spawn_serve(&endpoint, &host);
        Ok(Session {
            endpoint,
            host,
            serving: Mutex::new(ServeState { task: Some(task), retry_at: None, failure: None }),
            document: Mutex::new(None),
        })
    }

    async fn supervise_serve(&self, session: &Session) -> Option<String> {
        let mut serving = session.serving.lock().await;
        if serving.task.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(ended) = serving.task.take()
        {
            let failure = match ended.await {
                Ok(Ok(())) => SERVE_ENDED.to_owned(),
                Ok(Err(error)) => error.to_string(),
                Err(error) => error.to_string(),
            };
            serving.failure = Some(failure);
            serving.retry_at = Some(Instant::now() + SERVE_RESTART_BACKOFF);
        }
        if serving.task.is_none() && serving.retry_at.is_some_and(|at| Instant::now() >= at) {
            serving.task = Some(self.spawn_serve(&session.endpoint, &session.host));
            serving.retry_at = None;
            serving.failure = None;
        }
        serving.failure.clone()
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

    async fn exchange(&self, programme: Option<String>) -> Result<PresenceTick> {
        let session = match (self.session.get(), &programme) {
            (Some(session), _) => session,
            (None, Some(_)) => self.session.get_or_try_init(|| self.open()).await?,
            (None, None) => return Ok(PresenceTick::default()),
        };
        let serve_failure = self.supervise_serve(session).await;
        let document = programme.as_deref().map(programme_document);
        self.switch_document(session, document.as_deref()).await?;
        let (Some(programme), Some(document)) = (programme, document) else {
            return Ok(PresenceTick { serve_failure, ..PresenceTick::default() });
        };
        let hub = session.host.hub();
        let own = hub.own();
        let display_name = own.to_hex().chars().take(PRESENCE_NAME_HEX_CHARS).collect();
        hub.set_local(
            &document,
            PresenceState { display_name, context: PresenceContext::Programme(programme) },
        )?;
        let mut exchanges = JoinSet::new();
        for (peer, addresses) in peer_routes(&self.store, own)? {
            let endpoint = Arc::clone(&session.endpoint);
            let host = Arc::clone(&session.host);
            let document = document.clone();
            exchanges.spawn(async move {
                tokio::time::timeout(
                    PRESENCE_EXCHANGE_TIMEOUT,
                    endpoint.exchange_presence(&*host, &document, &peer, &addresses),
                )
                .await
                .map_err(|_| Error::Transport {
                    host: peer.to_hex(),
                    username: None,
                    cause: TransportCause::TimedOut,
                })?
            });
        }
        let mut peer_failures = Vec::new();
        while let Some(finished) = exchanges.join_next().await {
            match finished {
                Ok(Ok(())) => {}
                Ok(Err(error)) => peer_failures.push(error.to_string()),
                Err(error) => peer_failures.push(error.to_string()),
            }
        }
        let names =
            hub.members(&document)?.into_iter().map(|member| member.state.display_name).collect();
        Ok(PresenceTick { names, serve_failure, peer_failures })
    }

    pub fn tick(self: &Arc<Self>, programme: Option<String>) -> RuntimeFuture<PresenceTick> {
        let runtime = Arc::clone(self);
        run_on(&self.handle, async move { runtime.exchange(programme).await })
    }
}

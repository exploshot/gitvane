use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use providers_remote::{Cancellation, RemoteClient};
use shared_errors::{Error, Result};
use shared_types::remote_events::RepositoryInvalidation;
use shared_types::remote_protocol::{RemoteGrantId, RpcResponse};
use shared_types::{parse_repository_endpoint, RepositoryEndpoint};
use tokio::task::JoinHandle;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const MAX_CONNECTIONS: usize = 16;
const MAX_ENDPOINTS: usize = 1024;
const REMOTE_PREFIX: &str = "remote://";

type Client = RemoteClient<RepositoryOperation, RepositoryResult>;
type EmitInvalidation = Arc<dyn Fn(RepositoryInvalidation) -> Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct RemoteRepository {
    pub endpoint: String,
    pub label: String,
}

struct Session {
    client: Arc<Client>,
    active: AtomicBool,
    stop: Cancellation,
    worker: Mutex<Option<JoinHandle<Result<()>>>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.request();
    }
}

#[derive(Clone)]
struct Binding {
    session: Arc<Session>,
    grant: RemoteGrantId,
}

#[derive(Default)]
struct Connections {
    sessions: HashMap<String, Arc<Session>>,
    endpoints: HashMap<String, Binding>,
    closed: bool,
}

#[derive(Default)]
pub struct RemoteConnections {
    state: Mutex<Connections>,
}

pub fn remote_connections() -> &'static RemoteConnections {
    static CONNECTIONS: OnceLock<RemoteConnections> = OnceLock::new();
    CONNECTIONS.get_or_init(RemoteConnections::default)
}

impl RemoteConnections {
    pub fn register(
        &self,
        mut client: Client,
        emit: impl Fn(RepositoryInvalidation) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Vec<RemoteRepository>> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| refused("remote registration requires an active runtime"))?;
        let catalog = client.repository_grants().clone();
        catalog.validate()?;
        if catalog.session_id != client.welcome().session_id
            || catalog.incarnation != client.welcome().incarnation
        {
            return Err(refused("remote catalog session mismatch"));
        }
        let mut invalidations = client
            .take_invalidations()
            .ok_or_else(|| refused("remote invalidations already claimed"))?;
        let key = format!(
            "{}-{}-{}",
            catalog.session_id.as_str().len(),
            catalog.session_id.as_str(),
            catalog.incarnation.as_str()
        );
        let mut state = lock(&self.state)?;
        if state.closed
            || state.sessions.len() >= MAX_CONNECTIONS
            || state.endpoints.len() + catalog.repositories.len() > MAX_ENDPOINTS
        {
            return Err(refused("remote connection registry is closed or full"));
        }
        if state.sessions.contains_key(&key) {
            return Err(refused("remote session is already registered"));
        }
        let session = Arc::new(Session {
            client: Arc::new(client),
            active: AtomicBool::new(true),
            stop: Cancellation::default(),
            worker: Mutex::new(None),
        });
        let mut repositories = Vec::with_capacity(catalog.repositories.len());
        for repository in catalog.repositories {
            let endpoint = format!("{REMOTE_PREFIX}{key}/{}", repository.grant_id.as_str());
            parse_repository_endpoint(&endpoint)?;
            state.endpoints.insert(
                endpoint.clone(),
                Binding { session: Arc::clone(&session), grant: repository.grant_id },
            );
            repositories
                .push(RemoteRepository { endpoint, label: repository.label.as_str().to_owned() });
        }
        let stop = session.stop.clone();
        let weak = Arc::downgrade(&session);
        let client = Arc::clone(&session.client);
        let emit: EmitInvalidation = Arc::new(emit);
        let worker = runtime.spawn(async move {
            let result = async {
                loop {
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => return Ok(()),
                        event = invalidations.next() => emit(event?)?,
                    }
                }
            }
            .await;
            if let Some(session) = weak.upgrade() {
                session.active.store(false, Ordering::Release);
            }
            let close = client.close().await;
            result.and(close)
        });
        *lock(&session.worker)? = Some(worker);
        state.sessions.insert(key, session);
        Ok(repositories)
    }

    pub async fn request(
        &self,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> Result<RpcResponse<RepositoryResult>> {
        match parse_repository_endpoint(endpoint)? {
            RepositoryEndpoint::Remote { .. } => {}
            RepositoryEndpoint::Local { .. } => {
                return Err(refused("local endpoint cannot use remote routing"))
            }
        }
        let binding = {
            let state = lock(&self.state)?;
            if state.closed {
                return Err(refused("remote registry is closed"));
            }
            state
                .endpoints
                .get(endpoint)
                .cloned()
                .ok_or_else(|| refused("remote endpoint is not registered"))?
        };
        if !binding.session.active.load(Ordering::Acquire) {
            return Err(refused("remote session ended; reconnect explicitly"));
        }
        let response = binding.session.client.request(binding.grant, operation.clone()).await?;
        if let RpcResponse::Success(success) = &response {
            if !success.result.matches(&operation) {
                return Err(refused("remote result operation mismatch"));
            }
        }
        Ok(response)
    }

    pub async fn shutdown(&self) -> Result<()> {
        let sessions = {
            let mut state = lock(&self.state)?;
            state.closed = true;
            state.endpoints.clear();
            std::mem::take(&mut state.sessions)
        };
        for session in sessions.values() {
            session.active.store(false, Ordering::Release);
            session.stop.request();
        }
        let mut failure = None;
        for session in sessions.into_values() {
            let worker = lock(&session.worker)?.take();
            if let Some(worker) = worker {
                let result = worker
                    .await
                    .map_err(|_| refused("remote event worker did not complete"))
                    .and_then(|result| result);
                if failure.is_none() {
                    failure = result.err();
                }
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    mutex.lock().map_err(|_| refused("remote connection state lock poisoned"))
}

fn refused(reason: &'static str) -> Error {
    Error::RemoteTransport { reason }
}

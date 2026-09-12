use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use providers_remote::{
    Cancellation, ClientCloneProgress, ClientInvalidations, OwnedRemoteDaemon, RemoteClient,
    SshDirectoryConfig, SshHostSpecsConfig, SshTunnel, REMOTE_DIRECTORY_LISTING_LIMIT,
    REMOTE_HOST_SPECS_PROBE_LIMIT,
};
use shared_errors::{
    Error, RemoteConnectError as ConnectError, RemoteConnectPhase, SshConfigError,
    SshDirectoryError, SshHostSpecsError,
};
use shared_types::remote_clone::{
    CloneCancelOutcome, CloneProgressFrame, CloneStartOutcome, RemoteCloneRequest,
    REMOTE_CLONE_PROGRESS_EVENT,
};
use shared_types::remote_connect::{
    RemoteConnectFailure, RemoteConnectIntent, RemoteConnectionCatalog, RemoteDirectoryListing,
    RemoteDirectoryRequest, RemoteDisconnectReason, RemoteRepositoryEvent, SshConfigHosts,
    REMOTE_REPOSITORY_EVENT,
};
use shared_types::remote_host_specs::{RemoteHostSpecs, RemoteHostSpecsRequest};
use shared_types::remote_protocol::{
    ProtocolText, RemoteCloneJobId, RemoteGrantId, RpcErrorResponse, RpcResponse,
};
use shared_types::{parse_repository_endpoint, RepositoryEndpoint};
use tauri::{Emitter, State};
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio::task::JoinHandle;
use workspace_runtime::clone_operation::{CloneOperation, CloneResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

use crate::error::{IpcError, IpcErrorCode};

const MAX_CONNECTIONS: usize = 16;
const CLIENT_GRACE: Duration = Duration::from_secs(5);
type ConnectResult<T> = std::result::Result<T, ConnectError>;
type Client = RemoteClient<RepositoryOperation, RepositoryResult>;
type Emit = Arc<dyn Fn(RemoteRepositoryEvent) -> ConnectResult<()> + Send + Sync>;
type EmitCloneProgress = Arc<dyn Fn(CloneProgressFrame) -> ConnectResult<()> + Send + Sync>;
#[cfg(not(test))]
type DaemonOwner = OwnedRemoteDaemon;
#[cfg(test)]
type DaemonOwner = tests::DaemonOwner;

#[derive(Clone)]
pub struct RemoteWindow {
    identity: Arc<()>,
    closed: Arc<AtomicBool>,
    emit: Emit,
    emit_clone_progress: EmitCloneProgress,
}
impl RemoteWindow {
    pub fn new(window: tauri::Window) -> Self {
        let progress_window = window.clone();
        Self {
            identity: Arc::new(()),
            closed: Arc::new(AtomicBool::new(false)),
            emit: Arc::new(move |event| {
                window.emit(REMOTE_REPOSITORY_EVENT, event).map_err(|source| ConnectError::Io {
                    phase: RemoteConnectPhase::Shutdown,
                    operation: "emit_remote_repository_event",
                    source: std::io::Error::other(source),
                })
            }),
            emit_clone_progress: Arc::new(move |frame| {
                progress_window.emit(REMOTE_CLONE_PROGRESS_EVENT, frame).map_err(|source| {
                    ConnectError::Io {
                        phase: RemoteConnectPhase::Shutdown,
                        operation: "emit_remote_clone_progress_event",
                        source: std::io::Error::other(source),
                    }
                })
            }),
        }
    }
}

pub struct OwnedConnection {
    pub client: Client,
    pub tunnel: SshTunnel,
    pub daemon: OwnedRemoteDaemon,
}
struct Session {
    client: Arc<Client>,
    catalog: RemoteConnectionCatalog,
    owner: RemoteWindow,
    active: AtomicBool,
    published: AtomicBool,
    alive: AtomicBool,
    stop: Cancellation,
    activation: Notify,
    worker: AsyncMutex<Option<JoinHandle<ConnectResult<()>>>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.request();
    }
}
impl Session {
    fn request_stop(&self) {
        self.active.store(false, Ordering::Release);
        self.stop.request();
    }
    async fn observe(&self) -> ConnectResult<()> {
        let mut retained = self.worker.lock().await;
        let worker = retained.as_mut().ok_or_else(|| refused("remote cleanup already observed"))?;
        let result = worker.await;
        *retained = None;
        result.map_err(|_| ConnectError::SupervisorStopped)?
    }
}
#[derive(Clone)]
struct Binding {
    session: Arc<Session>,
    grant: RemoteGrantId,
}
#[derive(Default)]
struct Connections {
    sessions: HashMap<(String, String), Arc<Session>>,
    endpoints: HashMap<String, Binding>,
    closed: bool,
}
#[derive(Default)]
pub struct RemoteConnections {
    state: Arc<Mutex<Connections>>,
    observer: AsyncMutex<Option<JoinHandle<ConnectResult<()>>>>,
}

pub struct RemotePublication {
    state: Weak<Mutex<Connections>>,
    session: Arc<Session>,
    committed: bool,
}
impl RemotePublication {
    pub fn commit(mut self) -> ConnectResult<RemoteConnectionCatalog> {
        let state = self.state.upgrade().ok_or(ConnectError::SupervisorStopped)?;
        let state = lock(&state)?;
        let key = session_key(&self.session.catalog);
        let current =
            state.sessions.get(&key).ok_or_else(|| refused("remote candidate retired"))?;
        if state.closed
            || self.session.owner.closed.load(Ordering::Acquire)
            || !Arc::ptr_eq(current, &self.session)
            || !self.session.alive.load(Ordering::Acquire)
            || self.session.stop.requested()
        {
            return Err(refused("remote candidate retired"));
        }
        self.session.published.store(true, Ordering::Release);
        self.session.active.store(true, Ordering::Release);
        self.session.activation.notify_one();
        self.committed = true;
        Ok(self.session.catalog.clone())
    }
}
impl Drop for RemotePublication {
    fn drop(&mut self) {
        if !self.committed {
            self.session.request_stop();
        }
    }
}

impl RemoteConnections {
    pub async fn prepare(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        owned: OwnedConnection,
    ) -> ConnectResult<RemotePublication> {
        let OwnedConnection { client, tunnel, daemon } = owned;
        #[cfg(test)]
        let daemon = DaemonOwner::Prepared(daemon);
        self.prepare_owned(runtime, owner, client, tunnel, daemon).await
    }

    async fn prepare_owned(
        &self,
        runtime: &Handle,
        owner: &RemoteWindow,
        mut client: Client,
        tunnel: SshTunnel,
        daemon: DaemonOwner,
    ) -> ConnectResult<RemotePublication> {
        let catalog = ProtocolText::try_from(daemon.expected_version().to_owned())
            .map_err(ConnectError::Protocol)
            .and_then(|version| {
                RemoteConnectionCatalog::from_authenticated(
                    client.welcome(),
                    client.repository_grants(),
                    &version,
                )
            });
        let invalidations = client.take_invalidations();
        let progress = client.take_clone_progress();
        let client = Arc::new(client);
        let (catalog, invalidations, progress) = match (catalog, invalidations, progress) {
            (Ok(catalog), Some(invalidations), Some(progress)) => {
                (catalog, invalidations, progress)
            }
            (catalog, _, _) => {
                let primary = match catalog {
                    Err(error) => error,
                    Ok(_) => ConnectError::InvalidCatalog,
                };
                return runtime
                    .spawn(async move { cleanup(client, tunnel, daemon, Err(primary)).await })
                    .await
                    .map_err(|_| ConnectError::SupervisorStopped)?
                    .and_then(|()| Err(ConnectError::InvalidCatalog));
            }
        };
        let session = Arc::new(Session {
            client,
            catalog,
            owner: owner.clone(),
            active: AtomicBool::new(false),
            published: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            stop: Cancellation::default(),
            activation: Notify::new(),
            worker: AsyncMutex::new(None),
        });
        let worker_session = Arc::clone(&session);
        let state = Arc::downgrade(&self.state);
        let worker = runtime.spawn(async move {
            supervise(state, worker_session, invalidations, progress, tunnel, daemon).await
        });
        let mut guard = RemotePublication {
            state: Arc::downgrade(&self.state),
            session: Arc::clone(&session),
            committed: false,
        };
        *session.worker.lock().await = Some(worker);
        let inserted = self.reap_finished().await.and_then(|()| {
            let mut state = lock(&self.state)?;
            if state.closed
                || session.owner.closed.load(Ordering::Acquire)
                || state.sessions.len() >= MAX_CONNECTIONS
                || !session.alive.load(Ordering::Acquire)
            {
                return Err(refused("remote registry closed or full"));
            }
            let key = session_key(&session.catalog);
            if state.sessions.contains_key(&key)
                || session
                    .catalog
                    .repositories()
                    .iter()
                    .any(|binding| state.endpoints.contains_key(binding.endpoint()))
            {
                return Err(refused("remote session already registered"));
            }
            for repository in session.catalog.repositories() {
                state.endpoints.insert(
                    repository.endpoint().to_owned(),
                    Binding { session: Arc::clone(&session), grant: repository.grant_id().clone() },
                );
            }
            state.sessions.insert(key, Arc::clone(&session));
            Ok(())
        });
        if let Err(primary) = inserted {
            guard.session.request_stop();
            let worker = runtime.spawn(async move { merge(Err(primary), session.observe().await) });
            guard.committed = true;
            return worker
                .await
                .map_err(|_| ConnectError::SupervisorStopped)?
                .and_then(|()| Err(ConnectError::SupervisorStopped));
        }
        Ok(guard)
    }

    pub async fn request(
        &self,
        owner: &RemoteWindow,
        endpoint: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        if !matches!(parse_repository_endpoint(endpoint)?, RepositoryEndpoint::Remote { .. }) {
            return Err(transport("local endpoint cannot use remote routing"));
        }
        let binding = {
            let state = self.state.lock().map_err(|_| transport("remote state unavailable"))?;
            if state.closed || owner.closed.load(Ordering::Acquire) {
                return Err(transport("remote registry closed"));
            }
            let binding = state
                .endpoints
                .get(endpoint)
                .ok_or_else(|| transport("remote endpoint not registered"))?;
            if !Arc::ptr_eq(&owner.identity, &binding.session.owner.identity) {
                return Err(transport("remote endpoint belongs to another window"));
            }
            if !binding.session.active.load(Ordering::Acquire) {
                return Err(transport("remote session retired"));
            }
            binding.clone()
        };
        let response = binding.session.client.request(binding.grant, operation.clone()).await?;
        if let RpcResponse::Success(success) = &response {
            if !success.result.matches(&operation) {
                return Err(transport("remote result mismatch"));
            }
        }
        Ok(response)
    }

    pub async fn request_host(
        &self,
        owner: &RemoteWindow,
        session_id: &str,
        incarnation: &str,
        operation: RepositoryOperation,
    ) -> shared_errors::Result<RpcResponse<RepositoryResult>> {
        let session = {
            let state = self.state.lock().map_err(|_| transport("remote state unavailable"))?;
            if state.closed || owner.closed.load(Ordering::Acquire) {
                return Err(transport("remote registry closed"));
            }
            let key = (session_id.to_owned(), incarnation.to_owned());
            let session = state
                .sessions
                .get(&key)
                .ok_or_else(|| transport("remote connection not registered"))?;
            if !Arc::ptr_eq(&owner.identity, &session.owner.identity) {
                return Err(transport("remote connection belongs to another window"));
            }
            if !session.active.load(Ordering::Acquire) {
                return Err(transport("remote session retired"));
            }
            Arc::clone(session)
        };
        let grant = session.client.host_grant().clone();
        let response = session.client.request(grant, operation.clone()).await?;
        if let RpcResponse::Success(success) = &response {
            if !success.result.matches(&operation) {
                return Err(transport("remote result mismatch"));
            }
        }
        Ok(response)
    }

    async fn reap_finished(&self) -> ConnectResult<()> {
        let sessions: Vec<_> = lock(&self.state)?
            .sessions
            .values()
            .filter(|session| !session.alive.load(Ordering::Acquire))
            .cloned()
            .collect();
        self.observe_sessions(sessions).await
    }

    async fn observe_sessions(&self, sessions: Vec<Arc<Session>>) -> ConnectResult<()> {
        let mut retained = self.observer.lock().await;
        if let Some(worker) = retained.as_mut() {
            let result = worker.await;
            *retained = None;
            result.map_err(|_| ConnectError::SupervisorStopped)??;
        }
        let sessions = {
            let state = lock(&self.state)?;
            sessions
                .into_iter()
                .filter(|session| {
                    state.sessions.values().any(|current| Arc::ptr_eq(current, session))
                })
                .collect::<Vec<_>>()
        };
        if sessions.is_empty() {
            return Ok(());
        }
        let state = Arc::downgrade(&self.state);
        let worker =
            retained.insert(tokio::spawn(async move { observe_all(state, sessions).await }));
        let result = worker.await;
        *retained = None;
        result.map_err(|_| ConnectError::SupervisorStopped)?
    }

    pub async fn shutdown(&self) -> ConnectResult<()> {
        self.stop_sessions(None).await
    }
    pub async fn close_window(&self, owner: &RemoteWindow) -> ConnectResult<()> {
        owner.closed.store(true, Ordering::Release);
        self.stop_sessions(Some(owner)).await
    }
    async fn stop_sessions(&self, owner: Option<&RemoteWindow>) -> ConnectResult<()> {
        let sessions = {
            let mut state = lock(&self.state)?;
            if owner.is_none() {
                state.closed = true;
            }
            let sessions: Vec<_> = state
                .sessions
                .values()
                .filter(|session| {
                    owner.is_none_or(|owner| Arc::ptr_eq(&owner.identity, &session.owner.identity))
                })
                .cloned()
                .collect();
            for session in &sessions {
                session.request_stop();
            }
            state.endpoints.retain(|_, binding| {
                !sessions.iter().any(|session| Arc::ptr_eq(session, &binding.session))
            });
            sessions
        };
        self.observe_sessions(sessions).await
    }
}

async fn observe_all(
    state: Weak<Mutex<Connections>>,
    sessions: Vec<Arc<Session>>,
) -> ConnectResult<()> {
    let mut outcome = Ok(());
    for session in sessions {
        outcome = merge(outcome, session.observe().await);
        let removed = match state.upgrade() {
            Some(state) => lock(&state).map(|mut state| {
                state.endpoints.retain(|_, binding| !Arc::ptr_eq(&binding.session, &session));
                state.sessions.retain(|_, current| !Arc::ptr_eq(current, &session));
            }),
            None => Ok(()),
        };
        outcome = merge(outcome, removed);
    }
    outcome
}

enum LockPoison {
    Propagate,
    Recover,
}

fn retire_session(
    state: &Weak<Mutex<Connections>>,
    session: &Arc<Session>,
    poison: LockPoison,
) -> ConnectResult<()> {
    session.active.store(false, Ordering::Release);
    session.alive.store(false, Ordering::Release);
    let Some(state) = state.upgrade() else {
        return Ok(());
    };
    let mut guard = match poison {
        LockPoison::Propagate => lock(&state)?,
        LockPoison::Recover => match state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        },
    };
    guard.endpoints.retain(|_, binding| !Arc::ptr_eq(&binding.session, session));
    Ok(())
}

struct RetireOnDrop(Weak<Mutex<Connections>>, Arc<Session>);
impl Drop for RetireOnDrop {
    fn drop(&mut self) {
        let _ = retire_session(&self.0, &self.1, LockPoison::Recover);
    }
}
impl Drop for Connections {
    fn drop(&mut self) {
        for session in self.sessions.values() {
            session.request_stop();
        }
    }
}
fn session_key(catalog: &RemoteConnectionCatalog) -> (String, String) {
    (catalog.session_id().as_str().to_owned(), catalog.incarnation().as_str().to_owned())
}
fn retire(state: &Weak<Mutex<Connections>>, session: &Arc<Session>) -> ConnectResult<()> {
    retire_session(state, session, LockPoison::Propagate)
}
async fn supervise(
    state: Weak<Mutex<Connections>>,
    session: Arc<Session>,
    mut events: ClientInvalidations,
    mut progress: ClientCloneProgress,
    tunnel: SshTunnel,
    mut daemon: DaemonOwner,
) -> ConnectResult<()> {
    let _retire = RetireOnDrop(state.clone(), Arc::clone(&session));
    let activation = tokio::select! {
        biased;
        _ = session.stop.cancelled() => Ok(false),
        exited = daemon.wait_for_exit() => exited.and_then(|_| Err(refused("remote launcher exited before publication"))),
        _ = session.activation.notified() => Ok(true),
    };
    let (activated, mut result, mut reason) = match activation {
        Ok(activated) => (activated, Ok(()), RemoteDisconnectReason::Requested),
        Err(error) => (false, Err(error), RemoteDisconnectReason::TransportLost),
    };
    if activated {
        result = loop {
            tokio::select! {
                biased;
                _ = session.stop.cancelled() => break Ok(()),
                exited = daemon.wait_for_exit() => {
                    reason = RemoteDisconnectReason::TransportLost;
                    break exited.and_then(|_| Err(refused("remote launcher exited")));
                },
                event = events.next() => {
                    let next = event.map_err(ConnectError::Protocol).and_then(|event| session.catalog.invalidation(&event))
                        .and_then(|event| (session.owner.emit)(event));
                    if let Err(error) = next { reason = RemoteDisconnectReason::TransportLost; break Err(error); }
                }
                frame = progress.next() => {
                    let next = frame.map_err(ConnectError::Protocol)
                        .and_then(|frame| (session.owner.emit_clone_progress)(frame));
                    if let Err(error) = next { reason = RemoteDisconnectReason::TransportLost; break Err(error); }
                }
            }
        };
    }
    result = merge(result, retire(&state, &session));
    if session.published.load(Ordering::Acquire) {
        for event in session.catalog.disconnected(reason) {
            result = merge(result, (session.owner.emit)(event));
        }
    }
    cleanup(Arc::clone(&session.client), tunnel, daemon, result).await
}
async fn cleanup(
    client: Arc<Client>,
    tunnel: SshTunnel,
    daemon: DaemonOwner,
    mut outcome: ConnectResult<()>,
) -> ConnectResult<()> {
    let joined = tokio::time::timeout(CLIENT_GRACE, client.shutdown()).await;
    let retry = joined.is_err();
    outcome = merge(
        outcome,
        match joined {
            Ok(result) => result.map_err(ConnectError::Protocol),
            Err(_) => Err(ConnectError::Timeout { phase: RemoteConnectPhase::Shutdown }),
        },
    );
    outcome = merge(outcome, tunnel.shutdown().await.map(|_| ()).map_err(ConnectError::Tunnel));
    outcome = merge(outcome, daemon.shutdown().await.map(|_| ()));
    if retry {
        outcome = merge(outcome, client.shutdown().await.map_err(ConnectError::Protocol));
    }
    outcome
}
fn lock<T>(state: &Mutex<T>) -> ConnectResult<MutexGuard<'_, T>> {
    state.lock().map_err(|_| ConnectError::SupervisorStopped)
}
fn merge(primary: ConnectResult<()>, next: ConnectResult<()>) -> ConnectResult<()> {
    match (primary, next) {
        (Ok(()), next) => next,
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(cleanup)) => Err(ConnectError::CleanupFailed {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        }),
    }
}
fn transport(reason: &'static str) -> Error {
    Error::RemoteTransport { reason }
}
fn refused(reason: &'static str) -> ConnectError {
    ConnectError::Protocol(transport(reason))
}

fn ipc_error(error: ConnectError) -> IpcError {
    let remote_connect = Some(RemoteConnectFailure::from_error(&error));
    match error {
        ConnectError::Protocol(source) => IpcError { remote_connect, ..IpcError::from(source) },
        other => IpcError {
            code: IpcErrorCode::RemoteConnect,
            message: other.to_string(),
            remote_connect,
            remote_clone: None,
            refusal: None,
        },
    }
}

#[derive(Default)]
pub struct RemoteWindowRegistry(Mutex<HashMap<String, service::RegisteredRemoteWindow>>);
impl RemoteWindowRegistry {
    fn insert(&self, label: String, window: service::RegisteredRemoteWindow) -> ConnectResult<()> {
        lock(&self.0)?.insert(label, window);
        Ok(())
    }
    fn get(&self, label: &str) -> ConnectResult<service::RegisteredRemoteWindow> {
        lock(&self.0)?.get(label).cloned().ok_or_else(|| refused("remote window not registered"))
    }
    fn remove(&self, label: &str) -> ConnectResult<service::RegisteredRemoteWindow> {
        lock(&self.0)?.remove(label).ok_or_else(|| refused("remote window not registered"))
    }
    fn release(&self, label: &str) -> ConnectResult<()> {
        lock(&self.0)?.remove(label);
        Ok(())
    }
}

pub async fn release_window(
    service: &service::RemoteConnectionService,
    registry: &RemoteWindowRegistry,
    label: &str,
) -> ConnectResult<()> {
    let result = service.release_window(label).await;
    merge(result, registry.release(label))
}

async fn close_registered_window(
    service: &service::RemoteConnectionService,
    registry: &RemoteWindowRegistry,
    label: &str,
) -> ConnectResult<()> {
    let registered = registry.get(label)?;
    service.close_window(&registered).await?;
    registry.remove(label).map(|_| ())
}

#[tauri::command]
#[specta::specta]
pub async fn register_window(
    window: tauri::Window,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    let label = window.label().to_owned();
    let registered = service.inner().register_window(window).await.map_err(ipc_error)?;
    registry.inner().insert(label, registered).map_err(ipc_error)
}

#[tauri::command]
#[specta::specta]
pub async fn connect(
    window: tauri::Window,
    intent: RemoteConnectIntent,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<RemoteConnectionCatalog, IpcError> {
    let registered = registry.inner().get(window.label()).map_err(ipc_error)?;
    service.inner().connect(&registered, intent).await.map_err(ipc_error)
}

#[tauri::command]
#[specta::specta]
pub async fn close_window(
    window: tauri::Window,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<(), IpcError> {
    close_registered_window(service.inner(), registry.inner(), window.label())
        .await
        .map_err(ipc_error)
}

fn ssh_config_ipc_error(error: SshConfigError) -> IpcError {
    IpcError {
        code: IpcErrorCode::SshConfig,
        message: error.to_string(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_ssh_config_hosts() -> Result<SshConfigHosts, IpcError> {
    tokio::task::spawn_blocking(providers_remote::list_ssh_config_hosts)
        .await
        .map_err(|_| IpcError {
            code: IpcErrorCode::SshConfig,
            message: "ssh config listing task failed".to_owned(),
            remote_connect: None,
            remote_clone: None,
            refusal: None,
        })?
        .map_err(ssh_config_ipc_error)
}

fn remote_directory_message(request: &RemoteDirectoryRequest, error: &SshDirectoryError) -> String {
    let host = request.host();
    let path = request.path();
    match error {
        SshDirectoryError::HostTrustUnusable { reason } => format!(
            "{host} cannot be verified because the SSH known-hosts file {reason}. Check \
             ~/.ssh/known_hosts, then try again."
        ),
        SshDirectoryError::HostKeyUnverified => format!(
            "{host} could not be verified: it is absent from your SSH known-hosts files, \
             or its host key has changed. Run `ssh {host}` once and accept the host key, \
             then try again."
        ),
        SshDirectoryError::HostUnreachable => {
            format!("{host} could not be reached. Check the host name, the port and your network.")
        }
        SshDirectoryError::AuthenticationFailed => format!(
            "Authentication with {host} failed. Load your key into the SSH agent with \
             ssh-add, then try again."
        ),
        SshDirectoryError::DirectoryMissing => {
            format!("{path} does not exist on {host}, or is not a directory.")
        }
        SshDirectoryError::PermissionDenied => {
            format!("{path} cannot be read on {host}: permission denied.")
        }
        SshDirectoryError::PathRefused => format!("{host} refused the path {path}."),
        SshDirectoryError::UnsupportedHost => {
            format!("{host} does not provide the tools needed to list a directory.")
        }
        SshDirectoryError::Timeout | SshDirectoryError::CleanupTimeout => {
            format!("Listing {path} on {host} timed out.")
        }
        SshDirectoryError::InvalidRequest { .. }
        | SshDirectoryError::Io { .. }
        | SshDirectoryError::SessionFailed
        | SshDirectoryError::ListingIncomplete
        | SshDirectoryError::MalformedOutput
        | SshDirectoryError::UnexpectedExit
        | SshDirectoryError::SupervisorStopped => {
            format!("Listing {path} on {host} failed.")
        }
    }
}

fn ssh_directory_ipc_error(request: &RemoteDirectoryRequest, error: SshDirectoryError) -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteDirectory,
        message: remote_directory_message(request, &error),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_remote_directory(
    request: RemoteDirectoryRequest,
) -> Result<RemoteDirectoryListing, IpcError> {
    let known_hosts = match providers_remote::user_known_hosts() {
        Ok(known_hosts) => known_hosts,
        Err(error) => return Err(ssh_directory_ipc_error(&request, error)),
    };
    let config = SshDirectoryConfig {
        ssh_binary: service::discover_ssh_binary()?,
        known_hosts,
        timeout: REMOTE_DIRECTORY_LISTING_LIMIT,
    };
    providers_remote::list_remote_directory(config, &request)
        .await
        .map_err(|error| ssh_directory_ipc_error(&request, error))
}

fn remote_host_specs_message(
    request: &RemoteHostSpecsRequest,
    error: &SshHostSpecsError,
) -> String {
    let host = request.host();
    match error {
        SshHostSpecsError::HostTrustUnusable { reason } => format!(
            "{host} cannot be verified because the SSH known-hosts file {reason}. Check \
             ~/.ssh/known_hosts, then try again."
        ),
        SshHostSpecsError::HostKeyUnverified => format!(
            "{host} could not be verified: it is absent from your SSH known-hosts files, \
             or its host key has changed. Run `ssh {host}` once and accept the host key, \
             then try again."
        ),
        SshHostSpecsError::HostUnreachable => {
            format!("{host} could not be reached. Check the host name, the port and your network.")
        }
        SshHostSpecsError::AuthenticationFailed => format!(
            "Authentication with {host} failed. Load your key into the SSH agent with \
             ssh-add, then try again."
        ),
        SshHostSpecsError::UnsupportedHost => {
            format!("{host} lacks the tools needed to report its CPU and memory specs.")
        }
        SshHostSpecsError::SessionFailed | SshHostSpecsError::UnexpectedExit => {
            format!("{host} could not report its CPU and memory specs.")
        }
        SshHostSpecsError::Timeout => {
            format!("{host} did not report its CPU and memory specs in time.")
        }
        SshHostSpecsError::MalformedOutput => {
            format!("{host} returned CPU and memory specs that could not be understood.")
        }
        SshHostSpecsError::OutputTooLarge => {
            format!("{host} returned more CPU and memory spec data than allowed.")
        }
        SshHostSpecsError::InvalidRequest { .. }
        | SshHostSpecsError::Io { .. }
        | SshHostSpecsError::CleanupTimeout
        | SshHostSpecsError::SupervisorStopped => error.to_string(),
    }
}

fn host_specs_ipc_error(request: &RemoteHostSpecsRequest, error: SshHostSpecsError) -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteHostSpecs,
        message: remote_host_specs_message(request, &error),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn remote_host_specs(
    request: RemoteHostSpecsRequest,
) -> Result<RemoteHostSpecs, IpcError> {
    let known_hosts = match providers_remote::user_known_hosts() {
        Ok(known_hosts) => known_hosts,
        Err(SshDirectoryError::HostTrustUnusable { reason }) => {
            return Err(host_specs_ipc_error(
                &request,
                SshHostSpecsError::HostTrustUnusable { reason },
            ))
        }
        Err(error) => {
            return Err(host_specs_ipc_error(
                &request,
                SshHostSpecsError::Io {
                    operation: "resolve_known_hosts",
                    source: std::io::Error::other(error.to_string()),
                },
            ))
        }
    };
    let config = SshHostSpecsConfig {
        ssh_binary: service::discover_ssh_binary()?,
        known_hosts,
        timeout: REMOTE_HOST_SPECS_PROBE_LIMIT,
    };
    providers_remote::probe_host_specs(config, &request)
        .await
        .map_err(|error| host_specs_ipc_error(&request, error))
}

fn rpc_failure_ipc_error(failure: RpcErrorResponse) -> IpcError {
    IpcError {
        code: IpcErrorCode::RemoteProtocol,
        message: failure.error.message.as_str().to_owned(),
        remote_connect: None,
        remote_clone: None,
        refusal: None,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn start_remote_clone(
    window: tauri::Window,
    session_id: String,
    incarnation: String,
    request: RemoteCloneRequest,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<CloneStartOutcome, IpcError> {
    let registered = registry.inner().get(window.label()).map_err(ipc_error)?;
    let operation = RepositoryOperation::HostClone(CloneOperation::Start(request));
    let response = service
        .inner()
        .request_host(&registered, &session_id, &incarnation, operation)
        .await
        .map_err(IpcError::from)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::HostClone(CloneResult::Start(outcome)) => Ok(outcome),
            _ => Err(IpcError::from(transport("remote clone result mismatch"))),
        },
        RpcResponse::Failure(failure) => Err(rpc_failure_ipc_error(failure)),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_remote_clone(
    window: tauri::Window,
    session_id: String,
    incarnation: String,
    job_id: String,
    service: State<'_, service::RemoteConnectionService>,
    registry: State<'_, RemoteWindowRegistry>,
) -> Result<CloneCancelOutcome, IpcError> {
    let registered = registry.inner().get(window.label()).map_err(ipc_error)?;
    let job_id = RemoteCloneJobId::try_from(job_id).map_err(IpcError::from)?;
    let operation = RepositoryOperation::HostClone(CloneOperation::Cancel(job_id));
    let response = service
        .inner()
        .request_host(&registered, &session_id, &incarnation, operation)
        .await
        .map_err(IpcError::from)?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::HostClone(CloneResult::Cancel(outcome)) => Ok(outcome),
            _ => Err(IpcError::from(transport("remote clone result mismatch"))),
        },
        RpcResponse::Failure(failure) => Err(rpc_failure_ipc_error(failure)),
    }
}

#[cfg(test)]
#[path = "../tests/private/remote_connections.rs"]
mod tests;

#[path = "remote_connection_service.rs"]
pub mod service;

use crate::conflict_agent::{self, PausedNodeTarget};
use git_engine::GitEnvironmentPolicy;
use serde::{Deserialize, Serialize};
use shared_errors::{AgentRunError, ConflictAgentRefusal, Error, ErrorClass, Result};
use shared_types::AgentWorktreeLease;
use shared_types::agent_runtime::AgentRun;
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::SqlStore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::RepositoryScope;

const SOCKET_NAME: &str = "conflict-agent-host.sock";
const OWNER_MARKER_NAME: &str = "conflict-agent-host.active";
const HOST_LOCK_NAME: &str = "conflict-agent-host.lock";
const HOST_LOCK_MODE: u32 = 0o600;
const FILE_PERMISSION_MASK: u32 = 0o777;
const OWNER_MARKER_STAGING_NAME: &str = "conflict-agent-host.active.tmp";
const HOST_LOCK_WAIT: Duration = Duration::from_secs(10);
const HOST_LOCK_POLL: Duration = Duration::from_millis(5);
const HOST_REQUIRED: &str = "persistent conflict agent run host";
const AGENT_LEASE_REGISTRY: &str = "agent lease registry";
const HOST_READ_REFUSED: &str = "the GitVane app does not answer this read";
const UNREADABLE_GUI_HOST: &str = "a GitVane GUI host that did not answer";
const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const DIRECTORY_PERMISSION_MASK: u32 = 0o777;

#[derive(Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
enum HostRequest {
    Dispatch {
        repository: PathBuf,
        operation_id: String,
        branch_name: String,
        account_id: String,
        model_id: String,
    },
    ResourceDirectory,
    AgentLeases {
        repository: PathBuf,
    },
    BreakAgentLease {
        repository: PathBuf,
        lease_id: String,
    },
    Read {
        repository: PathBuf,
        operation: Box<ReadOperation>,
    },
    Ping,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", content = "value", rename_all = "camelCase")]
enum HostResponse {
    Run(Box<AgentRun>),
    ResourceDirectory(Option<PathBuf>),
    AgentLeases(Vec<AgentWorktreeLease>),
    AgentLeaseBroken,
    Read(Box<ReadResult>),
    Alive,
    Failed(HostFailure),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostErrorClass {
    Internal,
    InvalidInput,
    NotFound,
    Refused,
    Conflict,
    Busy,
    Credential,
    Transport,
    Unavailable,
}

impl From<ErrorClass> for HostErrorClass {
    fn from(class: ErrorClass) -> Self {
        match class {
            ErrorClass::Internal => Self::Internal,
            ErrorClass::InvalidInput => Self::InvalidInput,
            ErrorClass::NotFound => Self::NotFound,
            ErrorClass::Refused => Self::Refused,
            ErrorClass::Conflict => Self::Conflict,
            ErrorClass::Busy => Self::Busy,
            ErrorClass::Credential => Self::Credential,
            ErrorClass::Transport => Self::Transport,
            ErrorClass::Unavailable => Self::Unavailable,
        }
    }
}

impl From<HostErrorClass> for ErrorClass {
    fn from(class: HostErrorClass) -> Self {
        match class {
            HostErrorClass::Internal => Self::Internal,
            HostErrorClass::InvalidInput => Self::InvalidInput,
            HostErrorClass::NotFound => Self::NotFound,
            HostErrorClass::Refused => Self::Refused,
            HostErrorClass::Conflict => Self::Conflict,
            HostErrorClass::Busy => Self::Busy,
            HostErrorClass::Credential => Self::Credential,
            HostErrorClass::Transport => Self::Transport,
            HostErrorClass::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HostFailure {
    pub code: String,
    pub class: HostErrorClass,
    pub message: String,
}

impl From<Error> for HostFailure {
    fn from(error: Error) -> Self {
        Self {
            code: error.code().to_owned(),
            class: error.class().into(),
            message: error.to_string(),
        }
    }
}

pub struct HostHandle {
    path: PathBuf,
    marker: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for HostHandle {
    fn drop(&mut self) {
        self.task.abort();
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != ErrorKind::NotFound
        {
            eprintln!("conflict agent host socket cleanup failed: {error}");
        }
        if let Err(error) = std::fs::remove_file(&self.marker)
            && error.kind() != ErrorKind::NotFound
        {
            eprintln!("conflict agent host owner cleanup failed: {error}");
        }
    }
}

pub struct RunHost {
    pub running: Box<dyn Fn() -> Option<Arc<RunServices>> + Send + Sync>,
    pub start: Box<dyn Fn() -> Result<Arc<RunServices>> + Send + Sync>,
}

pub struct HostServices {
    pub store: Arc<SqlStore>,
    pub runs: RunHost,
    pub scope: Arc<RepositoryScope>,
    pub scheduler: GitScheduler,
    pub reads: ReadServices,
}

pub fn start(
    runtime: &tokio::runtime::Handle,
    data_dir: &Path,
    resource_dir: Option<PathBuf>,
    host: HostServices,
) -> Result<Option<HostHandle>> {
    let host = Arc::new(host);
    private_directory(data_dir)?;
    let _lock = HostLock::acquire(&data_dir.join(HOST_LOCK_NAME), HOST_LOCK_WAIT)?;
    let path = data_dir.join(SOCKET_NAME);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            match std::os::unix::net::UnixStream::connect(&path) {
                Ok(_) => return Ok(None),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionRefused | ErrorKind::NotFound
                    ) =>
                {
                    std::fs::remove_file(&path).map_err(|_| unavailable())?
                }
                Err(_) => return Err(unavailable()),
            }
        }
        Ok(_) => return Err(unavailable()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(unavailable()),
    }
    let marker = data_dir.join(OWNER_MARKER_NAME);
    match std::fs::symlink_metadata(&marker) {
        Ok(metadata) if metadata.is_file() && metadata.uid() == unsafe { libc::geteuid() } => {
            std::fs::remove_file(&marker).map_err(|_| unavailable())?;
        }
        Ok(_) => return Err(unavailable()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(unavailable()),
    }
    let identity = agents::current_process_identity_json().map_err(|_| unavailable())?;
    write_marker(data_dir, &marker, identity.as_bytes())?;
    let listener = match std::os::unix::net::UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(_) => return Err(abandon_start(&[&marker])),
    };
    if listener.set_nonblocking(true).is_err() {
        return Err(abandon_start(&[&path, &marker]));
    }
    let task = runtime.spawn(async move {
        let listener = match UnixListener::from_std(listener) {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("conflict agent host listener unavailable: {error}");
                return;
            }
        };
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    eprintln!("conflict agent host listener stopped: {error}");
                    return;
                }
            };
            let host = Arc::clone(&host);
            let resource_dir = resource_dir.clone();
            tokio::spawn(async move {
                if let Err(error) = serve(stream, resource_dir, host).await {
                    eprintln!("conflict agent host request unavailable: {error}");
                }
            });
        }
    });
    Ok(Some(HostHandle { path, marker, task }))
}

fn write_marker(data_dir: &Path, marker: &Path, identity: &[u8]) -> Result<()> {
    let staging = data_dir.join(OWNER_MARKER_STAGING_NAME);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(HOST_LOCK_MODE)
        .open(&staging)
        .and_then(|mut file| std::io::Write::write_all(&mut file, identity))
        .and_then(|()| std::fs::rename(&staging, marker));
    if written.is_err() {
        return Err(abandon_start(&[&staging, marker]));
    }
    Ok(())
}

fn abandon_start(files: &[&Path]) -> Error {
    for file in files {
        if let Err(error) = std::fs::remove_file(file)
            && error.kind() != ErrorKind::NotFound
        {
            eprintln!("conflict agent host start cleanup failed: {error}");
        }
    }
    unavailable()
}

pub(crate) struct HostLock(std::fs::File);

impl HostLock {
    pub(crate) fn acquire(path: &Path, wait: Duration) -> Result<Self> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(HOST_LOCK_MODE)
            .open(path)
            .map_err(|_| unavailable())?;
        let metadata = file.metadata().map_err(|_| unavailable())?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & FILE_PERMISSION_MASK != HOST_LOCK_MODE
        {
            return Err(unavailable());
        }
        let deadline = std::time::Instant::now() + wait;
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self(file));
            }
            match std::io::Error::last_os_error().kind() {
                ErrorKind::Interrupted => {}
                ErrorKind::WouldBlock if std::time::Instant::now() < deadline => {
                    std::thread::sleep(HOST_LOCK_POLL);
                }
                _ => return Err(unavailable()),
            }
        }
    }
}

impl Drop for HostLock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn owner_proven_dead(marker: &Path) -> Result<bool> {
    let file = std::fs::File::open(marker).map_err(|_| unavailable())?;
    let mut identity = String::new();
    let limit =
        u64::try_from(agents::PROCESS_IDENTITY_JSON_MAX_BYTES).map_err(|_| unavailable())?;
    std::io::Read::read_to_string(&mut std::io::Read::take(file, limit + 1), &mut identity)
        .map_err(|error| match error.kind() {
            ErrorKind::InvalidData => Error::AgentLeaseOwnerStale,
            _ => unavailable(),
        })?;
    agents::process_identity_live_json(&identity)
        .map(|live| !live)
        .map_err(|_| Error::AgentLeaseOwnerStale)
}

fn reclaim_dead_owner(marker: &Path, socket: &Path) -> Result<()> {
    match std::fs::symlink_metadata(socket) {
        Ok(metadata)
            if metadata.file_type().is_socket() && metadata.uid() == unsafe { libc::geteuid() } =>
        {
            std::fs::remove_file(socket).map_err(|_| unavailable())?
        }
        Ok(_) => return Err(unavailable()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(unavailable()),
    }
    std::fs::remove_file(marker).map_err(|_| unavailable())
}

fn private_directory(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| unavailable())?;
    if !path.is_absolute()
        || !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & DIRECTORY_PERMISSION_MASK != PRIVATE_DIRECTORY_MODE
    {
        return Err(unavailable());
    }
    Ok(())
}

async fn read(
    host: &HostServices,
    repository: PathBuf,
    operation: ReadOperation,
) -> Result<ReadResult> {
    if !matches!(
        operation,
        ReadOperation::CommitIndexProgress { .. }
            | ReadOperation::CodeSearch { .. }
            | ReadOperation::CodeIndexBuild {}
    ) {
        return Err(Error::Validation { reason: HOST_READ_REFUSED.to_owned() });
    }
    operation.validate_indexed_history()?;
    execute_read(
        Arc::clone(&host.scope),
        &host.scheduler,
        host.reads.clone(),
        repository,
        operation,
        None,
        GitEnvironmentPolicy::ScrubInherited,
    )
    .await
}

async fn serve(
    mut stream: UnixStream,
    resource_dir: Option<PathBuf>,
    host: Arc<HostServices>,
) -> Result<()> {
    let store = Arc::clone(&host.store);
    let scope = Arc::clone(&host.scope);
    let peer = stream.peer_cred().map_err(|_| unavailable())?;
    if peer.uid() != unsafe { libc::geteuid() } {
        return Err(unavailable());
    }
    let request: HostRequest = read_message(&mut stream, MAX_REQUEST_BYTES).await?;
    let response = match request {
        HostRequest::Dispatch { repository, operation_id, branch_name, account_id, model_id } => {
            let dispatched = async {
                let admission = scope.admit(&repository).map_err(|error| match error {
                    Error::RepositoryNotInSession { .. } => error,
                    _ => Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable },
                })?;
                let admission = workspace_runtime::conflict_agent::ConflictAgentAdmission::new(
                    scope, admission,
                )?;
                let services = (host.runs.start)()?;
                conflict_agent::dispatch(
                    store.as_ref(),
                    services.as_ref(),
                    PausedNodeTarget {
                        repository: &admission,
                        operation_id,
                        branch_name: &branch_name,
                    },
                    account_id,
                    model_id,
                    || admission.validate(),
                )
                .await
            }
            .await;
            match dispatched {
                Ok(run) => HostResponse::Run(Box::new(run)),
                Err(error) => HostResponse::Failed(error.into()),
            }
        }
        HostRequest::ResourceDirectory => HostResponse::ResourceDirectory(resource_dir),
        HostRequest::AgentLeases { repository } => {
            let listed = (|| {
                let Some(services) = (host.runs.running)() else {
                    return Ok(Vec::new());
                };
                let leases = services.lease_service();
                let admission = scope.admit(&repository)?;
                let path = admission.canonical().to_str().ok_or_else(unavailable)?;
                scope.with_valid_admission(&admission, || {
                    admission.with_binding(|| {
                        workspace_runtime::agent_leases::list_repository_leases(path, &leases)
                    })
                })
            })();
            match listed {
                Ok(leases) => HostResponse::AgentLeases(leases),
                Err(error) => HostResponse::Failed(error.into()),
            }
        }
        HostRequest::BreakAgentLease { repository, lease_id } => {
            let broken = (|| {
                let services = (host.runs.running)()
                    .ok_or_else(|| Error::AgentLeaseNotFound { lease_id: lease_id.clone() })?;
                let leases = services.lease_service();
                let admission = scope.admit(&repository)?;
                scope.with_valid_admission(&admission, || {
                    workspace_runtime::agent_leases::break_agent_lease(
                        admission.common(),
                        &lease_id,
                        &leases,
                    )
                })
            })();
            match broken {
                Ok(()) => HostResponse::AgentLeaseBroken,
                Err(error) => HostResponse::Failed(error.into()),
            }
        }
        HostRequest::Read { repository, operation } => {
            match read(&host, repository, *operation).await {
                Ok(result) => HostResponse::Read(Box::new(result)),
                Err(error) => HostResponse::Failed(error.into()),
            }
        }
        HostRequest::Ping => HostResponse::Alive,
    };
    write_message(&mut stream, &response, MAX_RESPONSE_BYTES).await
}

pub struct HostClient {
    data_dir: PathBuf,
}

impl HostClient {
    pub async fn discover(data_dir: PathBuf) -> Result<Option<Self>> {
        match std::fs::symlink_metadata(&data_dir) {
            Ok(_) => private_directory(&data_dir)?,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(unavailable()),
        }
        let lock = HostLock::acquire(&data_dir.join(HOST_LOCK_NAME), HOST_LOCK_WAIT)?;
        let marker = data_dir.join(OWNER_MARKER_NAME);
        let socket = data_dir.join(SOCKET_NAME);
        let owner_expected = match std::fs::symlink_metadata(&marker) {
            Ok(metadata) if metadata.is_file() && metadata.uid() == unsafe { libc::geteuid() } => {
                if owner_proven_dead(&marker)? {
                    reclaim_dead_owner(&marker, &socket)?;
                    return Ok(None);
                }
                true
            }
            Ok(_) => return Err(unavailable()),
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(_) => return Err(unavailable()),
        };
        match std::fs::symlink_metadata(&socket) {
            Ok(metadata)
                if metadata.file_type().is_socket()
                    && metadata.uid() == unsafe { libc::geteuid() } => {}
            Ok(_) => return Err(unavailable()),
            Err(error) if error.kind() == ErrorKind::NotFound && owner_expected => {
                return Err(Error::AgentLeaseOwnerStale);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(unavailable()),
        }
        drop(lock);
        let client = Self { data_dir };
        let mut stream = match tokio::time::timeout(IO_TIMEOUT, UnixStream::connect(socket)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(error))
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
            {
                return Err(Error::AgentLeaseOwnerStale);
            }
            Ok(Err(_)) | Err(_) => return Err(unreadable_gui_host()),
        };
        write_message(&mut stream, &HostRequest::Ping, MAX_REQUEST_BYTES)
            .await
            .map_err(|_| unreadable_gui_host())?;
        match read_message(&mut stream, MAX_RESPONSE_BYTES)
            .await
            .map_err(|_| unreadable_gui_host())?
        {
            HostResponse::Alive => Ok(Some(client)),
            _ => Err(unreadable_gui_host()),
        }
    }

    pub async fn ping(&self) -> Result<()> {
        match self.exchange(&HostRequest::Ping).await? {
            HostResponse::Alive => Ok(()),
            _ => Err(unavailable()),
        }
    }

    pub async fn resource_directory(&self) -> Result<Option<PathBuf>> {
        match self.exchange(&HostRequest::ResourceDirectory).await? {
            HostResponse::ResourceDirectory(path) => Ok(path),
            _ => Err(unavailable()),
        }
    }

    pub async fn agent_leases(
        &self,
        repository: PathBuf,
    ) -> std::result::Result<Vec<AgentWorktreeLease>, HostDispatchError> {
        match self.exchange(&HostRequest::AgentLeases { repository }).await {
            Ok(HostResponse::AgentLeases(leases)) => Ok(leases),
            Ok(HostResponse::Failed(failure)) => Err(HostDispatchError::Failure(failure)),
            Ok(_) => Err(HostDispatchError::Unavailable(unavailable())),
            Err(error) => Err(HostDispatchError::Unavailable(error)),
        }
    }

    pub async fn break_agent_lease(
        &self,
        repository: PathBuf,
        lease_id: String,
    ) -> std::result::Result<(), HostDispatchError> {
        match self.exchange(&HostRequest::BreakAgentLease { repository, lease_id }).await {
            Ok(HostResponse::AgentLeaseBroken) => Ok(()),
            Ok(HostResponse::Failed(failure)) => Err(HostDispatchError::Failure(failure)),
            Ok(_) => Err(HostDispatchError::Unavailable(unavailable())),
            Err(error) => Err(HostDispatchError::Unavailable(error)),
        }
    }

    pub async fn read(
        &self,
        repository: PathBuf,
        operation: ReadOperation,
    ) -> std::result::Result<ReadResult, HostDispatchError> {
        let request = HostRequest::Read { repository, operation: Box::new(operation) };
        match self.exchange(&request).await.map_err(HostDispatchError::Unavailable)? {
            HostResponse::Read(result) => Ok(*result),
            HostResponse::Failed(failure) => Err(HostDispatchError::Failure(failure)),
            _ => Err(HostDispatchError::Unavailable(unavailable())),
        }
    }

    pub async fn dispatch(
        &self,
        repository: PathBuf,
        operation_id: String,
        branch_name: String,
        account_id: String,
        model_id: String,
    ) -> std::result::Result<AgentRun, HostDispatchError> {
        let request =
            HostRequest::Dispatch { repository, operation_id, branch_name, account_id, model_id };
        match self.exchange(&request).await.map_err(HostDispatchError::Unavailable)? {
            HostResponse::Run(run) => Ok(*run),
            HostResponse::Failed(failure) => Err(HostDispatchError::Failure(failure)),
            _ => Err(HostDispatchError::Unavailable(unavailable())),
        }
    }

    async fn exchange(&self, request: &HostRequest) -> Result<HostResponse> {
        private_directory(&self.data_dir)?;
        let path = self.data_dir.join(SOCKET_NAME);
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                Error::AgentLeaseOwnerStale
            } else {
                unavailable()
            }
        })?;
        if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(unavailable());
        }
        let mut stream = tokio::time::timeout(IO_TIMEOUT, UnixStream::connect(path))
            .await
            .map_err(|_| unavailable())?
            .map_err(|error| {
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) {
                    Error::AgentLeaseOwnerStale
                } else {
                    unavailable()
                }
            })?;
        write_message(&mut stream, request, MAX_REQUEST_BYTES).await?;
        read_message(&mut stream, MAX_RESPONSE_BYTES).await
    }
}

pub enum HostDispatchError {
    Unavailable(Error),
    Failure(HostFailure),
}

impl HostDispatchError {
    pub fn repository_not_open(&self) -> bool {
        let not_open = Error::RepositoryNotInSession { path: None };
        matches!(self, Self::Failure(failure) if failure.code == not_open.code())
    }
}

async fn read_message<T: for<'de> Deserialize<'de>>(
    stream: &mut UnixStream,
    maximum: usize,
) -> Result<T> {
    let mut bytes = Vec::new();
    let limit = u64::try_from(maximum).map_err(|_| unavailable())?.saturating_add(1);
    tokio::time::timeout(IO_TIMEOUT, stream.take(limit).read_to_end(&mut bytes))
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
    if bytes.len() > maximum {
        return Err(unavailable());
    }
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

async fn write_message<T: Serialize>(
    stream: &mut UnixStream,
    message: &T,
    maximum: usize,
) -> Result<()> {
    let bytes = serde_json::to_vec(message).map_err(|_| unavailable())?;
    if bytes.len() > maximum {
        return Err(unavailable());
    }
    tokio::time::timeout(IO_TIMEOUT, async {
        stream.write_all(&bytes).await?;
        stream.shutdown().await
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())
}

fn unavailable() -> Error {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: HOST_REQUIRED.to_owned(),
            micro_vm_refusal: None,
        },
    }
}

fn unreadable_gui_host() -> Error {
    Error::ProcessStateUnavailable { state: AGENT_LEASE_REGISTRY, owner: UNREADABLE_GUI_HOST }
}

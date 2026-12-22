use crate::agent_run_setup::{resolve_daemon_resource_directory, resource_directory_available};
use crate::conflict_host::HostLock;
use crate::live_jobs::connection_failure;
use crate::remote_connections::packaged_daemon_artifact_base;
use crate::remote_routing::{mismatch, settle_response};
use providers_remote::{
    AuthSecret, DAEMON_READY_LINE, DAEMON_READY_NONCE_ENV, RemoteClient, TransportLimits,
    verify_daemon_artifact_bundle,
};
use serde_json::json;
use shared_errors::{
    DaemonArtifactError, Error, InvalidRequestSite, RESOURCE_DIRECTORY_ENV, RemoteConnectError,
    Result, RunHostUnavailableReason,
};
use shared_types::agent_runtime::AgentRun;
use shared_types::daemon_artifact::{DAEMON_ARTIFACT_FILENAME, DaemonArtifactTarget};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::time::Instant;
use workspace_runtime::agent_run_remote::{AgentRunOperation, AgentRunResult};
use workspace_runtime::app_data::{DATA_DIR_ENV_VAR, app_data_dir};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::daemon_runtime::{
    CONFIG_NAME, CONFIG_VERSION, DISCOVERY_TIMEOUT, RuntimeFault, SERVE_LOCAL_ARGUMENT,
    SOCKET_NAME, SocketProbe, TOKEN_BYTES, TOKEN_NAME, private_runtime_directory, probe_socket,
    run_host_directory, runtime_base,
};
use workspace_runtime::random_hex::random_hex;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const START_TIMEOUT: Duration = Duration::from_secs(30);
const START_POLL: Duration = Duration::from_millis(50);
const START_OPERATION: &str = "agent_run_host_start";
const CONNECT_OPERATION: &str = "agent_run_host_connect";
const NONCE_BYTES: usize = 16;
const READINESS_PAGE: u32 = 1;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;
const LOG_EXTENSION: &str = "log";
const LOCK_EXTENSION: &str = "lock";
const REPOSITORY_LABEL: &str = "repository";
const TOKEN_UNREADABLE: &str = "daemon token could not be read";
const TOKEN_INVALID: &str = "daemon token must be exactly 32 bytes";
const APPLICATION_RESOURCES: &str = "Applications/GitVane.app/Contents/Resources";
const SYSTEM_ROOT: &str = "/";
const HOME_ENV: &str = "HOME";
const HOST_TARGET: Option<DaemonArtifactTarget> =
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(DaemonArtifactTarget::Aarch64AppleDarwin)
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(DaemonArtifactTarget::Aarch64UnknownLinuxMusl)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(DaemonArtifactTarget::X86_64UnknownLinuxMusl)
    } else {
        None
    };

pub type RunHostClient = RemoteClient<RepositoryOperation, RepositoryResult>;

pub struct RunHost {
    pub client: RunHostClient,
    pub grant: RemoteGrantId,
    pub repository_path: String,
}

impl RunHost {
    async fn agent_run(&self, operation: AgentRunOperation) -> Result<AgentRunResult> {
        let response = self
            .client
            .request(self.grant.clone(), RepositoryOperation::AgentRun(operation))
            .await?;
        match settle_response(response)? {
            RepositoryResult::AgentRun(result) => Ok(result),
            _ => Err(mismatch()),
        }
    }

    pub async fn control(&self, operation: AgentRunOperation) -> Result<AgentRun> {
        match self.agent_run(operation).await? {
            AgentRunResult::Run(run) => Ok(run),
            _ => Err(mismatch()),
        }
    }

    async fn ready(self, deadline: Instant) -> Result<Self> {
        let starting =
            Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::Starting };
        loop {
            let probe = AgentRunOperation::List { cursor: None, limit: READINESS_PAGE };
            let probed = self.agent_run(probe).await;
            match probed {
                Ok(_) => return Ok(self),
                Err(error) if error.code() == starting.code() && Instant::now() < deadline => {
                    tokio::time::sleep(START_POLL).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

struct Daemon {
    executable: PathBuf,
    resources: PathBuf,
}

struct Launch {
    common: PathBuf,
    runtime: PathBuf,
    log: PathBuf,
}

impl Launch {
    fn failed(&self) -> Error {
        Error::AgentRunHostStart { log: self.log.clone() }
    }

    fn prepare(&self) -> Result<std::fs::File> {
        let repository = git_engine::discover_repository_root(&self.common, false)?;
        let repository =
            repository.to_str().ok_or(Error::invalid_agent_run(InvalidRequestSite::PathNotUtf8))?;
        let config = json!({
            "version": CONFIG_VERSION,
            "repositories": [{ "label": REPOSITORY_LABEL, "path": repository }],
        });
        let mut token = [0; TOKEN_BYTES];
        getrandom::fill(&mut token).map_err(|_| self.failed())?;
        create_private_directory(&self.runtime)?;
        write_private(&self.runtime.join(CONFIG_NAME), config.to_string().as_bytes())?;
        write_private(&self.runtime.join(TOKEN_NAME), &token)?;
        match std::fs::remove_file(&self.log) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(file_error(&self.log, &error)),
        }
        private_file(&self.log)
    }

    fn spawn(&self, daemon: &Daemon, log: std::fs::File) -> Result<Child> {
        let data = app_data_dir()?;
        let data = std::path::absolute(&data).map_err(|error| file_error(&data, &error))?;
        let mut command = Command::new(&daemon.executable);
        command
            .arg(SERVE_LOCAL_ARGUMENT)
            .arg(&self.runtime)
            .current_dir(SYSTEM_ROOT)
            .env(RESOURCE_DIRECTORY_ENV, &daemon.resources)
            .env(DATA_DIR_ENV_VAR, data)
            .env_remove(DAEMON_READY_NONCE_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log);
        git_engine::remove_repository_location(command.as_std_mut());
        command.spawn().map_err(|error| file_error(&daemon.executable, &error))
    }

    async fn started(&self, child: &mut Child) -> Result<()> {
        let mut output = child.stdout.take().ok_or_else(|| self.failed())?;
        let mut line = [0; DAEMON_READY_LINE.len()];
        output.read_exact(&mut line).await.map_err(|_| self.failed())?;
        if line == *DAEMON_READY_LINE { Ok(()) } else { Err(self.failed()) }
    }

    async fn discard(&self) -> Result<bool> {
        let runtime = self.runtime.clone();
        run_blocking(START_OPERATION, move || remove_unowned(&runtime)).await
    }

    async fn run(&self, daemon: Daemon, deadline: Instant) -> Result<RunHost> {
        loop {
            if let Some(host) = connect(&self.common).await? {
                return host.ready(deadline).await;
            }
            if self.discard().await? {
                break;
            }
            if Instant::now() >= deadline {
                return Err(self.failed());
            }
            tokio::time::sleep(START_POLL).await;
        }
        let mut child = self.spawn(&daemon, self.prepare()?)?;
        let started = match tokio::time::timeout_at(deadline, self.started(&mut child)).await {
            Ok(started) => started,
            Err(_) => Err(self.failed()),
        };
        if let Err(error) = started {
            child.kill().await.map_err(|source| file_error(&daemon.executable, &source))?;
            self.discard().await?;
            return Err(error);
        }
        connect(&self.common).await?.ok_or_else(|| self.failed())?.ready(deadline).await
    }
}

pub async fn connect(common: &Path) -> Result<Option<RunHost>> {
    let runtime = run_host_directory(common);
    if !private_runtime_directory(&runtime).map_err(RuntimeFault::into_error)? {
        return Ok(None);
    }
    let probe = probe_socket(&runtime.join(SOCKET_NAME)).await.map_err(RuntimeFault::into_error)?;
    let SocketProbe::Live(stream) = probe else { return Ok(None) };
    let secret = AuthSecret::from_bytes(read_token(&runtime.join(TOKEN_NAME))?);
    let connecting = RunHostClient::connect_private_stream(
        stream,
        &secret,
        client_hello()?,
        TransportLimits::default(),
    );
    let client = tokio::time::timeout(DISCOVERY_TIMEOUT, connecting)
        .await
        .map_err(|_| Error::RemoteSessionUnavailable)??;
    let [repository] = client.repository_grants().repositories.as_slice() else {
        return Err(Error::RepositoryNotInSession { path: None });
    };
    let grant = repository.grant_id.clone();
    let repository_path = repository.repository_path.clone();
    Ok(Some(RunHost { client, grant, repository_path }))
}

pub async fn ensure(common: &Path) -> Result<Option<RunHost>> {
    let deadline = Instant::now() + START_TIMEOUT;
    if let Some(host) = connect(common).await? {
        return host.ready(deadline).await.map(Some);
    }
    let Some(daemon) = run_blocking(START_OPERATION, find_daemon).await? else {
        return Ok(None);
    };
    let runtime = run_host_directory(common);
    let launch = Launch {
        common: common.to_path_buf(),
        log: hidden_from_discovery(&runtime, LOG_EXTENSION)?,
        runtime,
    };
    let lock = hidden_from_discovery(&launch.runtime, LOCK_EXTENSION)?;
    let _lock = run_blocking(START_OPERATION, move || {
        let base = runtime_base();
        create_private_directory(&base)?;
        private_runtime_directory(&base).map_err(RuntimeFault::into_error)?;
        HostLock::acquire(&lock, START_TIMEOUT)
    })
    .await?;
    launch.run(daemon, deadline).await.map(Some)
}

fn hidden_from_discovery(runtime: &Path, extension: &str) -> Result<PathBuf> {
    let name = runtime.file_name().ok_or(Error::RemoteSessionUnavailable)?;
    let mut hidden = std::ffi::OsString::from(".");
    hidden.push(name);
    Ok(runtime.with_file_name(hidden).with_extension(extension))
}

fn find_daemon() -> Result<Option<Daemon>> {
    let Some(target) = HOST_TARGET else { return Ok(None) };
    let resources = match resolve_daemon_resource_directory()? {
        Some(resolved) => Some(resolved.path),
        None => installed_application_resources()?,
    };
    let Some(resources) = resources else { return Ok(None) };
    let resources = match resources.canonicalize() {
        Ok(resources) => resources,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(file_error(&resources, &error)),
    };
    let bundle = packaged_daemon_artifact_base(&resources).join(target.as_str());
    match verify_daemon_artifact_bundle(&bundle, target, VERSION) {
        Ok(_) => Ok(Some(Daemon { executable: bundle.join(DAEMON_ARTIFACT_FILENAME), resources })),
        Err(DaemonArtifactError::Absent { .. }) => Ok(None),
        Err(error) => Err(connection_failure(RemoteConnectError::Artifact(error))),
    }
}

fn installed_application_resources() -> Result<Option<PathBuf>> {
    if !cfg!(target_os = "macos") {
        return Ok(None);
    }
    let home = std::env::var_os(HOME_ENV).filter(|home| !home.is_empty()).map(PathBuf::from);
    for root in std::iter::once(PathBuf::from(SYSTEM_ROOT)).chain(home) {
        let resources = root.join(APPLICATION_RESOURCES);
        if resource_directory_available(&resources)? {
            return Ok(Some(resources));
        }
    }
    Ok(None)
}

fn remove_unowned(runtime: &Path) -> Result<bool> {
    if !private_runtime_directory(runtime).map_err(RuntimeFault::into_error)? {
        return Ok(true);
    }
    match std::fs::File::open(runtime.join(TOKEN_NAME)) {
        Ok(token) => match token.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(error)) => return Err(file_error(runtime, &error)),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(file_error(runtime, &error)),
    }
    match std::fs::remove_dir_all(runtime) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(file_error(runtime, &error)),
    }
}

fn create_private_directory(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_DIRECTORY_MODE)
        .create(path)
        .map_err(|error| file_error(path, &error))
}

fn private_file(path: &Path) -> Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE_MODE)
        .open(path)
        .map_err(|error| file_error(path, &error))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    private_file(path)?.write_all(bytes).map_err(|error| file_error(path, &error))
}

fn file_error(path: &Path, error: &std::io::Error) -> Error {
    Error::Repo {
        operation: START_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}

pub fn read_token(path: &Path) -> Result<[u8; TOKEN_BYTES]> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take((TOKEN_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|_| Error::CredentialFile { reason: TOKEN_UNREADABLE })?;
    <[u8; TOKEN_BYTES]>::try_from(bytes.as_slice())
        .map_err(|_| Error::Validation { reason: TOKEN_INVALID.to_owned() })
}

pub fn client_hello() -> Result<ClientHello> {
    let nonce = random_hex::<NONCE_BYTES>().map_err(|error| Error::Repo {
        operation: CONNECT_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    Ok(ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from(nonce)?,
        client_version: ProtocolText::try_from(VERSION.to_owned())?,
    })
}

use crate::agent_run_setup::{resolve_daemon_resource_directory, resource_directory_available};
use crate::conflict_host::HostLock;
use crate::live_jobs::connection_failure;
use crate::remote_connections::packaged_daemon_artifact_base;
use crate::remote_routing::{mismatch, settle_response};
use crate::waiting_tool_calls::HostedToolCall;
use providers_remote::{
    AuthSecret, DAEMON_READY_LINE, DAEMON_READY_NONCE_ENV, RemoteClient, TransportLimits,
    verify_daemon_artifact_bundle,
};
use serde_json::json;
use shared_errors::{
    AgentRunError, DaemonArtifactError, Error, ErrorClass, InvalidRequestSite,
    RESOURCE_DIRECTORY_ENV, RemoteConnectError, Result, RunHostUnavailableReason,
};
use shared_types::agent_history::{AgentRunLog, AgentRunLogCursor};
use shared_types::agent_runtime::{AgentRun, AgentRunId, RunState};
use shared_types::daemon_artifact::{DAEMON_ARTIFACT_FILENAME, DaemonArtifactTarget};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::Instant;
use workspace_runtime::agent_run_remote::{AgentRunOperation, AgentRunResult};
use workspace_runtime::agent_runs::{RunOutputRead, RunServices};
use workspace_runtime::app_data::{DATA_DIR_ENV_VAR, app_data_dir};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::daemon_runtime::{
    CONFIG_NAME, CONFIG_VERSION, DISCOVERY_TIMEOUT, FINISH_SIGNAL, FINISH_SIGNAL_PROTOCOL,
    RUN_HOST_LOCK_EXTENSION, RUNTIME_DIRECTORY_ENV, RuntimeBase, RuntimeFault,
    SERVE_LOCAL_ARGUMENT, SOCKET_NAME, SocketProbe, TOKEN_BYTES, TOKEN_NAME, held_by_local_daemon,
    private_runtime_directory, probe_socket, run_host_companion, run_host_directory, runtime_base,
    runtime_candidates,
};
use workspace_runtime::random_hex::random_hex;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const START_TIMEOUT: Duration = Duration::from_secs(30);
const OWNER_SEARCH_INTERVAL: Duration = Duration::from_secs(10);
const OWNER_TURN_TIMEOUT: Duration = Duration::from_secs(1);
const OWNER_LOG_TIMEOUT: Duration = Duration::from_secs(5);
const START_POLL: Duration = Duration::from_millis(50);
const START_OPERATION: &str = "agent_run_host_start";
const CONNECT_OPERATION: &str = "agent_run_host_connect";
const SIGNAL_OPERATION: &str = "agent_run_host_signal";
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
const CONFIGURED_HOST_SKIPPED: &str = "daemon skipped while looking for an agent run host";
const FINISH_GRACE: Duration = Duration::from_secs(5);
const FINISH_POLL: Duration = Duration::from_millis(250);
const FINISH_WAIT_ROUND: Duration = Duration::from_secs(60);
const NONCE_BYTES: usize = 16;
const READINESS_PAGE: u32 = 1;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;
const LOG_EXTENSION: &str = "log";
const REPOSITORY_LABEL: &str = "repository";
const TOKEN_UNREADABLE: &str = "daemon token could not be read";
const TOKEN_INVALID: &str = "daemon token must be exactly 32 bytes";
const APPLICATION_RESOURCES: &str = "Applications/GitVane.app/Contents/Resources";
const SYSTEM_ROOT: &str = "/";
const HOME_ENV: &str = "HOME";
const PRODUCT_VARIABLE_PREFIX: &str = "GITVANE_";
const CALLER_VARIABLES: [&str; 2] = [DAEMON_READY_NONCE_ENV, RUNTIME_DIRECTORY_ENV];
const LEASE_VARIABLE_PREFIXES: [&str; 2] = ["GITVANE_LAUNCHER_LEASE_", "GITVANE_LEASE_"];
const HOST_VARIABLES: [&str; 32] = [
    "ALL_PROXY",
    "CARGO_HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "HOME",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "NIX_SSL_CERT_FILE",
    "NO_PROXY",
    "NPM_CONFIG_CACHE",
    "PATH",
    "SHELL",
    "SSH_AUTH_SOCK",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
    "TERM",
    "TMPDIR",
    "TZ",
    "USER",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_STATE_HOME",
    "all_proxy",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "__CF_USER_TEXT_ENCODING",
];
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
    pub async fn request(&self, operation: RepositoryOperation) -> Result<RepositoryResult> {
        settle_response(self.client.request(self.grant.clone(), operation).await?)
    }

    pub async fn agent_run(&self, operation: AgentRunOperation) -> Result<AgentRunResult> {
        match self.request(RepositoryOperation::AgentRun(operation)).await? {
            RepositoryResult::AgentRun(result) => Ok(result),
            _ => Err(mismatch()),
        }
    }

    async fn probe(&self, operation: RepositoryOperation) -> Result<Result<RepositoryResult>> {
        let asked = self.client.request(self.grant.clone(), operation);
        let response = tokio::time::timeout(OWNER_LOG_TIMEOUT, asked)
            .await
            .map_err(|_| Error::RemoteSessionUnavailable)??;
        Ok(settle_response(response))
    }

    async fn control_while(
        &self,
        common: &Path,
        operation: AgentRunOperation,
        admitted: impl Fn() -> Result<()>,
    ) -> Result<AgentRun> {
        admitted()?;
        let answered = self.agent_run(operation.clone()).await;
        let owner =
            owner_elsewhere(common, &operation, answered.as_ref().map_err(Error::code)).await?;
        let result = match owner {
            Some(host) => {
                admitted()?;
                host.agent_run(operation).await?
            }
            None => answered?,
        };
        match result {
            AgentRunResult::Run(run) => Ok(run),
            _ => Err(mismatch()),
        }
    }

    async fn ready(self, deadline: Instant) -> Result<Self> {
        let retried = [RunHostUnavailableReason::Starting, RunHostUnavailableReason::StoreBusy]
            .map(|reason| Error::AgentRunHostUnavailable { reason }.code());
        loop {
            let probe = AgentRunOperation::List { cursor: None, limit: READINESS_PAGE };
            let probed = self.agent_run(probe).await;
            match probed {
                Ok(_) => return Ok(self),
                Err(error) if retried.contains(&error.code()) && Instant::now() < deadline => {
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
    environment: Vec<(OsString, OsString)>,
}

impl Launch {
    fn failed(&self) -> Error {
        Error::AgentRunHostStart { log: self.log.clone() }
    }

    fn prepare(&self) -> Result<std::fs::File> {
        let repository = engine_git::discover_repository_root(&self.common, false)?;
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
        let mut command =
            Command::from(shared_types::child_environment::command(&daemon.executable));
        command
            .arg(SERVE_LOCAL_ARGUMENT)
            .arg(&self.runtime)
            .current_dir(SYSTEM_ROOT)
            .env_clear()
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            .env(RESOURCE_DIRECTORY_ENV, &daemon.resources)
            .env(DATA_DIR_ENV_VAR, data)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log);
        command.spawn().map_err(|error| file_error(&daemon.executable, &error))
    }

    async fn started(&self, child: &mut Child) -> Result<()> {
        let mut output = child.stdout.take().ok_or_else(|| self.failed())?;
        let mut line = [0; DAEMON_READY_LINE.len()];
        output.read_exact(&mut line).await.map_err(|_| self.failed())?;
        if line == *DAEMON_READY_LINE { Ok(()) } else { Err(self.failed()) }
    }

    async fn run(&self, daemon: Daemon, deadline: Instant) -> Result<RunHost> {
        if let Some(host) = live_or_vacant(&self.common, &self.runtime, deadline).await? {
            return host.ready(deadline).await;
        }
        let mut child = self.spawn(&daemon, self.prepare()?)?;
        let started = match tokio::time::timeout_at(deadline, self.started(&mut child)).await {
            Ok(started) => started,
            Err(_) => Err(self.failed()),
        };
        if let Err(error) = started {
            child.kill().await.map_err(|source| file_error(&daemon.executable, &source))?;
            discard(&self.runtime).await?;
            return Err(error);
        }
        connect(&self.common).await?.ok_or_else(|| self.failed())?.ready(deadline).await
    }
}

async fn discard(runtime: &Path) -> Result<bool> {
    let runtime = runtime.to_path_buf();
    run_blocking(START_OPERATION, move || remove_unowned(&runtime)).await
}

async fn live_or_vacant(
    common: &Path,
    runtime: &Path,
    deadline: Instant,
) -> Result<Option<RunHost>> {
    loop {
        if let Some(host) = connect(common).await? {
            return Ok(Some(host));
        }
        if discard(runtime).await? {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(Error::AgentRunHostUnavailable {
                reason: RunHostUnavailableReason::Starting,
            });
        }
        tokio::time::sleep(START_POLL).await;
    }
}

async fn start_lock(runtime: &Path) -> Result<HostLock> {
    let lock =
        run_host_companion(runtime, RUN_HOST_LOCK_EXTENSION).map_err(RuntimeFault::into_error)?;
    run_blocking(START_OPERATION, move || {
        let base = runtime_base();
        create_private_directory(&base)?;
        private_runtime_directory(&base).map_err(RuntimeFault::into_error)?;
        HostLock::acquire(&lock, START_TIMEOUT)
    })
    .await
}

fn private_run_host_directory(common: &Path) -> Result<Option<PathBuf>> {
    let runtime = run_host_directory(common);
    for directory in [&runtime_base(), &runtime] {
        match private_runtime_directory(directory) {
            Ok(true) => {}
            Ok(false) | Err(RuntimeFault::Untrusted) => return Ok(None),
            Err(fault) => return Err(fault.into_error()),
        }
    }
    Ok(Some(runtime))
}

pub async fn connect_settled(common: &Path, wait: bool) -> Result<Option<RunHost>> {
    if let Some(host) = connect_retired(common, wait).await? {
        return Ok(Some(host));
    }
    let Some(runtime) = private_run_host_directory(common)? else { return Ok(None) };
    let _lock = start_lock(&runtime).await?;
    live_or_vacant(common, &runtime, Instant::now() + START_TIMEOUT).await
}

async fn connect_retiring(common: &Path) -> Result<Option<RunHost>> {
    let contacted = connect(common).await;
    if let Err(Error::AgentRunHostOutdated { server_version, .. }) = &contacted
        && *server_version >= FINISH_SIGNAL_PROTOCOL
        && let Err(error) = signal_host(&run_host_directory(common), FINISH_SIGNAL).await
    {
        tracing::warn!(code = error.code(), "an outdated run host could not be told to finish");
    }
    contacted
}

pub async fn find(common: &Path) -> Result<Option<RunHost>> {
    match configured_host(common).await? {
        Some(host) => Ok(Some(host)),
        None => match connect_retiring(common).await? {
            Some(host) => host.ready(Instant::now() + START_TIMEOUT).await.map(Some),
            None => Ok(None),
        },
    }
}

pub async fn owner_elsewhere(
    common: &Path,
    operation: &AgentRunOperation,
    answered: std::result::Result<&AgentRunResult, &str>,
) -> Result<Option<RunHost>> {
    let occupied = AgentRunError::LeaseOccupied { owner: String::new(), task_id: String::new() };
    let occupied = Error::AgentRun { reason: occupied }.code();
    match (operation, answered) {
        (
            AgentRunOperation::Pause { .. }
            | AgentRunOperation::Resume { .. }
            | AgentRunOperation::Finish { .. }
            | AgentRunOperation::Cancel { .. },
            Err(code),
        ) if code == occupied => connect(common).await,
        (
            AgentRunOperation::Log { .. } | AgentRunOperation::ReadOutput { .. },
            Ok(AgentRunResult::Log(None)),
        ) => match connect_retiring(common).await {
            Err(Error::AgentRunHostOutdated { .. }) => Ok(None),
            contacted => contacted,
        },
        _ => Ok(None),
    }
}

fn refuses_to_serve(error: &Error) -> bool {
    error.class() == ErrorClass::NotFound
        || error.code() == Error::RepositoryNotInSession { path: None }.code()
}

#[derive(Clone, Copy)]
enum OwnerKind {
    Configured,
    Separate,
}

struct OwnerLink {
    kind: OwnerKind,
    host: Option<Arc<RunHost>>,
    search_at: Instant,
}

impl OwnerLink {
    fn new(kind: OwnerKind) -> Self {
        Self { kind, host: None, search_at: Instant::now() }
    }

    async fn search(&mut self, common: &Path) -> Result<()> {
        if self.host.is_none() {
            let found = match self.kind {
                OwnerKind::Configured => configured_host(common).await?,
                OwnerKind::Separate => connect_retiring(common).await?,
            };
            self.host = found.map(Arc::new);
            self.search_at = Instant::now() + OWNER_SEARCH_INTERVAL;
        }
        Ok(())
    }

    async fn serving(
        &mut self,
        common: &Path,
        probe: &RepositoryOperation,
    ) -> Result<Option<Arc<RunHost>>> {
        loop {
            let reused = self.host.is_some();
            match self.search(common).await {
                Ok(()) => {}
                Err(error @ Error::AgentRunHostOutdated { .. }) => return Err(error),
                Err(error) => {
                    tracing::warn!(code = error.code(), "a run host could not be reached");
                    return Ok(None);
                }
            }
            let Some(host) = self.host.clone() else { return Ok(None) };
            match host.probe(probe.clone()).await {
                Ok(Ok(_)) => return Ok(Some(host)),
                Ok(Err(error)) if refuses_to_serve(&error) => return Ok(None),
                Ok(Err(error)) => return Err(error),
                Err(error) => {
                    self.host = None;
                    if !reused {
                        tracing::warn!(code = error.code(), "a run host did not answer");
                        return Ok(None);
                    }
                }
            }
        }
    }

    async fn ask(
        &mut self,
        common: &Path,
        operation: AgentRunOperation,
    ) -> Result<Option<(Arc<RunHost>, AgentRunResult)>> {
        if Instant::now() >= self.search_at {
            self.search(common).await?;
        }
        let Some(host) = self.host.clone() else { return Ok(None) };
        let answered = tokio::time::timeout(OWNER_LOG_TIMEOUT, host.agent_run(operation))
            .await
            .map_err(|_| Error::RemoteSessionUnavailable)??;
        Ok(Some((host, answered)))
    }

    fn search_later(&mut self) {
        self.host = None;
        self.search_at = Instant::now() + OWNER_SEARCH_INTERVAL;
    }

    async fn log(
        &mut self,
        common: &Path,
        run_id: AgentRunId,
        after: Option<AgentRunLogCursor>,
    ) -> Result<Option<AgentRunLog>> {
        match self.ask(common, AgentRunOperation::Log { run_id, after }).await? {
            Some((_, AgentRunResult::Log(log))) => Ok(log),
            Some(_) => Err(mismatch()),
            None => Ok(None),
        }
    }

    async fn waiting_tool_calls(
        &mut self,
        common: &Path,
        companion: bool,
    ) -> Result<Vec<HostedToolCall>> {
        let operation = if companion {
            AgentRunOperation::CompanionWaitingToolCalls
        } else {
            AgentRunOperation::WaitingToolCalls
        };
        match self.ask(common, operation).await? {
            Some((host, AgentRunResult::WaitingToolCalls(calls))) => Ok(calls
                .into_iter()
                .map(|call| HostedToolCall::elsewhere(call, Arc::clone(&host)))
                .collect()),
            Some(_) => Err(mismatch()),
            None => Ok(Vec::new()),
        }
    }
}

pub struct RunOwner {
    common: PathBuf,
    links: Mutex<[OwnerLink; 2]>,
}

impl RunOwner {
    pub async fn serving(&self, probe: &RepositoryOperation) -> Result<Option<Arc<RunHost>>> {
        let mut links = self.links.lock().await;
        let mut held_back = None;
        for link in links.iter_mut() {
            match link.serving(&self.common, probe).await {
                Ok(Some(host)) => return Ok(Some(host)),
                Ok(None) => {}
                Err(error) => {
                    held_back.get_or_insert(error);
                }
            }
        }
        held_back.map_or(Ok(None), Err)
    }

    pub async fn log(
        &self,
        run_id: AgentRunId,
        after: Option<AgentRunLogCursor>,
    ) -> Option<AgentRunLog> {
        let mut links = tokio::time::timeout(OWNER_TURN_TIMEOUT, self.links.lock()).await.ok()?;
        for link in links.iter_mut() {
            match link.log(&self.common, run_id, after).await {
                Ok(None) => {}
                Ok(log) => return log,
                Err(error) => {
                    tracing::warn!(code = error.code(), "live output of a run host is unavailable");
                    link.search_later();
                }
            }
        }
        None
    }

    pub async fn waiting_tool_calls(&self) -> Result<Vec<HostedToolCall>> {
        self.read_waiting_tool_calls(false).await
    }

    pub async fn companion_waiting_tool_calls(&self) -> Result<Vec<HostedToolCall>> {
        self.read_waiting_tool_calls(true).await
    }

    async fn read_waiting_tool_calls(&self, companion: bool) -> Result<Vec<HostedToolCall>> {
        let mut links = tokio::time::timeout(OWNER_TURN_TIMEOUT, self.links.lock())
            .await
            .map_err(|_| Error::RemoteSessionUnavailable)?;
        let mut waiting = Vec::new();
        let mut held_back = None;
        for link in links.iter_mut() {
            match link.waiting_tool_calls(&self.common, companion).await {
                Ok(calls) => waiting.extend(calls),
                Err(error) => {
                    link.search_later();
                    held_back.get_or_insert(error);
                }
            }
        }
        match held_back {
            Some(error) if waiting.is_empty() => Err(error),
            _ => Ok(waiting),
        }
    }
}

#[derive(Default)]
pub struct RunOwners(Mutex<BTreeMap<PathBuf, Weak<RunOwner>>>);

impl RunOwners {
    pub async fn shared(&self, common: &Path) -> Arc<RunOwner> {
        let mut owners = self.0.lock().await;
        if let Some(owner) = owners.get(common).and_then(Weak::upgrade) {
            return owner;
        }
        owners.retain(|_, owner| owner.strong_count() > 0);
        let links = [OwnerKind::Configured, OwnerKind::Separate].map(OwnerLink::new);
        let owner = Arc::new(RunOwner { common: common.to_path_buf(), links: Mutex::new(links) });
        owners.insert(common.to_path_buf(), Arc::downgrade(&owner));
        owner
    }
}

async fn common_directory(services: &RunServices, run_id: AgentRunId) -> Result<PathBuf> {
    Ok(PathBuf::from(services.get(run_id).await?.repository_id))
}

async fn settled_by_owner(
    services: &RunServices,
    run_id: AgentRunId,
    revision: u64,
    outcome: Result<AgentRun>,
    operation: impl FnOnce(u64) -> AgentRunOperation,
    admitted: impl Fn(u64) -> Result<()>,
) -> Result<AgentRun> {
    match &outcome {
        Err(Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } }) => {
            let common = common_directory(services, run_id).await?;
            match find(&common).await? {
                Some(host) => {
                    host.control_while(&common, operation(revision), || admitted(revision)).await
                }
                None => outcome,
            }
        }
        Err(Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } }) => {
            let common = common_directory(services, run_id).await?;
            match ensure(&common).await? {
                Some(host) => {
                    let run = services.get(run_id).await?;
                    if matches!(
                        run.state,
                        RunState::Completed | RunState::Failed | RunState::Cancelled
                    ) {
                        return Ok(run);
                    }
                    let revision = run.revision;
                    host.control_while(&common, operation(revision), || admitted(revision)).await
                }
                None => outcome,
            }
        }
        _ => outcome,
    }
}

pub async fn current_output(services: &RunServices, run_id: AgentRunId) -> Result<RunOutputRead> {
    let read = services.current_output(run_id).await?;
    if read != RunOutputRead::Working(None) {
        return Ok(read);
    }
    let common = common_directory(services, run_id).await?;
    let operation = AgentRunOperation::ReadOutput { run_id };
    let unowned = AgentRunResult::Log(None);
    let Some(host) = owner_elsewhere(&common, &operation, Ok(&unowned)).await? else {
        return Ok(read);
    };
    match host.agent_run(operation).await? {
        AgentRunResult::Log(log) => Ok(RunOutputRead::Working(log)),
        AgentRunResult::Output(output) => Ok(RunOutputRead::Finished(output)),
        _ => Err(mismatch()),
    }
}

pub async fn pause(
    services: &RunServices,
    run_id: AgentRunId,
    revision: u64,
    admitted: impl Fn(u64) -> Result<()>,
) -> Result<AgentRun> {
    let outcome = services.pause(run_id, revision).await;
    let operation = |revision| AgentRunOperation::Pause { run_id, revision, expected_fence: None };
    settled_by_owner(services, run_id, revision, outcome, operation, admitted).await
}

pub async fn resume(
    services: &RunServices,
    run_id: AgentRunId,
    revision: u64,
    admitted: impl Fn(u64) -> Result<()>,
) -> Result<AgentRun> {
    if !services.permits_run(run_id)? {
        let common = common_directory(services, run_id).await?;
        if let Some(host) = ensure(&common).await? {
            let operation = AgentRunOperation::Resume { run_id, revision, expected_fence: None };
            return host.control_while(&common, operation, || admitted(revision)).await;
        }
    }
    admitted(revision)?;
    services.resume(run_id, revision).await
}

pub async fn finish(
    services: &RunServices,
    run_id: AgentRunId,
    revision: u64,
    admitted: impl Fn(u64) -> Result<()>,
) -> Result<AgentRun> {
    let outcome = services.finish(run_id, revision).await;
    let operation = |revision| AgentRunOperation::Finish { run_id, revision, expected_fence: None };
    settled_by_owner(services, run_id, revision, outcome, operation, admitted).await
}

pub async fn cancel(
    services: &RunServices,
    run_id: AgentRunId,
    revision: u64,
    admitted: impl Fn(u64) -> Result<()>,
) -> Result<AgentRun> {
    let outcome = services.cancel(run_id, revision).await;
    let operation = |revision| AgentRunOperation::Cancel { run_id, revision, expected_fence: None };
    settled_by_owner(services, run_id, revision, outcome, operation, admitted).await
}

async fn configured_host(common: &Path) -> Result<Option<RunHost>> {
    let RuntimeBase::Candidates { daemons, .. } =
        runtime_candidates(&runtime_base()).map_err(RuntimeFault::into_error)?
    else {
        return Ok(None);
    };
    for runtime in daemons {
        if !matches!(private_runtime_directory(&runtime), Ok(true)) {
            continue;
        }
        match session(&runtime).await {
            Ok(Some(client)) => {
                let served = client.repository_grants().repositories.iter().find(|repository| {
                    engine_git::repository_metadata(&repository.repository_path)
                        .is_ok_and(|metadata| metadata.common() == common)
                });
                if let Some(repository) = served {
                    if !held_by_local_daemon(&runtime).map_err(RuntimeFault::into_error)? {
                        continue;
                    }
                    let grant = repository.grant_id.clone();
                    let repository_path = repository.repository_path.clone();
                    return Ok(Some(RunHost { client, grant, repository_path }));
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!("{CONFIGURED_HOST_SKIPPED}: {error}"),
        }
    }
    Ok(None)
}

pub async fn stop(common: &Path) -> Result<Option<i32>> {
    let Some(runtime) = private_run_host_directory(common)? else { return Ok(None) };
    let Some(process) = signal_host(&runtime, libc::SIGTERM).await? else { return Ok(None) };
    if wait_until_gone(&runtime, STOP_TIMEOUT).await? {
        Ok(Some(process))
    } else {
        Err(Error::AgentRunHostStop { process })
    }
}

async fn session(runtime: &Path) -> Result<Option<RunHostClient>> {
    let SocketProbe::Live(stream) = probe_host(runtime).await? else { return Ok(None) };
    let process = host_process(&stream)?;
    let secret = AuthSecret::from_bytes(read_token(&runtime.join(TOKEN_NAME))?);
    let connecting = RunHostClient::connect_private_stream(
        stream,
        &secret,
        client_hello()?,
        TransportLimits::default(),
    );
    let client = tokio::time::timeout(DISCOVERY_TIMEOUT, connecting)
        .await
        .map_err(|_| Error::RemoteSessionUnavailable)?
        .map_err(|error| match error {
            Error::RemoteProtocolVersionMismatch { server_version, client_version }
                if server_version < client_version =>
            {
                Error::AgentRunHostOutdated { process, server_version }
            }
            error => error,
        })?;
    Ok(Some(client))
}

pub async fn connect(common: &Path) -> Result<Option<RunHost>> {
    let Some(runtime) = private_run_host_directory(common)? else { return Ok(None) };
    let Some(client) = session(&runtime).await? else { return Ok(None) };
    let [repository] = client.repository_grants().repositories.as_slice() else {
        return Err(Error::RepositoryNotInSession { path: None });
    };
    let grant = repository.grant_id.clone();
    let repository_path = repository.repository_path.clone();
    Ok(Some(RunHost { client, grant, repository_path }))
}

async fn probe_host(runtime: &Path) -> Result<SocketProbe> {
    probe_socket(&runtime.join(SOCKET_NAME)).await.map_err(RuntimeFault::into_error)
}

fn host_process(stream: &UnixStream) -> Result<i32> {
    stream.peer_cred().ok().and_then(|peer| peer.pid()).ok_or(Error::RemoteSessionUnavailable)
}

async fn signal_host(runtime: &Path, signal: libc::c_int) -> Result<Option<i32>> {
    let SocketProbe::Live(stream) = probe_host(runtime).await? else { return Ok(None) };
    let process = host_process(&stream)?;
    if unsafe { libc::kill(process, signal) } == 0 {
        return Ok(Some(process));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(None);
    }
    Err(Error::Repo {
        operation: SIGNAL_OPERATION,
        path: Some(runtime.to_path_buf()),
        detail: error.to_string(),
    })
}

async fn wait_until_gone(runtime: &Path, limit: Duration) -> Result<bool> {
    let deadline = Instant::now() + limit;
    loop {
        if matches!(probe_host(runtime).await?, SocketProbe::Absent) && unowned(runtime)? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(FINISH_POLL).await;
    }
}

async fn connect_retired(common: &Path, wait: bool) -> Result<Option<RunHost>> {
    match connect_retiring(common).await {
        Err(Error::AgentRunHostOutdated { server_version, .. })
            if wait && server_version >= FINISH_SIGNAL_PROTOCOL =>
        {
            let runtime = run_host_directory(common);
            wait_until_gone(&runtime, FINISH_GRACE).await?;
            connect(common).await
        }
        contacted => contacted,
    }
}

pub async fn ensure_after_outdated(
    common: &Path,
    waiting: impl Fn(&Error),
) -> Result<Option<RunHost>> {
    let mut announced = false;
    loop {
        match ensure(common).await {
            Err(outdated @ Error::AgentRunHostOutdated { .. }) => {
                if !announced {
                    waiting(&outdated);
                    announced = true;
                }
                wait_until_gone(&run_host_directory(common), FINISH_WAIT_ROUND).await?;
            }
            settled => return settled,
        }
    }
}

pub async fn ensure(common: &Path) -> Result<Option<RunHost>> {
    ensure_with_retirement(common, true).await
}

pub async fn recover(common: &Path) -> Result<Option<RunHost>> {
    ensure_with_retirement(common, false).await
}

async fn ensure_with_retirement(common: &Path, wait: bool) -> Result<Option<RunHost>> {
    let found = match configured_host(common).await? {
        Some(host) => Some(host),
        None => connect_retired(common, wait).await?,
    };
    let deadline = Instant::now() + START_TIMEOUT;
    if let Some(host) = found {
        return host.ready(deadline).await.map(Some);
    }
    let Some(daemon) = run_blocking(START_OPERATION, find_daemon).await? else {
        return Ok(None);
    };
    let runtime = run_host_directory(common);
    let log = run_host_companion(&runtime, LOG_EXTENSION).map_err(RuntimeFault::into_error)?;
    let environment = run_blocking(START_OPERATION, host_environment).await?;
    let _lock = start_lock(&runtime).await?;
    let launch = Launch { common: common.to_path_buf(), runtime, log, environment };
    launch.run(daemon, deadline).await.map(Some)
}

fn host_environment() -> Result<Vec<(OsString, OsString)>> {
    let store = store::open_peer_sql_store(&app_data_dir()?)?;
    let configured = store::load_local_task_launch_override(&store)?;
    let allowed = |name: &str| {
        let caller = CALLER_VARIABLES.contains(&name)
            || LEASE_VARIABLE_PREFIXES.iter().any(|prefix| name.starts_with(prefix));
        !caller
            && (HOST_VARIABLES.contains(&name)
                || name.starts_with(PRODUCT_VARIABLE_PREFIX)
                || configured
                    .iter()
                    .flat_map(|profile| &profile.environment_allowlist)
                    .any(|listed| listed == name))
    };
    Ok(shared_types::child_environment::inherited()
        .into_iter()
        .filter(|(name, _)| name.to_str().is_some_and(allowed))
        .collect())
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

fn unowned(runtime: &Path) -> Result<bool> {
    if !private_runtime_directory(runtime).map_err(RuntimeFault::into_error)? {
        return Ok(true);
    }
    match std::fs::File::open(runtime.join(TOKEN_NAME)) {
        Ok(token) => match token.try_lock() {
            Ok(()) => Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => Ok(false),
            Err(std::fs::TryLockError::Error(error)) => Err(file_error(runtime, &error)),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        Err(error) => Err(file_error(runtime, &error)),
    }
}

fn remove_unowned(runtime: &Path) -> Result<bool> {
    if !unowned(runtime)? {
        return Ok(false);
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

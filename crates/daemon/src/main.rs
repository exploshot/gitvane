#![cfg(unix)]
mod build_window_tick;
mod config;
mod host_transport;
mod owned_runtime;
mod owner_channel;
mod prepare_bootstrap;
#[cfg(feature = "test-support")]
#[path = "../tests/support/daemon_guest_probe.rs"]
mod test_guest_probe;
#[cfg(feature = "test-support")]
#[path = "../tests/support/daemon_worker_backend.rs"]
mod test_worker_backend;
mod worker_backend;
mod worker_catalog;

use daemon_binding::{AgentRunHost, DaemonReadBinding, WorkerHost};
use providers_remote::{
    APPARMOR_PROFILE_LABEL, APPARMOR_REFUSAL_EXIT, APPARMOR_REFUSAL_MARKER, APPARMOR_REQUIRED_ENV,
    AuthSecret, DAEMON_READY_LINE, DAEMON_READY_NONCE_ENV, DAEMON_READY_NONCE_HEX_BYTES,
    OWNED_DATA_BUSY_EXIT, OWNED_DATA_BUSY_MARKER, RemoteServer, TransportLimits, daemon_ready_line,
};
use shared_errors::{Error, Result, RunHostUnavailableReason};
use shared_types::daemon_probe::{
    DAEMON_PROBE_PRODUCT, DAEMON_PROBE_SCHEMA_VERSION, DaemonProbeIdentity, MAX_DAEMON_PROBE_BYTES,
};
use shared_types::remote_protocol::{ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteIncarnationId};
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::net::UnixListener;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::task::JoinSet;
use workspace_runtime::agent_bus::{BusReconcileReport, BusService};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::agent_tooling::{
    AgentToolingService, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::daemon_runtime::{FINISH_SIGNAL, HostLifetime, SERVE_LOCAL_ARGUMENT};
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::history_index::{HistoryIndexService, IndexProgress};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const OWNED_ARGUMENT: &str = "--serve-owned";
const PREPARE_ARGUMENT: &str = "--prepare-bootstrap";
const PROBE_ARGUMENT: &str = "--probe";
const VERSION_ARGUMENT: &str = "--version";
const MAX_AGENT_WORKERS: usize = 4;
const MAX_CONNECTIONS: usize = 32;
const IDLE_CHECK_FAILED: &str = "local run host could not check for running work";
const SOCKET_MODE: u32 = 0o600;
const APP_DATA_MODE: u32 = 0o700;
const APP_DATA_MODE_BITS: u32 = 0o7777;
const FAILED: &str = "GitVane daemon refused startup or shutdown";
const INVALID: &str = "daemon configuration or lifecycle is invalid";
const BUS_RECONCILER_UNAVAILABLE: &str = "agent bus cross-process reconciler unavailable";
const BUS_RECONCILE_RETRYING: &str = "agent bus cross-process reconcile failed, retrying";
const ID_BYTES: usize = 16;
const HEX: &[u8; 16] = b"0123456789abcdef";
const APP_DATA_METADATA_FAILED: &str = "inspect daemon app data directory";
const MICRO_VM_ISOLATION_UNAVAILABLE: &str = "agent run microVM isolation unavailable";
#[cfg(feature = "test-support")]
const TEST_LOCAL_TASK_PROFILE_MARKER_ENV: &str = "GITVANE_TEST_LOCAL_TASK_PROFILE_MARKER";
#[cfg(feature = "test-support")]
const TEST_LOCAL_TASK_PROFILE_MARKER_FILE: &str = "test-local-task-profile";
#[cfg(feature = "test-support")]
const TEST_LOCAL_TASK_GUEST_MARKER_FILE: &str = "test-local-task-guest-profile";

const APPARMOR_CURRENT: &str = "/proc/self/attr/current";
const APPARMOR_PROFILE: &str = "gitvane";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServeMode {
    Configured,
    Local,
    Owned,
}

impl ServeMode {
    fn owned(self) -> bool {
        self == Self::Owned
    }

    fn removes_runtime(self) -> bool {
        self != Self::Configured
    }
}

fn worker_backend(config_directory: &Path, owned: bool) -> Arc<dyn agents::ContainedWorkerBackend> {
    Arc::new(worker_backend::LazyWorkerBackend::new(config_directory.to_owned(), owned))
}

fn worker_bundle(
    config_directory: &Path,
    owned: bool,
) -> shared_errors::Result<workspace_runtime::agent_run_microvm::MicroVmBundle> {
    let resources =
        packaged_resource_directory(owned)?.ok_or(shared_errors::Error::MicroVmRefused {
            stage: shared_errors::MicroVmStage::Artifact,
            reason: shared_errors::MicroVmRefusal::GuestLayerUnavailable,
        })?;
    let data = daemon_data_directory(config_directory, owned)?;
    workspace_runtime::agent_run_microvm::MicroVmBundle::locate(&resources, &data)
}

fn daemon_data_directory(config_directory: &Path, owned: bool) -> Result<PathBuf> {
    workspace_runtime::app_data::run_data_directory(owned, || {
        runtime_data_directory(config_directory)
    })
}

fn runtime_data_directory(config_directory: &Path) -> Result<PathBuf> {
    let parent = config_directory.parent().ok_or(shared_errors::Error::MicroVmRefused {
        stage: shared_errors::MicroVmStage::Artifact,
        reason: shared_errors::MicroVmRefusal::UnsafeWorktree,
    })?;
    let data = parent.join(store::OWNED_REMOTE_DATA_DIRECTORY);
    let metadata = std::fs::symlink_metadata(&data).map_err(|error| shared_errors::Error::Ipc {
        detail: format!("{APP_DATA_METADATA_FAILED} {}: {error}", data.display()),
    })?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & APP_DATA_MODE_BITS != APP_DATA_MODE
    {
        return Err(shared_errors::Error::MicroVmRefused {
            stage: shared_errors::MicroVmStage::Artifact,
            reason: shared_errors::MicroVmRefusal::UnsafeWorktree,
        });
    }
    Ok(data)
}

fn packaged_resource_directory(owned: bool) -> Result<Option<PathBuf>> {
    if owned {
        return Ok(gitvane_core::agent_run_setup::owned_daemon_resource_directory());
    }
    gitvane_core::agent_run_setup::discover_daemon_resource_directory()
}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|argument| argument == OWNED_ARGUMENT)
        && let Err(error) = verify_required_profile()
    {
        launch_refusal(APPARMOR_REFUSAL_MARKER, APPARMOR_REFUSAL_EXIT, error);
    }
    let preparing = std::env::args_os().nth(1).is_some_and(|argument| argument == PREPARE_ARGUMENT);
    let failure_marker =
        if preparing { shared_errors::DAEMON_BOOTSTRAP_REFUSAL_MARKER } else { FAILED };
    if let Err(error) = unsafe { git_engine::network_timeouts::configure_network_timeouts() } {
        eprintln!("{failure_marker}: {error}");
        std::process::exit(1);
    }
    if preparing {
        if let Err(error) = run_preparation() {
            eprintln!("{failure_marker}: {error}");
            std::process::exit(1);
        }
        return;
    }
    match run() {
        Ok(()) => {}
        Err(error) if owned_data_busy(&error) => {
            launch_refusal(OWNED_DATA_BUSY_MARKER, OWNED_DATA_BUSY_EXIT, error)
        }
        Err(error) => {
            eprintln!("{FAILED}: {error}");
            std::process::exit(1);
        }
    }
}
fn owned_data_busy(error: &shared_errors::DaemonBootstrapError) -> bool {
    match error {
        shared_errors::DaemonBootstrapError::OwnedRemoteDataBusy => true,
        shared_errors::DaemonBootstrapError::CleanupFailed { primary, .. } => {
            owned_data_busy(primary)
        }
        _ => false,
    }
}
fn verify_required_profile() -> std::result::Result<(), shared_errors::RemoteConnectError> {
    let required = match std::env::var(APPARMOR_REQUIRED_ENV) {
        Ok(required) => required,
        Err(std::env::VarError::NotPresent) => return Ok(()),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(shared_errors::RemoteConnectError::AppArmorProfileUnavailable {
                profile: APPARMOR_PROFILE,
                cause: shared_errors::AppArmorCause::ProfileNotLoaded,
            });
        }
    };
    let unavailable = || shared_errors::RemoteConnectError::AppArmorProfileUnavailable {
        profile: APPARMOR_PROFILE,
        cause: shared_errors::AppArmorCause::ProfileNotLoaded,
    };
    if required != APPARMOR_PROFILE_LABEL {
        return Err(unavailable());
    }
    let current = std::fs::read_to_string(APPARMOR_CURRENT).map_err(|_| unavailable())?;
    if current.trim_end() != APPARMOR_PROFILE_LABEL {
        return Err(unavailable());
    }
    Ok(())
}
fn launch_refusal(marker: &str, exit: i32, error: impl std::fmt::Display) -> ! {
    match std::env::var(DAEMON_READY_NONCE_ENV) {
        Ok(nonce)
            if nonce.len() == DAEMON_READY_NONCE_HEX_BYTES
                && nonce
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) =>
        {
            eprintln!("{marker} {nonce}");
        }
        Ok(_) | Err(_) => eprintln!("{FAILED}: invalid readiness nonce"),
    }
    eprintln!("{FAILED}: {error}");
    std::process::exit(exit)
}
fn run_preparation() -> std::result::Result<(), shared_errors::DaemonBootstrapError> {
    if std::env::args_os().nth(2).is_some() {
        return Err(shared_errors::DaemonBootstrapError::InvalidMessage);
    }
    prepare_bootstrap::run()
}
fn run() -> owned_runtime::Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let argument = arguments.next().ok_or(shared_errors::DaemonBootstrapError::InvalidMessage)?;
    if argument == OWNED_ARGUMENT || argument == SERVE_LOCAL_ARGUMENT {
        let path = arguments.next().ok_or(shared_errors::DaemonBootstrapError::InvalidMessage)?;
        if arguments.next().is_some() {
            return Err(shared_errors::DaemonBootstrapError::InvalidMessage);
        }
        if argument == OWNED_ARGUMENT {
            return serve(PathBuf::from(path), ServeMode::Owned);
        }
        rustix::process::setsid()
            .map_err(|error| owned_runtime::io("detach_terminal", error.into()))?;
        return serve(PathBuf::from(path), ServeMode::Local);
    }
    if arguments.next().is_some() {
        return Err(shared_errors::DaemonBootstrapError::InvalidMessage);
    }
    if argument == PROBE_ARGUMENT {
        return write_probe().map_err(owned_runtime::lifecycle);
    }
    if argument == VERSION_ARGUMENT {
        return write_version().map_err(owned_runtime::lifecycle);
    }
    serve(PathBuf::from(argument), ServeMode::Configured)
}
fn write_version() -> Result<()> {
    writeln!(
        std::io::stdout().lock(),
        "{}",
        gitvane_core::build_identity::version_label(option_env!("GITVANE_BUILD_COMMIT"))
    )
    .map_err(|_| invalid())
}
fn write_probe() -> Result<()> {
    let identity = DaemonProbeIdentity {
        schema_version: DAEMON_PROBE_SCHEMA_VERSION,
        product: DAEMON_PROBE_PRODUCT.to_owned(),
        binary_version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol_version: REMOTE_PROTOCOL_VERSION,
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
    };
    if !identity.is_valid() {
        return Err(invalid());
    }
    let mut encoded = serde_json::to_vec(&identity).map_err(|_| invalid())?;
    encoded.push(b'\n');
    if encoded.len() > MAX_DAEMON_PROBE_BYTES {
        return Err(invalid());
    }
    std::io::stdout().lock().write_all(&encoded).map_err(|_| invalid())
}
fn serve(path: PathBuf, mode: ServeMode) -> owned_runtime::Result<()> {
    let owned = mode.owned();
    let input =
        if owned { Some(owner_channel::OwnerChannel::retain(std::io::stdin())?) } else { None };
    let mut runtime = owned_runtime::Runtime::claim(&path, mode.removes_runtime())?;
    let startup = (|| -> owned_runtime::Result<_> {
        if owned {
            runtime.claim_data()?;
        }
        runtime.inherit_data_lock_into_runtime_children()?;
        let credentials = Arc::new(host_transport::prepare()?);
        let workers = worker_catalog::host()?
            .with_contained_backend(worker_backend(&runtime.config.path, owned));
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| owned_runtime::io("server_executor", error))?;
        let stop = {
            let _entered = executor.enter();
            owner_channel::Stop::open(input)?
        };
        Ok((credentials, workers, executor, stop))
    })();
    let (credentials, workers, executor, mut stop) = match startup {
        Ok(startup) => startup,
        Err(error) => return runtime.finish(Err(error)),
    };
    let outcome =
        executor.block_on(serve_claimed(&mut runtime, &mut stop, mode, workers, credentials));
    drop(stop);
    finish_serving(runtime, executor, outcome)
}
fn finish_serving(
    runtime: owned_runtime::Runtime,
    executor: tokio::runtime::Runtime,
    outcome: owned_runtime::Result<()>,
) -> owned_runtime::Result<()> {
    drop(executor);
    runtime.finish(outcome)
}
async fn serve_claimed(
    runtime: &mut owned_runtime::Runtime,
    stop: &mut owner_channel::Stop,
    mode: ServeMode,
    workers: WorkerHost,
    credentials: Arc<dyn git_engine::CredentialSource>,
) -> owned_runtime::Result<()> {
    let owned = mode.owned();
    if stop.checkpoint().await? {
        return Ok(());
    }
    let config = &runtime.config;
    let setup = (|| -> Result<_> {
        let scope = Arc::new(RepositoryScope::default());
        let mut repositories = Vec::new();
        let mut unique = BTreeSet::new();
        for repository in &config.repositories {
            let label = ProtocolText::try_from(repository.label.clone())?;
            if !repository.path.is_absolute() {
                return Err(invalid());
            }
            let canonical = std::fs::canonicalize(&repository.path).map_err(|_| invalid())?;
            if !unique.insert(canonical.clone()) {
                return Err(invalid());
            }
            scope.grant_repository_identity(
                repository_identity_from_directory(&canonical)?,
                &canonical,
                GrantSource::HostConfiguration,
            )?;
            repositories.push((label, Arc::new(scope.admit(&repository.path)?)));
        }
        let scheduler = GitScheduler::new(Default::default())?;
        let cache_database = if mode.removes_runtime() {
            Arc::new(store::open_in_memory()?)
        } else {
            let instance = store::CacheInstance::daemon()?;
            let (database, _) = store::open_cache_store(&config.path, &instance)?;
            Arc::new(database)
        };
        let graph_cache = GraphCacheService::new(Arc::clone(&cache_database))?;
        let graph_cache = Arc::new(if mode.removes_runtime() {
            graph_cache
        } else {
            graph_cache.with_cache_engine(Arc::new(store::open_cache_engine(&config.path)?))
        });
        let history_index = Arc::new(HistoryIndexService::new(
            cache_database,
            Arc::clone(&scope),
            scheduler.clone(),
            tokio::runtime::Handle::try_current().map_err(|_| invalid())?,
            Arc::new(discard_index_progress),
        ));
        let services = ReadServices {
            remote_credentials: Some(Arc::clone(&credentials)),
            graph_cache: Some(Arc::clone(&graph_cache)),
            graph_pages: Some(Arc::new(Mutex::new(git_engine::GraphPageStore::new(
                git_engine::GraphPageLimits::default(),
            )?))),
            history_index: Some(Arc::clone(&history_index)),
            review_store: Some(workspace_runtime::reads::ReviewStoreSource::on_demand({
                let config_directory = config.path.clone();
                move || {
                    let data_dir = daemon_data_directory(&config_directory, owned)?;
                    store::open_peer_sql_store(&data_dir).map(Arc::new)
                }
            })),
            code_index: Some(Arc::new(CodeIndexService::new(daemon_data_directory(
                &config.path,
                owned,
            )))),
        };
        let leases = Arc::new(
            agents::LeaseService::new(MAX_AGENT_WORKERS, Arc::new(agents::SystemLeaseClock))
                .map_err(|_| invalid())?,
        );
        Ok((scope, scheduler, services, leases, repositories, graph_cache, history_index))
    })()
    .map_err(owned_runtime::lifecycle)?;
    let (scope, scheduler, services, leases, repositories, graph_cache, history_index) = setup;
    let store_config_directory = runtime.config.path.clone();
    let run_host = Arc::new(AgentRunHost::new());
    let run_host_task = tokio::spawn(recover_agent_run_host(
        Arc::clone(&run_host),
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&leases),
        runtime.config.path.clone(),
        owned,
    ));
    let binding = match DaemonReadBinding::with_repositories_and_watches(
        scope,
        scheduler,
        services,
        leases,
        daemon_data_directory(&store_config_directory, owned),
        repositories,
    ) {
        Ok(binding) => {
            let binding = binding
                .with_worker_host(workers)
                .with_transport_credentials(credentials)
                .with_preview_mapping_opener(move || {
                    let data_dir = daemon_data_directory(&store_config_directory, owned)?;
                    store::open_peer_sql_store(&data_dir).map(Arc::new)
                })
                .with_agent_run_host(run_host);
            match graph_cache.cache_engine() {
                Some(engine) => binding.with_engine_commits(engine.subscribe()),
                None => binding,
            }
        }
        Err(primary) => {
            run_host_task.abort();
            let stopped = join_history_index(&history_index).await;
            return owned_runtime::combine(
                Err(owned_runtime::lifecycle(primary)),
                owned_runtime::combine(
                    stopped,
                    graph_cache.shutdown().map_err(owned_runtime::lifecycle),
                ),
            );
        }
    };
    runtime.work_started();
    let mut connections = JoinSet::new();
    let build_window_task = tokio::spawn(build_window_tick::run(binding.clone()));
    let outcome = serve_listener(runtime, &binding, &mut connections, stop, mode).await;
    build_window_task.abort();
    run_host_task.abort();
    let connections_drained = owned_runtime::abort_and_join_connections(&mut connections).await;
    let drained = binding.shutdown_and_drain().await.map_err(owned_runtime::lifecycle);
    let index_joined = join_history_index(&history_index).await;
    let cache_drained = graph_cache.shutdown().map_err(owned_runtime::lifecycle);
    if index_joined.is_ok()
        && drained.is_ok()
        && cache_drained.is_ok()
        && connections_drained.is_ok()
    {
        runtime.work_drained();
    }
    owned_runtime::combine(
        outcome,
        owned_runtime::combine(
            index_joined,
            owned_runtime::combine(
                drained,
                owned_runtime::combine(cache_drained, connections_drained),
            ),
        ),
    )
}

async fn recover_agent_run_host(
    host: Arc<AgentRunHost>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    leases: Arc<agents::LeaseService>,
    config_directory: PathBuf,
    owned: bool,
) {
    if let Err(error) = host
        .recover(
            || {
                let scope = Arc::clone(&scope);
                let scheduler = scheduler.clone();
                let leases = Arc::clone(&leases);
                let config_directory = config_directory.clone();
                async move {
                    initialize_agent_runs(scope, scheduler, leases, &config_directory, owned).await
                }
            },
            |error| eprintln!("agent run host unavailable: {error}"),
        )
        .await
    {
        eprintln!("agent run host unavailable: {error}");
        return;
    }
    if let Err(error) = reconcile_peer_commits(&host).await {
        eprintln!("{BUS_RECONCILER_UNAVAILABLE}: {error}");
    }
}

async fn reconcile_peer_commits(host: &AgentRunHost) -> Result<()> {
    let (services, _) = host.current()?;
    let bus = services.bus().ok_or(Error::AgentRunHostUnavailable {
        reason: RunHostUnavailableReason::InitializationFailed,
    })?;
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    let report: BusReconcileReport =
        Arc::new(|error: &Error| eprintln!("{BUS_RECONCILE_RETRYING}: {error}"));
    bus.run_cross_process_reconciler(stopped, &report).await
}

async fn initialize_agent_runs(
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    leases: Arc<agents::LeaseService>,
    config_directory: &Path,
    owned: bool,
) -> Result<(Arc<RunServices>, Arc<store::SqlStore>)> {
    let app_data_dir = daemon_data_directory(config_directory, owned)?;
    let store = Arc::new(store::open_cli_bus_sql_store(&app_data_dir)?);
    let bus = BusService::new(store.bus()?);
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    let tooling = AgentToolingService::new(Arc::clone(&scope), Arc::clone(&store), source);
    let host = Arc::new(agent_mcp::run_host::SharedMcpHost::new(
        tooling.tooling(),
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&store),
        Some(bus.clone()),
        Arc::new(CodeIndexService::new(app_data_dir.clone())),
    ));
    let (services, _) = gitvane_core::agent_run_setup::initialize_run_services(
        Arc::clone(&store),
        &app_data_dir,
        packaged_resource_directory(owned),
        scope,
        scheduler,
        leases,
        gitvane_core::agent_run_setup::RunServiceIntegrations {
            mcp_host: host,
            bus: Some(bus),
            isolation_probe: {
                #[cfg(feature = "test-support")]
                {
                    test_guest_probe::from_environment()?
                }
                #[cfg(not(feature = "test-support"))]
                {
                    None
                }
            },
        },
    )?;
    let services = Arc::new(services.as_ref().clone().with_granted_scope());
    #[cfg(feature = "test-support")]
    if std::env::var_os(TEST_LOCAL_TASK_PROFILE_MARKER_ENV).is_some() {
        let resolution = match services
            .isolation_status_for(shared_types::agent_runtime::RunKind::LocalTask, None)?
        {
            (None, Some(refusal)) => refusal.to_string(),
            _ => services.resolved_guest_run_launch(shared_types::AgentCli::Codex)?.profile.program,
        };
        std::fs::write(app_data_dir.join(TEST_LOCAL_TASK_PROFILE_MARKER_FILE), resolution)
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        let guest_profile = match services.resolved_guest_run_launch(shared_types::AgentCli::Codex)
        {
            Ok(launch) => launch.profile.program,
            Err(Error::MicroVmRefused { reason, .. }) => reason.to_string(),
            Err(error) => return Err(error),
        };
        std::fs::write(app_data_dir.join(TEST_LOCAL_TASK_GUEST_MARKER_FILE), guest_profile)
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
    }
    services.reconcile().await?;
    report_micro_vm_refusal(&services);
    Ok((services, store))
}

fn report_micro_vm_refusal(services: &RunServices) {
    if let Some(refusal) = services.recorded_micro_vm_refusal() {
        eprintln!("{MICRO_VM_ISOLATION_UNAVAILABLE}: {refusal}");
    }
}

// see NGG-241
fn discard_index_progress(_: IndexProgress) -> Result<()> {
    Ok(())
}

async fn join_history_index(service: &Arc<HistoryIndexService>) -> owned_runtime::Result<()> {
    let service = Arc::clone(service);
    match tokio::task::spawn_blocking(move || service.shutdown()).await {
        Ok(result) => result.map_err(owned_runtime::lifecycle),
        Err(_) => Err(owned_runtime::lifecycle(invalid())),
    }
}
async fn serve_listener(
    runtime: &mut owned_runtime::Runtime,
    binding: &DaemonReadBinding,
    connections: &mut JoinSet<Result<()>>,
    stop: &mut owner_channel::Stop,
    mode: ServeMode,
) -> owned_runtime::Result<()> {
    if stop.checkpoint().await? {
        return Ok(());
    }
    let server = Arc::new(
        RemoteServer::new(
            binding.clone(),
            AuthSecret::from_bytes(runtime.config.token),
            incarnation().map_err(owned_runtime::lifecycle)?,
            ProtocolText::try_from(env!("CARGO_PKG_VERSION").to_owned())
                .map_err(owned_runtime::lifecycle)?,
            TransportLimits::default(),
        )
        .map_err(owned_runtime::lifecycle)?,
    );
    config::verify_directory(&runtime.config).map_err(owned_runtime::lifecycle)?;
    let finish = signal(SignalKind::from_raw(FINISH_SIGNAL))
        .map_err(|error| owned_runtime::io("signal", error))?;
    let socket = runtime.config.path.join(config::SOCKET_NAME);
    let listener =
        UnixListener::bind(&socket).map_err(|error| owned_runtime::io("bind_socket", error))?;
    runtime.socket_created()?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(SOCKET_MODE))
        .map_err(|error| owned_runtime::io("socket_mode", error))?;
    config::verify_directory(&runtime.config).map_err(owned_runtime::lifecycle)?;
    let mut output = std::io::stdout().lock();
    let ready_line = match std::env::var(DAEMON_READY_NONCE_ENV) {
        Ok(nonce)
            if nonce.len() == DAEMON_READY_NONCE_HEX_BYTES
                && nonce
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) =>
        {
            daemon_ready_line(&nonce)
        }
        Ok(_) => return Err(owned_runtime::lifecycle(invalid())),
        Err(std::env::VarError::NotPresent) => DAEMON_READY_LINE.to_vec(),
        Err(std::env::VarError::NotUnicode(_)) => return Err(owned_runtime::lifecycle(invalid())),
    };
    if stop.checkpoint().await? {
        return Ok(());
    }
    runtime.published()?;
    output.write_all(&ready_line).map_err(|error| owned_runtime::io("ready", error))?;
    output.flush().map_err(|error| owned_runtime::io("ready", error))?;
    let clients = Arc::new(());
    let unused = until_unused(binding, mode, finish, &clients);
    tokio::pin!(unused);
    let outcome = loop {
        tokio::select! {
            result = stop.ended() => break result,
            () = &mut unused => break Ok(()),
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if connections.len() < MAX_CONNECTIONS {
                            let server = Arc::clone(&server);
                            let client = Arc::clone(&clients);
                            connections.spawn(async move {
                                let served = server.serve_private_stream(stream).await;
                                drop(client);
                                served
                            });
                        }
                    },
                    Err(error) => break Err(owned_runtime::io("accept", error)),
                }
            },
            completed = connections.join_next(), if !connections.is_empty() => {
                match completed {
                    Some(Ok(Ok(()))) | None => {}
                    Some(Ok(Err(shared_errors::Error::RemotePeerClosed))) => {}
                    Some(Ok(Err(error))) => eprintln!("{}: {error}", owned_runtime::CONNECTION_FAILED),
                    Some(Err(_)) => break Err(owned_runtime::lifecycle(invalid())),
                }
            },
        }
    };
    drop(listener);
    outcome
}
async fn until_unused(
    binding: &DaemonReadBinding,
    mode: ServeMode,
    mut finish: Signal,
    clients: &Arc<()>,
) {
    if mode != ServeMode::Local {
        return std::future::pending().await;
    }
    let mut lifetime = HostLifetime::default();
    loop {
        tokio::select! {
            Some(()) = finish.recv() => lifetime.finish(),
            () = tokio::time::sleep(lifetime.check_interval()) => {
                let busy = working(binding).await;
                let connected = Arc::strong_count(clients) > 1;
                if lifetime.ends(connected, busy) {
                    return;
                }
            },
        }
    }
}
async fn working(binding: &DaemonReadBinding) -> bool {
    match binding.has_running_work().await {
        Ok(working) => working,
        Err(error) => {
            eprintln!("{IDLE_CHECK_FAILED}: {error}");
            true
        }
    }
}
fn incarnation() -> Result<RemoteIncarnationId> {
    let mut bytes = [0; ID_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| invalid())?;
    let mut text = String::with_capacity(ID_BYTES * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 15) as usize] as char);
    }
    RemoteIncarnationId::try_from(text)
}
fn invalid() -> Error {
    Error::Validation { reason: INVALID.to_owned() }
}

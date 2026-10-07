use crate::agent_run_egress::ProviderSessionGateway;
use crate::model_providers::model_accounts;
use agents::microvm::session::MicroVmRunner;
use agents::{
    AccountPool, ApiKeyLane, CodexLocalProvider, LaneDispatcher, LeaseService, LocalInferenceLane,
    SubscriptionLane, SystemAccountPoolClock,
};
use shared_errors::{ConflictAgentRefusal, Error, Result};
use shared_types::account_registry::AccountRegistry;
use shared_types::agent_runtime::{AgentRun, AgentRunRequest, RunKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const ACCOUNT_POOL_INITIALIZATION_ATTEMPTS: usize = 8;
const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
#[cfg(target_os = "macos")]
const MACOS_EXECUTABLE_DIRECTORY: &str = "MacOS";
#[cfg(target_os = "macos")]
const MACOS_RESOURCE_DIRECTORY: &str = "Resources";
#[cfg(target_os = "macos")]
const MACOS_APP_RESOURCE_DIRECTORY: &str = "Applications/GitVane.app/Contents/Resources";
#[cfg(target_os = "linux")]
const LINUX_RESOURCE_DIRECTORY: &str = "GitVane";

pub fn packaged_cli_resource_directory(
    executable: &Path,
    override_directory: Option<&Path>,
    appdir: Option<&Path>,
    home: Option<&Path>,
    gui_resources: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(directory) = override_directory {
        return Some(directory.to_path_buf());
    }
    let executable_directory = executable.parent()?;
    #[cfg(target_os = "macos")]
    {
        let _ = appdir;
        let adjacent = (executable_directory.file_name()
            == Some(std::ffi::OsStr::new(MACOS_EXECUTABLE_DIRECTORY)))
        .then(|| {
            executable_directory.parent().map(|contents| contents.join(MACOS_RESOURCE_DIRECTORY))
        })
        .flatten();
        let user_installation = home
            .filter(|path| path.is_absolute())
            .map(|path| path.join(MACOS_APP_RESOURCE_DIRECTORY));
        let system_installation = Path::new("/").join(MACOS_APP_RESOURCE_DIRECTORY);
        return [
            adjacent,
            gui_resources.filter(|path| path.is_absolute()).map(Path::to_path_buf),
            user_installation,
            Some(system_installation),
        ]
        .into_iter()
        .flatten()
        .find(|directory| directory.join(GUEST_MANIFEST_PATH).is_file());
    }
    #[cfg(target_os = "linux")]
    {
        let _ = home;
        let adjacent = executable_directory.join("../lib").join(LINUX_RESOURCE_DIRECTORY);
        let app_image = appdir
            .filter(|root| root.is_absolute())
            .map(|root| root.join("usr/lib").join(LINUX_RESOURCE_DIRECTORY));
        let installed = Path::new("/usr/lib").join(LINUX_RESOURCE_DIRECTORY);
        return [
            Some(adjacent),
            app_image,
            gui_resources.filter(|path| path.is_absolute()).map(Path::to_path_buf),
            Some(installed),
        ]
        .into_iter()
        .flatten()
        .find(|directory| directory.join(GUEST_MANIFEST_PATH).is_file());
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (executable_directory, appdir, home, gui_resources);
        None
    }
}

pub fn configured_pool(
    store: &Arc<SqlStore>,
    mut initialize: impl FnMut(&AccountRegistry, String) -> Result<Option<AccountPool>>,
) -> Result<(AccountRegistry, Option<Arc<AccountPool>>)> {
    for _ in 0..ACCOUNT_POOL_INITIALIZATION_ATTEMPTS {
        let (registry, revision) = store.load_configured_account_registry_revision()?;
        if registry.accounts().is_empty() {
            let (_, current_revision) = store.load_configured_account_registry_revision()?;
            if current_revision == revision {
                return Ok((registry, None));
            }
            continue;
        }
        if let Some(pool) = initialize(&registry, revision)? {
            return Ok((registry, Some(Arc::new(pool))));
        }
    }
    Err(Error::AgentRun { reason: shared_errors::AgentRunError::Persistence })
}

pub fn initialize_run_services(
    store: Arc<SqlStore>,
    app_data_dir: &Path,
    resource_dir: Option<&Path>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    leases: Arc<LeaseService>,
    mcp_host: Arc<dyn RunMcpHost>,
    bus: BusService,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let (registry, pool) = configured_pool(&store, |registry, revision| {
        AccountPool::new_durable_at_revision(
            registry,
            model_accounts(registry),
            Arc::new(SystemAccountPoolClock),
            Arc::clone(&store),
            revision,
        )
    })?;
    let launch = RunLaunchConfig::from_host_environment();
    let mut services = if registry.accounts().is_empty() {
        RunServices::new_isolated_no_accounts(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )?
    } else {
        RunServices::new_isolated(
            scope,
            Arc::clone(&store),
            scheduler,
            leases,
            DEFAULT_RUN_CAPACITY,
            launch,
        )?
    }
    .with_mcp_host(mcp_host)
    .with_bus(bus)
    .with_history_root(app_data_dir.to_path_buf());
    if let Some(pool) = pool {
        let dispatcher = LaneDispatcher::new(
            Arc::clone(&pool),
            registry,
            vec![
                Box::new(SubscriptionLane),
                Box::new(ApiKeyLane::for_account_tools()?),
                Box::new(LocalInferenceLane::new(CodexLocalProvider::Ollama)),
            ],
            app_data_dir.to_path_buf(),
        )?;
        services = services.with_account_pool(pool).with_lane_dispatcher(Arc::new(dispatcher));
    }

    let mut local_check_vm = None;
    if let Some(resource_dir) = resource_dir {
        match MicroVmBundle::locate(resource_dir, app_data_dir).and_then(|bundle| {
            let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
            bundle.runner(store, Arc::new(gateway))
        }) {
            Ok(runner) => {
                services = services.with_micro_vm_runner(Arc::clone(&runner));
                local_check_vm = Some(runner);
            }
            Err(error) => eprintln!("agent run isolation unavailable: {error}"),
        }
    }
    Ok((Arc::new(services), local_check_vm))
}

pub async fn submit_agent_run(
    services: &RunServices,
    request: AgentRunRequest,
) -> Result<AgentRun> {
    if request.kind == RunKind::Conflict {
        return Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::InvalidBundle });
    }
    services.submit(request).await
}

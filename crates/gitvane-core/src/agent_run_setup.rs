use crate::agent_run_egress::ProviderSessionGateway;
use crate::model_providers::model_provider_profile_root;
use agents::microvm::session::{MicroVmRunner, SelectedCliProfile, SelectedCliProfileLoader};
use agents::{ContainedWorkerBackend, LeaseService, read_selected_cli_credential};
use shared_errors::{AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRun, AgentRunRequest};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::initialize_model_pool;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const EXECUTABLE_LOCATION_FAILED: &str = "locate executable for packaged resources";
const ISOLATION_UNAVAILABLE: &str = "agent run isolation unavailable";
const CODEX_CLI: &str = "codex";
const CLAUDE_CLI: &str = "claude";
#[cfg(target_os = "macos")]
const HOME_ENV: &str = "HOME";
#[cfg(target_os = "linux")]
const APPDIR_ENV: &str = "APPDIR";
#[cfg(target_os = "macos")]
const MACOS_EXECUTABLE_DIRECTORY: &str = "MacOS";
#[cfg(target_os = "macos")]
const MACOS_RESOURCE_DIRECTORY: &str = "Resources";
#[cfg(target_os = "macos")]
const MACOS_APP_RESOURCE_DIRECTORY: &str = "Applications/GitVane.app/Contents/Resources";
#[cfg(target_os = "linux")]
const LINUX_RESOURCE_DIRECTORY: &str = "GitVane";

pub fn guest_image_installed(directory: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(directory.join(GUEST_MANIFEST_PATH)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestImageUnreadable(error.kind().into()),
        }),
    }
}

pub fn locate_installed_bundle(
    resource_dir: &Path,
    app_data_dir: &Path,
) -> Result<Option<MicroVmBundle>> {
    if !guest_image_installed(resource_dir)? {
        return Ok(None);
    }
    MicroVmBundle::locate(resource_dir, app_data_dir).map(Some)
}

pub fn locate_installed_worker_backend(
    resource_dir: &Path,
    app_data_dir: &Path,
) -> Result<Option<Arc<dyn ContainedWorkerBackend>>> {
    locate_installed_bundle(resource_dir, app_data_dir)?
        .map(|bundle| bundle.worker_backend())
        .transpose()
}

pub fn discover_packaged_resource_directory(
    gui_resources: Option<&Path>,
) -> Result<Option<PathBuf>> {
    let override_directory = std::env::var_os(RESOURCE_DIRECTORY_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let executable = if override_directory.is_some() {
        PathBuf::new()
    } else {
        std::env::current_exe().map_err(|error| Error::Ipc {
            detail: format!("{EXECUTABLE_LOCATION_FAILED}: {error}"),
        })?
    };
    #[cfg(target_os = "linux")]
    let appdir = std::env::var_os(APPDIR_ENV).map(PathBuf::from);
    #[cfg(not(target_os = "linux"))]
    let appdir: Option<PathBuf> = None;
    #[cfg(target_os = "macos")]
    let home = std::env::var_os(HOME_ENV).map(PathBuf::from);
    #[cfg(not(target_os = "macos"))]
    let home: Option<PathBuf> = None;
    packaged_cli_resource_directory(
        &executable,
        override_directory.as_deref(),
        appdir.as_deref(),
        home.as_deref(),
        gui_resources,
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn first_installed(candidates: impl IntoIterator<Item = PathBuf>) -> Result<Option<PathBuf>> {
    for directory in candidates {
        if guest_image_installed(&directory)? {
            return Ok(Some(directory));
        }
    }
    Ok(None)
}

pub fn packaged_cli_resource_directory(
    executable: &Path,
    override_directory: Option<&Path>,
    appdir: Option<&Path>,
    home: Option<&Path>,
    gui_resources: Option<&Path>,
) -> Result<Option<PathBuf>> {
    if let Some(directory) = override_directory {
        return Ok(Some(directory.to_path_buf()));
    }
    let Some(executable_directory) = executable.parent() else {
        return Ok(None);
    };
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
        first_installed(
            [
                adjacent,
                gui_resources.filter(|path| path.is_absolute()).map(Path::to_path_buf),
                user_installation,
                Some(system_installation),
            ]
            .into_iter()
            .flatten(),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let _ = home;
        let adjacent = executable_directory.join("../lib").join(LINUX_RESOURCE_DIRECTORY);
        let app_image = appdir
            .filter(|root| root.is_absolute())
            .map(|root| root.join("usr/lib").join(LINUX_RESOURCE_DIRECTORY));
        let installed = Path::new("/usr/lib").join(LINUX_RESOURCE_DIRECTORY);
        first_installed(
            [
                Some(adjacent),
                app_image,
                gui_resources.filter(|path| path.is_absolute()).map(Path::to_path_buf),
                Some(installed),
            ]
            .into_iter()
            .flatten(),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (executable_directory, appdir, home, gui_resources);
        Ok(None)
    }
}

pub struct RunServiceIntegrations {
    pub mcp_host: Arc<dyn RunMcpHost>,
    pub bus: Option<BusService>,
}

pub fn selected_cli_profile_for_account(
    registry: &AccountRegistry,
    app_data_dir: &Path,
    account_id: &AccountId,
) -> Result<SelectedCliProfile> {
    let profile = registry
        .accounts()
        .iter()
        .find(|profile| &profile.id == account_id)
        .filter(|profile| {
            profile.enabled
                && matches!(&profile.credential, AccountCredentialReference::SubscriptionProfile)
        })
        .ok_or(Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })?;
    let cli = match profile.tool {
        AccountToolKind::Codex => CODEX_CLI,
        AccountToolKind::ClaudeCode => CLAUDE_CLI,
    };
    let profile_root = model_provider_profile_root(app_data_dir);
    let directory = profile_root.join(profile.directory_name());
    let bytes = read_selected_cli_credential(profile.tool, &profile_root, &directory)
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })?;
    SelectedCliProfile::new(cli.to_owned(), bytes)
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })
}

pub fn initialize_run_services(
    store: Arc<SqlStore>,
    app_data_dir: &Path,
    resource_dir: Result<Option<PathBuf>>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    leases: Arc<LeaseService>,
    integrations: RunServiceIntegrations,
) -> Result<(Arc<RunServices>, Option<Arc<MicroVmRunner>>)> {
    let RunServiceIntegrations { mcp_host, bus } = integrations;
    let (registry, pool, dispatcher) = initialize_model_pool(&store, app_data_dir)?;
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
    .with_history_root(app_data_dir.to_path_buf());
    if let Some(bus) = bus {
        services = services.with_bus(bus);
    }
    if let (Some(pool), Some(dispatcher)) = (pool, dispatcher) {
        services = services.with_account_pool(pool).with_lane_dispatcher(dispatcher);
    }

    let gateway = Arc::new(ProviderSessionGateway::configured(Arc::clone(&store)));
    let selected_profile_store = Arc::clone(&store);
    let selected_profile_data_dir = app_data_dir.to_path_buf();
    let profile_loader: Arc<SelectedCliProfileLoader> = Arc::new(move |account_id| {
        let (registry, _) = selected_profile_store
            .load_configured_account_registry_revision()
            .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })?;
        selected_cli_profile_for_account(&registry, &selected_profile_data_dir, account_id)
    });
    let isolated = resource_dir
        .and_then(|directory| {
            directory
                .map(|directory| locate_installed_bundle(&directory, app_data_dir))
                .transpose()
                .map(Option::flatten)
        })
        .and_then(|bundle| {
            bundle
                .map(|bundle| {
                    bundle.runner(store, gateway).map(|runner| {
                        Arc::new(runner.with_selected_cli_profile(Arc::clone(&profile_loader)))
                    })
                })
                .transpose()
        });
    let mut local_check_vm = None;
    match isolated {
        Ok(Some(runner)) => {
            services = services.with_micro_vm_runner(Arc::clone(&runner));
            local_check_vm = Some(runner);
        }
        Ok(None) => {}
        Err(error) => eprintln!("{ISOLATION_UNAVAILABLE}: {error}"),
    }
    Ok((Arc::new(services), local_check_vm))
}

pub async fn submit_agent_run(
    services: &RunServices,
    request: AgentRunRequest,
) -> Result<AgentRun> {
    services.submit_external(request).await
}

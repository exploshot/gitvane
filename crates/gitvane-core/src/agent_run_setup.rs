use crate::agent_run_egress::ProviderSessionGateway;
use crate::model_providers::model_provider_profile_root;
use agents::microvm::session::{MicroVmRunner, SelectedCliProfile, SelectedCliProfileLoader};
use agents::{AgentRunner, ContainedWorkerBackend, LeaseService, read_selected_cli_credential};
use shared_errors::{AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRun, AgentRunRequest, IsolationClass};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::initialize_model_pool;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{RunMcpHost, RunServices, SwitchingAgentRunner};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const EXECUTABLE_LOCATION_FAILED: &str = "locate executable for packaged resources";
const ISOLATION_UNAVAILABLE: &str = "agent run isolation unavailable";
const CODEX_CLI: &str = "codex";
const CLAUDE_CLI: &str = "claude";
#[cfg(target_os = "macos")]
const MACOS_EXECUTABLE_DIRECTORY: &str = "MacOS";
#[cfg(target_os = "macos")]
const MACOS_RESOURCE_DIRECTORY: &str = "Resources";
#[cfg(target_os = "linux")]
const LINUX_RESOURCE_DIRECTORY: &str = "GitVane";
#[cfg(target_os = "linux")]
const LINUX_LIB_DIRECTORY: &str = "../lib";
#[cfg(target_os = "linux")]
pub const PACKAGED_LINUX_PROBE_ARGUMENT: &str = "--gitvane-packaged-linux-probe";

#[cfg(target_os = "linux")]
pub fn run_packaged_linux_probe(
    executable: &Path,
) -> Result<workspace_runtime::agent_run_microvm::LinuxProbeReport> {
    let resource = packaged_gui_resource_directory(executable)?.ok_or(Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::RunnerUnavailable,
    })?;
    let data = workspace_runtime::app_data::app_data_dir()?;
    let bundle = locate_installed_bundle(&resource, &data)?.ok_or(Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::MissingGuestImage,
    })?;
    bundle.probe_linux_guest()
}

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
    if !guest_image_installed(app_data_dir)? {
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

pub fn discover_packaged_resource_directory() -> Result<Option<PathBuf>> {
    let executable = std::env::current_exe()
        .map_err(|error| Error::Ipc { detail: format!("{EXECUTABLE_LOCATION_FAILED}: {error}") })?;
    packaged_cli_resource_directory(&executable)
}

pub fn discover_daemon_resource_directory() -> Result<Option<PathBuf>> {
    match std::env::var_os(RESOURCE_DIRECTORY_ENV).filter(|value| !value.is_empty()) {
        Some(directory) => Ok(Some(PathBuf::from(directory))),
        None => discover_packaged_resource_directory(),
    }
}

pub fn resolve_gui_resource_directory<E: std::fmt::Display>(
    bundled: std::result::Result<PathBuf, E>,
    discover_debug: impl FnOnce() -> Result<Option<PathBuf>>,
) -> Result<PathBuf> {
    match bundled {
        Ok(directory) => Ok(directory),
        Err(error) => {
            #[cfg(all(target_os = "macos", debug_assertions))]
            if let Some(directory) = discover_debug()? {
                if !directory.is_absolute() {
                    return Err(Error::Validation {
                        reason: format!("{RESOURCE_DIRECTORY_ENV} must name an absolute directory"),
                    });
                }
                if !resource_directory_available(&directory)? {
                    return Err(Error::Validation {
                        reason: format!("{RESOURCE_DIRECTORY_ENV} does not name a directory"),
                    });
                }
                return Ok(directory);
            }
            #[cfg(not(all(target_os = "macos", debug_assertions)))]
            let _ = discover_debug;
            Err(Error::Ipc { detail: error.to_string() })
        }
    }
}

#[cfg(target_os = "linux")]
pub fn discover_packaged_gui_resource_directory() -> Result<Option<PathBuf>> {
    let executable = std::env::current_exe()
        .map_err(|error| Error::Ipc { detail: format!("{EXECUTABLE_LOCATION_FAILED}: {error}") })?;
    packaged_gui_resource_directory(&executable)
}

#[cfg(target_os = "linux")]
pub fn packaged_gui_resource_directory(executable: &Path) -> Result<Option<PathBuf>> {
    let Some(directory) = executable
        .parent()
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(LINUX_LIB_DIRECTORY).join(LINUX_RESOURCE_DIRECTORY))
    else {
        return Ok(None);
    };
    if resource_directory_available(&directory)? { Ok(Some(directory)) } else { Ok(None) }
}

pub fn packaged_cli_resource_directory(executable: &Path) -> Result<Option<PathBuf>> {
    #[cfg(target_os = "macos")]
    {
        let adjacent = executable
            .parent()
            .filter(|directory| directory.is_absolute())
            .filter(|directory| {
                directory.file_name() == Some(std::ffi::OsStr::new(MACOS_EXECUTABLE_DIRECTORY))
            })
            .and_then(|directory| directory.parent())
            .map(|contents| contents.join(MACOS_RESOURCE_DIRECTORY));
        match adjacent {
            Some(directory) if resource_directory_available(&directory)? => Ok(Some(directory)),
            _ => Ok(None),
        }
    }
    #[cfg(target_os = "linux")]
    {
        packaged_gui_resource_directory(executable)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = executable;
        Ok(None)
    }
}

fn resource_directory_available(directory: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestImageUnreadable(std::io::ErrorKind::NotADirectory.into()),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestImageUnreadable(error.kind().into()),
        }),
    }
}

pub struct RunServiceIntegrations {
    pub mcp_host: Arc<dyn RunMcpHost>,
    pub bus: Option<BusService>,
    pub isolation_probe: Option<Arc<dyn RunServiceIsolationProbe>>,
}

pub trait RunServiceIsolationProbe: Send + Sync {
    fn virtualization_available(&self) -> Result<()>;
    fn locate_bundle(
        &self,
        resource_dir: &Path,
        app_data_dir: &Path,
    ) -> Result<Option<MicroVmBundle>>;
    fn launch_search_paths(&self) -> Option<Vec<PathBuf>>;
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

fn runner_for_bundle(
    bundle: MicroVmBundle,
    store: Arc<SqlStore>,
    gateway: Arc<ProviderSessionGateway>,
    scheduler: GitScheduler,
    profile_loader: Arc<SelectedCliProfileLoader>,
) -> Result<Arc<MicroVmRunner>> {
    let base_limits = bundle.limits();
    let settings_store = Arc::clone(&store);
    let limits_loader = Arc::new(move || {
        let settings =
            workspace_runtime::operational_settings::app_settings(settings_store.as_ref())?;
        workspace_runtime::agent_run_microvm::limits_for_app_settings(
            base_limits,
            &settings.sandboxing,
        )
    });
    let runner = bundle.runner(
        store,
        gateway,
        scheduler,
        Arc::new(providers::guest_layers::GuestLayerFetcher::new()?),
    )?;
    Ok(Arc::new(runner.with_selected_cli_profile(profile_loader).with_limits_loader(limits_loader)))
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
    let RunServiceIntegrations { mcp_host, bus, isolation_probe } = integrations;
    let profile_root = model_provider_profile_root(app_data_dir);
    let (registry, pool, dispatcher) = initialize_model_pool(&store, &profile_root)?;
    let fallback_leases = Arc::clone(&leases);
    let launch = match isolation_probe.as_ref().and_then(|probe| probe.launch_search_paths()) {
        Some(paths) => RunLaunchConfig::from_host_environment().with_search_paths(paths),
        None => RunLaunchConfig::from_host_environment(),
    };
    let mut services = if registry.accounts().is_empty() {
        RunServices::new_isolated_no_accounts(
            scope,
            Arc::clone(&store),
            scheduler.clone(),
            leases,
            shared_types::durable::MAX_CONCURRENT_AGENTS as usize,
            launch,
        )?
    } else {
        RunServices::new_isolated(
            scope,
            Arc::clone(&store),
            scheduler.clone(),
            leases,
            shared_types::durable::MAX_CONCURRENT_AGENTS as usize,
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
    } else {
        services = services.with_durable_account_lanes(profile_root);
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
    let resource_dir = resource_dir.map_err(|error| match error {
        error @ Error::MicroVmRefused { .. } => error,
        other => {
            eprintln!("{ISOLATION_UNAVAILABLE}: {other}");
            Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::RunnerUnavailable,
            }
        }
    });
    let refresh_resource_dir = resource_dir.as_ref().ok().and_then(|directory| directory.clone());
    let isolated = resource_dir
        .and_then(|directory| {
            let directory = directory.ok_or(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::RunnerUnavailable,
            })?;
            match isolation_probe.as_ref() {
                Some(probe) => probe.locate_bundle(&directory, app_data_dir),
                None => locate_installed_bundle(&directory, app_data_dir),
            }
        })
        .and_then(|bundle| {
            bundle
                .map(|bundle| {
                    runner_for_bundle(
                        bundle,
                        Arc::clone(&store),
                        Arc::clone(&gateway),
                        scheduler.clone(),
                        Arc::clone(&profile_loader),
                    )
                })
                .transpose()
        });
    let mut local_check_vm = None;
    let virtualization = match isolation_probe.as_ref() {
        Some(probe) => probe.virtualization_available(),
        None => agents::microvm::session::native_virtualization_available(),
    };
    let refusal = match (virtualization, isolated) {
        (Ok(()), Ok(Some(runner))) => {
            services = services.with_micro_vm_runner(Arc::clone(&runner));
            local_check_vm = Some(runner);
            None
        }
        (Err(Error::MicroVmRefused { reason, .. }), _) => Some(reason),
        (Ok(()), Ok(None)) => {
            let directory = refresh_resource_dir.ok_or(Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::RunnerUnavailable,
            })?;
            let fallback = if agents::os_sandbox::available() {
                Some(Arc::new(agents::DirectProcessRunner::os_sandbox(
                    Arc::clone(&fallback_leases),
                    Arc::clone(&store),
                )?) as Arc<dyn AgentRunner>)
            } else {
                None
            };
            let switching = Arc::new(SwitchingAgentRunner::new(fallback));
            let refresh_runner = Arc::clone(&switching);
            let refresh_store = Arc::clone(&store);
            let refresh_gateway = Arc::clone(&gateway);
            let refresh_scheduler = scheduler.clone();
            let refresh_profile_loader = Arc::clone(&profile_loader);
            let refresh_probe = isolation_probe.clone();
            let refresh_app_data_dir = app_data_dir.to_path_buf();
            let probe = Arc::new(move || {
                if refresh_runner.micro_vm_attached() {
                    return Ok(None);
                }
                let bundle = match refresh_probe.as_ref() {
                    Some(probe) => probe.locate_bundle(&directory, &refresh_app_data_dir),
                    None => locate_installed_bundle(&directory, &refresh_app_data_dir),
                };
                let bundle = match bundle {
                    Ok(Some(bundle)) => bundle,
                    Ok(None) => return Ok(Some(MicroVmRefusal::MissingGuestImage)),
                    Err(Error::MicroVmRefused { reason, .. }) => return Ok(Some(reason)),
                    Err(error) => {
                        eprintln!("{ISOLATION_UNAVAILABLE}: {error}");
                        return Ok(Some(MicroVmRefusal::RunnerUnavailable));
                    }
                };
                let runner = runner_for_bundle(
                    bundle,
                    Arc::clone(&refresh_store),
                    Arc::clone(&refresh_gateway),
                    refresh_scheduler.clone(),
                    Arc::clone(&refresh_profile_loader),
                );
                let runner = match runner {
                    Ok(runner) => runner,
                    Err(Error::MicroVmRefused { reason, .. }) => return Ok(Some(reason)),
                    Err(error) => {
                        eprintln!("{ISOLATION_UNAVAILABLE}: {error}");
                        return Ok(Some(MicroVmRefusal::RunnerUnavailable));
                    }
                };
                refresh_runner.attach_micro_vm(runner);
                Ok(None)
            });
            services = services.with_switching_micro_vm_runner(switching, probe);
            None
        }
        (Ok(()), Err(Error::MicroVmRefused { reason, .. })) => Some(reason),
        (Ok(()), Err(error)) | (Err(error), _) => {
            eprintln!("{ISOLATION_UNAVAILABLE}: {error}");
            Some(MicroVmRefusal::RunnerUnavailable)
        }
    };
    services.set_micro_vm_refusal(refusal);
    if local_check_vm.is_none()
        && agents::os_sandbox::available()
        && services.select_runner(IsolationClass::DirectProcess).is_err()
    {
        services = services.with_os_sandbox_runner()?;
    }
    Ok((Arc::new(services), local_check_vm))
}

pub async fn submit_agent_run(
    services: &RunServices,
    request: AgentRunRequest,
) -> Result<AgentRun> {
    services.submit_external(request).await
}

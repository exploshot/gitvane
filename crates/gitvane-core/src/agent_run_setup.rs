use crate::agent_run_egress::ProviderSessionGateway;
use crate::model_providers::model_provider_profile_root;
use agents::microvm::session::{MicroVmRunner, SelectedCliProfile, SelectedCliProfileLoader};
use agents::{ContainedWorkerBackend, LeaseService};
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRun, AgentRunRequest, IsolationClass};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::initialize_model_pool;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{RunMcpHost, RunServices};
use workspace_runtime::isolation_backend::MicroVmDetection;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
const MAX_GUEST_MANIFEST_BYTES: u64 = 1024 * 1024;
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

pub async fn selected_cli_profile_for_account(
    registry: &AccountRegistry,
    app_data_dir: &Path,
    account_id: &AccountId,
    transport: &Arc<dyn HttpTransport>,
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
    let bytes = providers::subscription_auth::prepare_guest_subscription_credential(
        profile.tool,
        &profile_root,
        &directory,
        transport,
    )
    .await?;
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

struct MicroVmDetector {
    resource_dir: PathBuf,
    app_data_dir: PathBuf,
    store: Arc<SqlStore>,
    gateway: Arc<ProviderSessionGateway>,
    scheduler: GitScheduler,
    profile_loader: Arc<SelectedCliProfileLoader>,
    isolation_probe: Option<Arc<dyn RunServiceIsolationProbe>>,
}

impl MicroVmDetector {
    fn detect(&self, current_digest: Option<&str>) -> MicroVmDetection {
        if let Some(refusal) = virtualization_refusal(self.isolation_probe.as_ref()) {
            return MicroVmDetection::Refused(refusal);
        }
        if let Some(current_digest) = current_digest {
            let manifest = self.app_data_dir.join(GUEST_MANIFEST_PATH);
            match std::fs::symlink_metadata(&manifest) {
                Ok(metadata) if !metadata.file_type().is_file() => {
                    return MicroVmDetection::Refused(MicroVmRefusal::InvalidGuestDigest);
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return MicroVmDetection::Refused(MicroVmRefusal::MissingGuestImage);
                }
                Err(error) => {
                    return MicroVmDetection::Refused(MicroVmRefusal::GuestImageUnreadable(
                        error.kind().into(),
                    ));
                }
            }
            let bytes = std::fs::File::open(manifest).and_then(|file| {
                let mut bytes = Vec::new();
                file.take(MAX_GUEST_MANIFEST_BYTES + 1).read_to_end(&mut bytes)?;
                Ok(bytes)
            });
            match bytes {
                Ok(bytes) if bytes.len() as u64 > MAX_GUEST_MANIFEST_BYTES => {
                    return MicroVmDetection::Refused(MicroVmRefusal::InvalidGuestDigest);
                }
                Ok(bytes) if format!("{:x}", Sha256::digest(&bytes)) == current_digest => {
                    return MicroVmDetection::Unchanged;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return MicroVmDetection::Refused(MicroVmRefusal::MissingGuestImage);
                }
                Err(error) => {
                    return MicroVmDetection::Refused(MicroVmRefusal::GuestImageUnreadable(
                        error.kind().into(),
                    ));
                }
            }
        }
        let located = match self.isolation_probe.as_ref() {
            Some(probe) => probe.locate_bundle(&self.resource_dir, &self.app_data_dir),
            None => locate_installed_bundle(&self.resource_dir, &self.app_data_dir),
        };
        let runner = located.and_then(|bundle| {
            bundle
                .map(|bundle| {
                    runner_for_bundle(
                        bundle,
                        Arc::clone(&self.store),
                        Arc::clone(&self.gateway),
                        self.scheduler.clone(),
                        Arc::clone(&self.profile_loader),
                    )
                })
                .transpose()
        });
        match runner {
            Ok(Some(runner)) => MicroVmDetection::Available(runner),
            Ok(None) => MicroVmDetection::Refused(MicroVmRefusal::MissingGuestImage),
            Err(error) => MicroVmDetection::Refused(refusal_for(error)),
        }
    }
}

fn virtualization_refusal(
    isolation_probe: Option<&Arc<dyn RunServiceIsolationProbe>>,
) -> Option<MicroVmRefusal> {
    let virtualization = match isolation_probe {
        Some(probe) => probe.virtualization_available(),
        None => agents::microvm::session::native_virtualization_available(),
    };
    virtualization.err().map(refusal_for)
}

fn refusal_for(error: Error) -> MicroVmRefusal {
    match error {
        Error::MicroVmRefused { reason, .. } => reason,
        other => {
            eprintln!("{ISOLATION_UNAVAILABLE}: {other}");
            MicroVmRefusal::RunnerUnavailable
        }
    }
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
        services = services.with_durable_account_lanes(profile_root.clone());
    }

    let gateway = Arc::new(
        ProviderSessionGateway::configured(Arc::clone(&store)).with_profile_root(profile_root),
    );
    let refresh_transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(TransportConfig::default())?);
    let selected_profile_store = Arc::clone(&store);
    let selected_profile_data_dir = app_data_dir.to_path_buf();
    let profile_loader: Arc<SelectedCliProfileLoader> = Arc::new(move |account_id| {
        let store = Arc::clone(&selected_profile_store);
        let data_dir = selected_profile_data_dir.clone();
        let transport = Arc::clone(&refresh_transport);
        Box::pin(async move {
            let (registry, _) =
                store.load_configured_account_registry_revision().map_err(|_| {
                    Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }
                })?;
            selected_cli_profile_for_account(&registry, &data_dir, &account_id, &transport).await
        })
    });
    let detector = match resource_dir {
        Ok(Some(directory)) => Ok(Arc::new(MicroVmDetector {
            resource_dir: directory,
            app_data_dir: app_data_dir.to_path_buf(),
            store: Arc::clone(&store),
            gateway: Arc::clone(&gateway),
            scheduler: scheduler.clone(),
            profile_loader: Arc::clone(&profile_loader),
            isolation_probe: isolation_probe.clone(),
        })),
        Ok(None) => Err(MicroVmRefusal::RunnerUnavailable),
        Err(error) => Err(refusal_for(error)),
    };
    let mut local_check_vm = None;
    let detection = match &detector {
        Ok(detector) => detector.detect(None),
        Err(unresolved) => match virtualization_refusal(isolation_probe.as_ref()) {
            Some(refusal) => MicroVmDetection::Refused(refusal),
            None => MicroVmDetection::Refused(*unresolved),
        },
    };
    match detection {
        MicroVmDetection::Available(runner) => {
            services = services.with_micro_vm_runner(Arc::clone(&runner));
            local_check_vm = Some(runner);
        }
        MicroVmDetection::Refused(refusal) => {
            services.set_micro_vm_refusal(Some(refusal));
        }
        MicroVmDetection::Unchanged => {}
    }
    if let Ok(detector) = detector {
        services =
            services.with_micro_vm_redetector(Arc::new(move |digest| detector.detect(digest)));
    }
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

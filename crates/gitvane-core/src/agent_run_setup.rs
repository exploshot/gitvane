use crate::agent_run_egress::ProviderSessionGateway;
use crate::model_providers::model_provider_profile_root;
use agents::microvm::session::{MicroVmRunner, SelectedCliProfile, SelectedCliProfileLoader};
use agents::{ContainedWorkerBackend, LeaseService};
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_errors::{
    AgentRunError, AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage,
    RESOURCE_DIRECTORY_ENV, ResourceDirectorySource, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRun, AgentRunRequest, IsolationClass};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::initialize_model_pool;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::isolation_backend::MicroVmDetection;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

const GUEST_MANIFEST_PATH: &str = "guest-image/manifest.json";
const GUEST_IMAGE_FINGERPRINT_FILES: [&str; 5] = [
    GUEST_MANIFEST_PATH,
    "guest-image/kernel",
    "guest-image/rootfs.squashfs",
    "guest-layers/installed-v2.json",
    "guest-layers/installed-v1.json",
];
const SIDECAR_FINGERPRINT_FILES: [&str; 3] =
    ["sidecars/manifest.json", "sidecars/cloud-hypervisor", "sidecars/virtiofsd"];
const GUEST_OBJECT_DIRECTORY: &str = "guest-layers/sha256";
const GUEST_IMAGE_DETECTION_ATTEMPTS: usize = 2;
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

pub fn owned_daemon_resource_directory() -> Option<PathBuf> {
    std::env::var_os(RESOURCE_DIRECTORY_ENV).filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub struct ResolvedResourceDirectory {
    pub path: PathBuf,
    pub source: ResourceDirectorySource,
}

pub fn resolve_daemon_resource_directory() -> Result<Option<ResolvedResourceDirectory>> {
    match owned_daemon_resource_directory() {
        Some(path) => Ok(Some(ResolvedResourceDirectory {
            path,
            source: ResourceDirectorySource::Environment,
        })),
        None => Ok(discover_packaged_resource_directory()?.map(|path| ResolvedResourceDirectory {
            path,
            source: ResourceDirectorySource::Packaged,
        })),
    }
}

pub fn discover_daemon_resource_directory() -> Result<Option<PathBuf>> {
    Ok(resolve_daemon_resource_directory()?.map(|resolved| resolved.path))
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
        .map(|directory| lexical_normalize(&directory))
    else {
        return Ok(None);
    };
    if resource_directory_available(&directory)? { Ok(Some(directory)) } else { Ok(None) }
}

#[cfg(target_os = "linux")]
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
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

pub async fn selected_cli_profile_from_store(
    store: &SqlStore,
    app_data_dir: &Path,
    account_id: &AccountId,
    transport: &Arc<dyn HttpTransport>,
) -> Result<SelectedCliProfile> {
    let (registry, _) = store
        .load_configured_account_registry_revision()
        .map_err(|_| Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable })?;
    selected_cli_profile_for_account(&registry, app_data_dir, account_id, transport).await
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
    let runner = bundle.replaceable_runner(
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
    verified: Mutex<Option<(String, GuestImageFingerprint)>>,
}

struct GuestImageFingerprint {
    files: Vec<Option<GuestFileStamp>>,
    objects: Vec<(OsString, GuestFileStamp)>,
}

impl PartialEq for GuestImageFingerprint {
    fn eq(&self, other: &Self) -> bool {
        self.files == other.files && self.objects == other.objects
    }
}

impl Eq for GuestImageFingerprint {}

struct GuestFileStamp {
    device: u64,
    inode: u64,
    mode: u32,
    owner: u32,
    links: u64,
    bytes: u64,
    modified_seconds: i64,
    modified_nanos: i64,
    changed_seconds: i64,
    changed_nanos: i64,
}

impl PartialEq for GuestFileStamp {
    fn eq(&self, other: &Self) -> bool {
        self.device == other.device
            && self.inode == other.inode
            && self.mode == other.mode
            && self.owner == other.owner
            && self.links == other.links
            && self.bytes == other.bytes
            && self.modified_seconds == other.modified_seconds
            && self.modified_nanos == other.modified_nanos
            && self.changed_seconds == other.changed_seconds
            && self.changed_nanos == other.changed_nanos
    }
}

impl Eq for GuestFileStamp {}

impl GuestFileStamp {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            mode: metadata.mode(),
            owner: metadata.uid(),
            links: metadata.nlink(),
            bytes: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanos: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanos: metadata.ctime_nsec(),
        }
    }
}

fn fingerprint_error(error: std::io::Error) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestImageUnreadable(error.kind().into()),
    }
}

fn file_stamp(path: &Path) -> Result<Option<GuestFileStamp>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(GuestFileStamp::from_metadata(&metadata))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(fingerprint_error(error)),
    }
}

impl GuestImageFingerprint {
    fn capture(resource_dir: &Path, app_data_dir: &Path) -> Result<Self> {
        let mut files = Vec::new();
        for relative in GUEST_IMAGE_FINGERPRINT_FILES {
            files.push(file_stamp(&app_data_dir.join(relative))?);
        }
        for relative in SIDECAR_FINGERPRINT_FILES {
            files.push(file_stamp(&resource_dir.join(relative))?);
        }
        let directory = app_data_dir.join(GUEST_OBJECT_DIRECTORY);
        let mut objects = Vec::new();
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() => {
                files.push(Some(GuestFileStamp::from_metadata(&metadata)));
                for entry in fs::read_dir(&directory).map_err(fingerprint_error)? {
                    let entry = entry.map_err(fingerprint_error)?;
                    let metadata = fs::symlink_metadata(entry.path()).map_err(fingerprint_error)?;
                    objects.push((entry.file_name(), GuestFileStamp::from_metadata(&metadata)));
                }
            }
            Ok(_) => {
                return Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Artifact,
                    reason: MicroVmRefusal::InvalidGuestDigest,
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => files.push(None),
            Err(error) => return Err(fingerprint_error(error)),
        }
        objects.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(Self { files, objects })
    }
}

impl MicroVmDetector {
    fn detect(&self, current_digest: Option<&str>) -> MicroVmDetection {
        if let Some(refusal) = virtualization_refusal(self.isolation_probe.as_ref()) {
            return MicroVmDetection::Refused(refusal);
        }
        for _ in 0..GUEST_IMAGE_DETECTION_ATTEMPTS {
            let detection = self.detect_snapshot(current_digest);
            if let Some(detection) = detection {
                return detection;
            }
        }
        MicroVmDetection::Refused(MicroVmRefusal::RunnerUnavailable)
    }

    fn detect_snapshot(&self, current_digest: Option<&str>) -> Option<MicroVmDetection> {
        let fingerprint =
            match GuestImageFingerprint::capture(&self.resource_dir, &self.app_data_dir) {
                Ok(fingerprint) => fingerprint,
                Err(error) => return Some(MicroVmDetection::Refused(refusal_for(error))),
            };
        if let Some(digest) = current_digest {
            let verified = match self.verified.lock() {
                Ok(verified) => verified,
                Err(_) => {
                    return Some(MicroVmDetection::Refused(MicroVmRefusal::RunnerUnavailable));
                }
            };
            if verified.as_ref().is_some_and(|(cached_digest, cached_fingerprint)| {
                cached_digest == digest && cached_fingerprint == &fingerprint
            }) {
                return match GuestImageFingerprint::capture(&self.resource_dir, &self.app_data_dir)
                {
                    Ok(after) if after == fingerprint => Some(MicroVmDetection::Unchanged),
                    Ok(_) => None,
                    Err(error) => Some(MicroVmDetection::Refused(refusal_for(error))),
                };
            }
        }
        let located = match self.isolation_probe.as_ref() {
            Some(probe) => probe.locate_bundle(&self.resource_dir, &self.app_data_dir),
            None => locate_installed_bundle(&self.resource_dir, &self.app_data_dir),
        };
        let bundle = match located {
            Ok(Some(bundle)) => bundle,
            Ok(None) => return Some(MicroVmDetection::Refused(MicroVmRefusal::MissingGuestImage)),
            Err(error) => return Some(MicroVmDetection::Refused(refusal_for(error))),
        };
        let digest = bundle.manifest_digest().to_owned();
        let detection = match runner_for_bundle(
            bundle,
            Arc::clone(&self.store),
            Arc::clone(&self.gateway),
            self.scheduler.clone(),
            Arc::clone(&self.profile_loader),
        ) {
            Ok(runner) => MicroVmDetection::Available(runner),
            Err(error) => return Some(MicroVmDetection::Refused(refusal_for(error))),
        };
        let after = match GuestImageFingerprint::capture(&self.resource_dir, &self.app_data_dir) {
            Ok(after) => after,
            Err(error) => return Some(MicroVmDetection::Refused(refusal_for(error))),
        };
        if after != fingerprint {
            return None;
        }
        let mut verified = match self.verified.lock() {
            Ok(verified) => verified,
            Err(_) => return Some(MicroVmDetection::Refused(MicroVmRefusal::RunnerUnavailable)),
        };
        *verified = Some((digest, fingerprint));
        Some(detection)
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

pub fn build_local_run_services(
    store: Arc<SqlStore>,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    resource_dir: Result<Option<PathBuf>>,
    bus: Option<BusService>,
) -> Result<Arc<RunServices>> {
    let root = workspace_runtime::app_data::app_data_dir()?;
    let tooling = crate::agent_tooling::tooling_service(Arc::clone(&scope), Arc::clone(&store));
    let mcp_host = Arc::new(crate::agent_tooling::SharedMcpHost::new(
        tooling.tooling(),
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&store),
        Arc::new(crate::team_document_endpoint::local_key_vault()),
        bus.clone(),
    ));
    let leases = LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
        .map_err(|_| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let (services, _) = initialize_run_services(
        store,
        &root,
        resource_dir,
        scope,
        scheduler,
        Arc::new(leases),
        RunServiceIntegrations { mcp_host, bus, isolation_probe: None },
    )?;
    Ok(Arc::new(services.as_ref().clone().with_owned_command_runs()))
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
    let launch = RunLaunchConfig::from_store_and_host_environment(store.as_ref())?;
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
    .with_history_root(app_data_dir.to_path_buf())
    .with_live_launch_config();
    if let Some(bus) = bus {
        services = services.with_bus(bus);
    }
    if let (Some(pool), Some(dispatcher)) = (pool, dispatcher) {
        services = services.with_account_pool(pool).with_lane_dispatcher(dispatcher);
    } else {
        services = services.with_durable_account_lanes(profile_root.clone());
    }

    let injected_credentials = services.injected_credentials();
    let gateway = Arc::new(
        ProviderSessionGateway::configured(Arc::clone(&store))
            .with_profile_root(profile_root)
            .with_injected_credentials(injected_credentials.clone()),
    );
    let refresh_transport: Arc<dyn HttpTransport> =
        Arc::new(ReqwestTransport::new(TransportConfig::default())?);
    let selected_profile_store = Arc::clone(&store);
    let selected_profile_data_dir = app_data_dir.to_path_buf();
    let profile_loader: Arc<SelectedCliProfileLoader> = Arc::new(move |run_id, account_id| {
        let store = Arc::clone(&selected_profile_store);
        let data_dir = selected_profile_data_dir.clone();
        let transport = Arc::clone(&refresh_transport);
        let injected = injected_credentials.clone();
        Box::pin(async move {
            if let Some(profile) = injected.get(run_id)? {
                return Ok(profile);
            }
            if store.agent_run_injected(run_id).await? {
                return Err(Error::AgentRun {
                    reason: AgentRunError::AccountCredentialUnavailable,
                });
            }
            let account_id = account_id
                .ok_or(Error::AgentRun { reason: AgentRunError::AccountCredentialUnavailable })?;
            selected_cli_profile_from_store(&store, &data_dir, &account_id, &transport).await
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
            verified: Mutex::new(None),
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

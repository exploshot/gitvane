use crate::agent_run_egress::ProviderSessionGateway;
use crate::model_providers::model_provider_profile_root;
pub use agents::ANTIGRAVITY_ACCOUNT_MODEL;
use agents::microvm::session::{MicroVmRunner, SelectedCliProfile, SelectedCliProfileLoader};
use agents::{ContainedWorkerBackend, LeaseService};
use providers::transport::{HttpTransport, ReqwestTransport, TransportConfig};
use shared_errors::{
    AgentRunError, AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage,
    RESOURCE_DIRECTORY_ENV, ResourceDirectorySource, Result,
};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::agent_runtime::{AgentRun, AgentRunRequest};
use shared_types::review_target::ReviewTarget;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use store::SqlStore;
use workspace_runtime::agent_author::{RunBrief, author_run_request, review_run_request};
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_run_accounts::{account_usable, initialize_model_pool};
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_microvm::MicroVmBundle;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunMcpHost, RunServices};
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::isolation_backend::MicroVmDetection;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::repository_scope::RepositoryScope;

#[cfg(target_os = "linux")]
const UNPACKAGED_REFUSAL: MicroVmRefusal = MicroVmRefusal::MissingSidecar;
#[cfg(not(target_os = "linux"))]
const UNPACKAGED_REFUSAL: MicroVmRefusal = MicroVmRefusal::RunnerUnavailable;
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
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const HEAD_REVISION: &str = "HEAD";
const CLAUDE_CLI: &str = "claude";
#[cfg(target_os = "macos")]
const MACOS_EXECUTABLE_DIRECTORY: &str = "MacOS";
#[cfg(target_os = "macos")]
const MACOS_RESOURCE_DIRECTORY: &str = "Resources";
#[cfg(target_os = "linux")]
const LINUX_RESOURCE_DIRECTORY: &str = "GitVane";
#[cfg(target_os = "linux")]
const LINUX_LIB_DIRECTORY: &str = "../lib";
pub fn guest_image_installed(directory: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(directory.join(GUEST_MANIFEST_PATH)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(fingerprint_error(error)),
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
        .and_then(|executable| executable.canonicalize())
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

pub(crate) fn resource_directory_available(directory: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestImageUnreadable(std::io::ErrorKind::NotADirectory.into()),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(fingerprint_error(error)),
    }
}

pub struct RunServiceIntegrations {
    pub mcp_host: Arc<dyn RunMcpHost>,
    pub bus: Option<BusService>,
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
    let profile_root = model_provider_profile_root(app_data_dir);
    let directory = profile_root.join(profile.directory_name());
    let cli = match profile.tool {
        AccountToolKind::Codex => CODEX_CLI,
        AccountToolKind::ClaudeCode => CLAUDE_CLI,
        AccountToolKind::Antigravity => {
            return crate::antigravity::run_disks(app_data_dir, &directory).await.map(|disks| {
                SelectedCliProfile::with_account_disk(AccountToolKind::Antigravity, disks)
            });
        }
    };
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
    let antigravity = registry
        .accounts()
        .iter()
        .any(|profile| &profile.id == account_id && profile.tool == AccountToolKind::Antigravity);
    if antigravity && !crate::antigravity::terms_confirmed(store)? {
        return Err(Error::AgentRun { reason: AgentRunError::AntigravityTermsUnconfirmed });
    }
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
    let fetcher = Arc::new(crate::guest_layers::fetcher(Arc::clone(&store))?);
    let runner = bundle.replaceable_runner(store, gateway, scheduler, fetcher)?;
    Ok(Arc::new(runner.with_selected_cli_profile(profile_loader).with_limits_loader(limits_loader)))
}

struct MicroVmDetector {
    resource_dir: PathBuf,
    app_data_dir: PathBuf,
    store: Arc<SqlStore>,
    gateway: Arc<ProviderSessionGateway>,
    scheduler: GitScheduler,
    profile_loader: Arc<SelectedCliProfileLoader>,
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
        if let Some(refusal) = virtualization_refusal() {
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
        let located = locate_installed_bundle(&self.resource_dir, &self.app_data_dir);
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

fn virtualization_refusal() -> Option<MicroVmRefusal> {
    agents::microvm::session::native_virtualization_available().err().map(refusal_for)
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_host_refusal() -> Result<Option<MicroVmRefusal>> {
    if let Some(refusal) = virtualization_refusal() {
        return Ok(Some(refusal));
    }
    let resources = discover_daemon_resource_directory()?;
    match workspace_runtime::agent_run_microvm::check_preview_sidecars(resources.as_deref()) {
        Ok(()) => Ok(None),
        Err(Error::MicroVmRefused { reason, .. }) => Ok(Some(reason)),
        Err(error) => Err(error),
    }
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
        bus.clone(),
        Arc::new(CodeIndexService::new(root.clone())),
        Arc::new(crate::team_document_endpoint::local_key_vault()),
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
        RunServiceIntegrations { mcp_host, bus },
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
    let RunServiceIntegrations { mcp_host, bus } = integrations;
    let profile_root = model_provider_profile_root(app_data_dir);
    initialize_model_pool(&store)?;
    let launch = RunLaunchConfig::from_store_and_host_environment(store.as_ref())?;
    let mut services = RunServices::new_isolated_no_accounts(
        scope,
        Arc::clone(&store),
        scheduler.clone(),
        leases,
        shared_types::durable::MAX_CONCURRENT_AGENTS as usize,
        launch,
    )?
    .with_durable_account_lanes(profile_root.clone())
    .with_mcp_host(mcp_host)
    .with_history_root(app_data_dir.to_path_buf())
    .with_live_launch_config();
    if let Some(bus) = bus {
        services = services.with_bus(bus);
    }

    let injected_credentials = services.injected_credentials();
    services =
        services.with_host_key_lease_opener(crate::agent_run_host_key::host_key_lease_opener(
            Arc::clone(&store),
            profile_root.clone(),
            injected_credentials.clone(),
        ));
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
            verified: Mutex::new(None),
        })),
        Ok(None) => Err(UNPACKAGED_REFUSAL),
        Err(error) => Err(refusal_for(error)),
    };
    let mut local_check_vm = None;
    let detection = match &detector {
        Ok(detector) => detector.detect(None),
        Err(unresolved) => match virtualization_refusal() {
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
    Ok((Arc::new(services), local_check_vm))
}

pub struct AgentTaskStart<'a> {
    pub path: PathBuf,
    pub base_branch: Option<&'a str>,
    pub review: Option<&'a ReviewTarget>,
    pub brief: RunBrief<'a>,
}

pub async fn agent_task_request(
    session: &DashboardSession,
    services: &RunServices,
    task: AgentTaskStart<'_>,
) -> Result<AgentRunRequest> {
    let AgentTaskStart { path, base_branch, review, brief } = task;
    let repository = path
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.clone() })?;
    let revision = match base_branch {
        Some(name) => format!("{LOCAL_BRANCH_PREFIX}{name}"),
        None => HEAD_REVISION.to_owned(),
    };
    let head = session
        .read(path, ReadOperation::ResolveRevision { revision })
        .await?
        .into_resolve_revision()?;
    match review {
        Some(target) => {
            review_run_request(session, services, &repository, &head, target, brief).await
        }
        None => author_run_request(services, &repository, &head, brief),
    }
}

pub fn run_account_profiles(registry: &AccountRegistry) -> impl Iterator<Item = &AccountProfile> {
    registry.accounts().iter().filter(|account| {
        account.enabled
            && account_usable(account)
            && !matches!(account.credential, AccountCredentialReference::Endpoint { .. })
    })
}

pub async fn submit_agent_run(
    services: &RunServices,
    request: AgentRunRequest,
) -> Result<AgentRun> {
    services.submit_external(request).await
}

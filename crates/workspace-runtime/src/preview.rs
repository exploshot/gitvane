use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agents::microvm::preview::PreviewVmOwnership;
pub use agents::microvm::preview::{
    PreviewGuest, PreviewGuestLauncher, PreviewGuestStop, PreviewLaunchRequest,
    UnavailablePreviewLauncher,
};
pub use agents::microvm::session::InstallGatewayFactory;
use serde::Serialize;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
pub use shared_types::preview::PreviewGuestLimits;
use shared_types::preview::{
    GuestLiveness, PREVIEW_DEFAULT_MEMORY_BYTES, PreviewAdapterSnapshot, PreviewApproval,
    PreviewComparisonIdentities, PreviewComparisonIdentityOutcome, PreviewConfigurationDraft,
    PreviewConfigurationEdit, PreviewConfigurationOutcome, PreviewConfigurationSource,
    PreviewExportOutcome, PreviewFailure, PreviewIdentity, PreviewIdentityOutcome,
    PreviewLocalAuthorization, PreviewPhase, PreviewProposal, PreviewProposalLayer,
    PreviewRejection, PreviewSession, PreviewSessionOutcome, PreviewSettings,
    PreviewSettingsOutcome, PreviewStartAuthorization, PreviewStartOutcome, PreviewStopReason,
    PreviewUnavailable, StartPreviewRequest, preview_revision_is_current, resolve_preview_proposal,
};
use shared_types::preview_backend::PreviewBackend;
use shared_types::preview_images::PreviewImagesState;
use shared_types::preview_services::{
    PREVIEW_SERVICES_VM_DISK_BYTES, PreviewPlanValue, preview_services_vm_memory_bytes,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};
use store::{LocalDirectoryPath, RecordId, SqlStore, StoredPreviewPlace, StoredPreviewSetup};
use text_sources::copy;
use tokio::sync::{OnceCell, watch};

use crate::agent_run_microvm::LayerBuildStopped;
use crate::blocking::run_blocking;
use crate::guest_layers::{BASE_LAYER_NAME, NIX_BUILDER_LAYER_NAME};
use crate::jobs::{GitOperationKind, GitScheduler, mutation_submission_job, named_job_for_scope};
use crate::preview_guest_layers::{PreviewGuestLayers, UnavailableGuestLayers};
use crate::preview_images::{PreviewCompose, preview_compose};
use crate::preview_preflight::{PreviewHostPaths, preview_preflight};
use crate::preview_routes::{PreviewFileRoutes, RouteIndex};
use crate::preview_service_disk::build_cache_key;
use crate::preview_service_start::{
    NativeServiceStarter, PreviewServiceSources, PreviewServiceStarter, UnavailableServiceStarter,
};
use crate::preview_setup::{PreviewValueStore, UnavailableValueStore};
use crate::repository_scope::{RepositoryScope, repository_identity_from_directory};

const PREVIEW_REPOSITORY_JOB: &str = "preview-repository";
const PREVIEW_ROUTE_JOB: &str = "preview-route-index";
const PREVIEW_PLACE_OPERATION: &str = "preview-place";
const SERVICE_LAYERS: [&str; 2] = [BASE_LAYER_NAME, NIX_BUILDER_LAYER_NAME];
const MAX_CACHED_ROUTE_INDEXES: usize = 4;
pub const PREVIEW_LIVENESS_UNKNOWN: &str =
    "preview guest liveness cannot be proven; resources were retained";
const PREVIEW_STATE_POISONED: &str = "preview state is unavailable";
const MIN_MASKED_VALUE_BYTES: usize = 4;
const MASK: &[u8] = b"<hidden>";
pub const PREVIEW_LOG_CAPACITY_BYTES: usize = store::PREVIEW_LOG_CAPACITY_BYTES;
pub const PREVIEW_IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PREVIEW_MONITOR_INTERVAL: Duration = Duration::from_secs(1);
const PREVIEW_PAIR_STOP_OPERATION: &str = "preview_pair_stop";
const PREVIEW_STOP_ALL_OPERATION: &str = "preview_stop_all";
const PREVIEW_STOP_INTERVAL: Duration = Duration::from_millis(50);
const PREVIEW_COMPARISON_CONCURRENT_SESSIONS: usize = 2;
pub const PREVIEW_COMPARISON_ON_DEMAND_SESSIONS: usize = 1;
const PREVIEW_COMPARISON_MEMORY_FRACTION_DIVISOR: u64 = 4;
#[cfg(target_os = "linux")]
const PREVIEW_MEMORY_KIB_BYTES: u64 = 1024;
#[cfg(target_os = "macos")]
const PREVIEW_SERVICES_MEMORY_SHARE: u64 = 2;
#[cfg(not(target_os = "macos"))]
const PREVIEW_SERVICES_MEMORY_SHARE: u64 = 1;
#[cfg(target_os = "linux")]
const LINUX_AVAILABLE_MEMORY_LABEL: &str = "MemAvailable:";
#[cfg(target_os = "linux")]
const LINUX_TOTAL_MEMORY_LABEL: &str = "MemTotal:";
#[cfg(target_os = "linux")]
const LINUX_MEMORY_INFORMATION: &str = "/proc/meminfo";

pub trait PreviewClock: Send + Sync {
    fn now(&self) -> Instant;
}

struct ReloadingPreviewLauncher {
    paths: PreviewHostPaths,
    install_gateways: Arc<InstallGatewayFactory>,
}

impl ReloadingPreviewLauncher {
    fn resolve(&self) -> Result<Arc<dyn PreviewGuestLauncher>> {
        let resources = self.paths.resources.as_deref().ok_or(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::MissingSidecar,
        })?;
        let bundle =
            crate::agent_run_microvm::MicroVmBundle::locate(resources, &self.paths.app_data)?;
        Ok(Arc::new(
            bundle
                .replaceable_preview_launcher()
                .with_install_gateways(Arc::clone(&self.install_gateways)),
        ))
    }
}

impl PreviewGuestLauncher for ReloadingPreviewLauncher {
    fn memory_bytes(&self) -> Result<Option<u64>> {
        preview_memory_bytes()
    }

    fn total_memory_bytes(&self) -> Result<Option<u64>> {
        host_total_memory_bytes()
    }

    fn preflight(&self) -> Result<Vec<PreviewUnavailable>> {
        let mut failures = preview_preflight(&self.paths);
        if let Err(error) = crate::agent_run_microvm::check_preview_image(&self.paths.app_data) {
            failures.insert(
                0,
                match error {
                    Error::MicroVmRefused {
                        reason:
                            MicroVmRefusal::MissingGuestImage
                            | MicroVmRefusal::GuestImageOutdated
                            | MicroVmRefusal::GuestLayerUnavailable,
                        ..
                    } => PreviewUnavailable::GuestImage,
                    _ => PreviewUnavailable::GuestImageInvalid,
                },
            );
        }
        Ok(failures)
    }

    fn managed_images(&self) -> Result<BTreeMap<&'static str, String>> {
        self.resolve()?.managed_images()
    }

    fn launch(
        &self,
        request: PreviewLaunchRequest<'_>,
        record: &dyn Fn(PreviewVmOwnership) -> Result<()>,
    ) -> Result<Arc<dyn PreviewGuest>> {
        self.resolve()?.launch(request, record)
    }
}

pub struct SystemPreviewClock;

impl PreviewClock for SystemPreviewClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

struct PreviewLogs {
    bytes: VecDeque<u8>,
    dropped: u64,
}

impl PreviewLogs {
    fn new() -> Self {
        Self { bytes: VecDeque::new(), dropped: 0 }
    }

    fn trim_to(&mut self, capacity: usize) -> Result<()> {
        while self.bytes.len() > capacity {
            self.bytes.pop_front().ok_or_else(state_error)?;
            self.dropped = self.dropped.checked_add(1).ok_or_else(state_error)?;
        }
        Ok(())
    }

    fn push(&mut self, chunk: &[u8], capacity: usize) -> Result<()> {
        for byte in chunk {
            if capacity == 0 {
                self.dropped = self.dropped.checked_add(1).ok_or_else(state_error)?;
                continue;
            }
            if self.bytes.len() == capacity {
                self.trim_to(capacity - 1)?;
            }
            self.bytes.push_back(*byte);
        }
        Ok(())
    }

    fn ends_with(&self, suffix: &[u8]) -> bool {
        if suffix.len() > self.bytes.len() {
            return false;
        }
        let skip = self.bytes.len() - suffix.len();
        self.bytes.iter().skip(skip).eq(suffix.iter())
    }
}

fn masked_value(bytes: Vec<u8>, value: &[u8]) -> Vec<u8> {
    if value.len() < MIN_MASKED_VALUE_BYTES || !bytes.windows(value.len()).any(|part| part == value)
    {
        return bytes;
    }
    let mut masked = Vec::with_capacity(bytes.len());
    let mut rest = bytes.as_slice();
    while let Some(first) = rest.first() {
        match rest.strip_prefix(value) {
            Some(after) => {
                masked.extend_from_slice(MASK);
                rest = after;
            }
            None => {
                masked.push(*first);
                rest = &rest[1..];
            }
        }
    }
    masked
}

fn invalid() -> Error {
    Error::Validation { reason: copy::INVALID_REQUEST_WORKSPACE_RUNTIME.to_owned() }
}

fn state_error() -> Error {
    Error::Ipc { detail: PREVIEW_STATE_POISONED.to_owned() }
}

fn build_stopped(
    live: Arc<Mutex<BTreeMap<PreviewIdentity, PreviewWorkspace>>>,
    stops: watch::Receiver<()>,
    identity: &PreviewIdentity,
) -> LayerBuildStopped {
    let identity = identity.clone();
    Arc::new(move || {
        let preparing = live.lock().is_ok_and(|live| {
            matches!(live.get(&identity), Some(PreviewWorkspace::Preparing { cancelled: false }))
        });
        !preparing || stops.has_changed().is_ok_and(|changed| changed)
    })
}

fn finish_cleanup<T>(operation: Result<T>, cleanup: Result<()>) -> Result<T> {
    match (operation, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(check), Err(cleanup)) => Err(Error::LocalCheckCleanupFailed {
            check: Box::new(check),
            cleanup: Box::new(cleanup),
        }),
    }
}

pub fn cleanup_pending(session: &PreviewSession) -> bool {
    session.cleanup_error
}

pub fn comparison_session_capacity() -> Result<usize> {
    Ok(comparison_capacity_for_memory(preview_memory_bytes()?))
}

#[cfg(target_os = "macos")]
fn preview_memory_bytes() -> Result<Option<u64>> {
    Ok(Some(agents::microvm::host::memory_bytes()?))
}

#[cfg(not(target_os = "macos"))]
fn preview_memory_bytes() -> Result<Option<u64>> {
    Ok(available_preview_memory_bytes())
}

#[cfg(target_os = "macos")]
pub(crate) fn host_total_memory_bytes() -> Result<Option<u64>> {
    preview_memory_bytes()
}

#[cfg(target_os = "linux")]
pub(crate) fn host_total_memory_bytes() -> Result<Option<u64>> {
    Ok(linux_memory_bytes(LINUX_TOTAL_MEMORY_LABEL))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn host_total_memory_bytes() -> Result<Option<u64>> {
    Ok(None)
}

pub fn preview_services_memory_fits(memory: Option<u64>, size: u64) -> bool {
    let required = size.saturating_mul(PREVIEW_SERVICES_MEMORY_SHARE);
    memory.is_some_and(|bytes| bytes >= required)
}

fn comparison_capacity_for_memory(memory: Option<u64>) -> usize {
    let required = PREVIEW_DEFAULT_MEMORY_BYTES
        .saturating_mul(PREVIEW_COMPARISON_CONCURRENT_SESSIONS as u64)
        .saturating_mul(PREVIEW_COMPARISON_MEMORY_FRACTION_DIVISOR);
    if memory.is_some_and(|bytes| bytes >= required) {
        PREVIEW_COMPARISON_CONCURRENT_SESSIONS
    } else {
        PREVIEW_COMPARISON_ON_DEMAND_SESSIONS
    }
}

#[cfg(target_os = "linux")]
fn available_preview_memory_bytes() -> Option<u64> {
    linux_memory_bytes(LINUX_AVAILABLE_MEMORY_LABEL)
}

#[cfg(target_os = "linux")]
fn linux_memory_bytes(label: &str) -> Option<u64> {
    std::fs::read_to_string(LINUX_MEMORY_INFORMATION)
        .ok()?
        .lines()
        .find_map(|line| {
            let amount = line.strip_prefix(label)?;
            amount.split_whitespace().next()?.parse::<u64>().ok()
        })?
        .checked_mul(PREVIEW_MEMORY_KIB_BYTES)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn available_preview_memory_bytes() -> Option<u64> {
    None
}

pub fn session_active(session: &PreviewSession) -> bool {
    !matches!(session.phase, PreviewPhase::Stopped | PreviewPhase::Failed)
}

pub fn active_preview_session_count(store: &SqlStore) -> Result<usize> {
    Ok(store
        .list_preview_sessions_for_recovery()?
        .into_iter()
        .filter(|record| {
            session_active(&record.session) || record.session.guest_running == Some(true)
        })
        .count())
}

pub fn prepare_preview_workspace_recorded(
    authorization: &PreviewStartAuthorization,
    repository_path: &str,
    proposal: &PreviewProposal,
    record: impl FnOnce(&Path) -> Result<()>,
) -> Result<engine_git::PreviewSnapshot> {
    proposal.validate().map_err(|_| invalid())?;
    let workspace = engine_git::materialize_preview_revision_with_record(
        repository_path,
        &authorization.identity().revision,
        record,
    )?;
    let root = if proposal.project_root == "." {
        match std::fs::symlink_metadata(workspace.path()) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
            Ok(_) => {
                Err(Error::Validation { reason: copy::PREVIEW_PROJECT_ROOT_UNAVAILABLE.to_owned() })
            }
            Err(error) => Err(Error::Validation {
                reason: format!(
                    "{PREVIEW_PROJECT_ROOT_UNAVAILABLE}: {error}",
                    PREVIEW_PROJECT_ROOT_UNAVAILABLE = copy::PREVIEW_PROJECT_ROOT_UNAVAILABLE
                ),
            }),
        }
    } else {
        shared_types::repository_configuration::open_repository_directory(
            workspace.path(),
            &proposal.project_root,
        )
        .map(|_| ())
        .map_err(|error| Error::Validation {
            reason: format!(
                "{PREVIEW_PROJECT_ROOT_UNAVAILABLE}: {error}",
                PREVIEW_PROJECT_ROOT_UNAVAILABLE = copy::PREVIEW_PROJECT_ROOT_UNAVAILABLE
            ),
        })
    };
    if let Err(primary) = root {
        return match workspace.remove() {
            Ok(()) => Err(primary),
            Err(cleanup) => Err(Error::LocalCheckCleanupFailed {
                check: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
        };
    }
    Ok(workspace)
}

pub async fn forget_preview_places(
    store: Arc<SqlStore>,
    values: Arc<dyn PreviewValueStore>,
    repository_path: String,
) -> Result<()> {
    let mut listed = Vec::new();
    for profile in [
        RecentRepositoryProfile::Release,
        RecentRepositoryProfile::Development,
        RecentRepositoryProfile::E2e,
    ] {
        listed.extend(store.list_recent_repositories(profile).await?);
    }
    run_blocking(PREVIEW_PLACE_OPERATION, move || {
        let identity = identity_of_present_repository(&repository_path);
        let named = identity.as_ref().ok().and_then(Option::as_deref);
        store.forget_preview_places(&repository_path, named)?;
        for setup in store.preview_setups_of(&repository_path, named)? {
            let other_checkout = listed.iter().find(|entry| {
                identity_of_present_repository(&entry.path)
                    .is_ok_and(|held| held.as_ref() == Some(&setup.repository_identity))
            });
            if let Some(entry) = other_checkout {
                let repository_path = entry.path.clone();
                store.keep_preview_setup(&StoredPreviewSetup { repository_path, ..setup })?;
                continue;
            }
            if setup.holds_values() {
                values.remove(&setup.repository_identity)?;
            }
            store.forget_preview_setup(&setup.repository_identity)?;
        }
        identity.map(|_| ())
    })
    .await
}

fn identity_of_present_repository(repository_path: &str) -> Result<Option<String>> {
    if !Path::new(repository_path).is_dir() {
        return Ok(None);
    }
    let common = engine_git::repository_identity(repository_path)?;
    Ok(Some(repository_identity_from_directory(&common)?.as_str().to_owned()))
}

#[derive(Clone)]
pub struct PreviewService {
    store: Arc<SqlStore>,
    serving: Arc<Mutex<BTreeSet<PreviewIdentity>>>,
    live: Arc<Mutex<BTreeMap<PreviewIdentity, PreviewWorkspace>>>,
    stops: Arc<watch::Sender<()>>,
    route_indexes: Arc<tokio::sync::Mutex<RouteIndexes>>,
    recovery: Result<BTreeMap<PreviewIdentity, PreviewUnavailable>>,
    launcher: Arc<dyn PreviewGuestLauncher>,
    clock: Arc<dyn PreviewClock>,
    logs: Arc<Mutex<BTreeMap<PreviewIdentity, PreviewLogs>>>,
    owner_process_identity: Option<String>,
    peer: bool,
    repository_scope: Option<Arc<RepositoryScope>>,
    scheduler: Option<GitScheduler>,
    guest_layers: Arc<dyn PreviewGuestLayers>,
    service_starter: Arc<dyn PreviewServiceStarter>,
    pub(crate) values: Arc<dyn PreviewValueStore>,
    masks: Arc<Mutex<BTreeMap<PreviewIdentity, Vec<PreviewPlanValue>>>>,
}

type RouteIndexes = VecDeque<(RouteIndexKey, Arc<OnceCell<RouteIndex>>)>;

#[derive(Clone, PartialEq, Eq)]
struct RouteIndexKey {
    repository_path: String,
    revision: String,
    source_prefix: String,
}

enum PreviewWorkspace {
    Preparing {
        cancelled: bool,
    },
    Starting {
        cancelled: bool,
    },
    Live {
        snapshot: engine_git::PreviewSnapshot,
        project_root: String,
        guest: Arc<dyn PreviewGuest>,
        guest_running: bool,
        last_activity: Instant,
    },
}

struct PreviewResidue {
    vms: Vec<PreviewVmOwnership>,
    workspaces: Vec<store::PreviewRecoveryWorkspace>,
    snapshots: Vec<PathBuf>,
}

impl PreviewResidue {
    fn load(store: &SqlStore, identity: &PreviewIdentity, generation: u64) -> Result<Self> {
        let vms = store
            .list_preview_recovery_vms()?
            .into_iter()
            .filter(|vm| &vm.identity == identity && vm.generation == generation)
            .map(|vm| {
                Ok(PreviewVmOwnership {
                    session_id: MicroVmSessionId::try_from(vm.session_id)?,
                    share_path: PathBuf::from(vm.share_path),
                    scratch_path: PathBuf::from(vm.scratch_path),
                    liveness: vm.liveness,
                    launched: true,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let workspaces = store
            .list_preview_recovery_workspaces()?
            .into_iter()
            .filter(|workspace| {
                &workspace.identity == identity && workspace.generation == generation
            })
            .collect();
        let snapshots = store
            .list_preview_recovery_snapshots()?
            .into_iter()
            .filter(|snapshot| &snapshot.identity == identity && snapshot.generation == generation)
            .map(|snapshot| PathBuf::from(snapshot.path))
            .collect();
        Ok(Self { vms, workspaces, snapshots })
    }

    fn is_empty(&self) -> bool {
        self.vms.is_empty() && self.workspaces.is_empty() && self.snapshots.is_empty()
    }
}

impl PreviewService {
    pub fn with_repository_scope(mut self, scope: Arc<RepositoryScope>) -> Self {
        self.repository_scope = Some(scope);
        self
    }

    fn with_repository<T>(
        &self,
        repository_path: &str,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let Some(scope) = &self.repository_scope else {
            return operation();
        };
        let path = Path::new(repository_path);
        scope.require_granted_repository_path(path)?;
        let admission = scope.admit(path)?;
        scope.with_valid_admission(&admission, || admission.with_binding(operation))
    }

    pub fn with_scheduler(mut self, scheduler: GitScheduler) -> Self {
        self.scheduler = Some(scheduler);
        self
    }

    pub(crate) fn store(&self) -> &Arc<SqlStore> {
        &self.store
    }

    pub(crate) async fn scheduled_repository<T>(
        &self,
        repository_path: &str,
        operation: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T>
    where
        T: Serialize + Clone + Send + 'static,
    {
        let (Some(scope), Some(scheduler)) = (&self.repository_scope, &self.scheduler) else {
            return self.with_repository(repository_path, operation);
        };
        let path = PathBuf::from(repository_path);
        scope.require_granted_repository_path(&path)?;
        let job = mutation_submission_job(named_job_for_scope(PREVIEW_REPOSITORY_JOB, &path)?)?;
        let scope = Arc::clone(scope);
        scheduler
            .run(GitOperationKind::ExclusiveRead, Some(path.clone()), Some(job), move |_| {
                let admission = scope.admit(&path)?;
                scope.with_valid_admission(&admission, || admission.with_binding(operation))
            })
            .await
    }

    pub async fn admit_repository(&self, repository_path: &str) -> Result<()> {
        self.scheduled_repository(repository_path, || Ok(())).await
    }

    pub fn from_resources(
        store: Arc<SqlStore>,
        app_data_dir: &Path,
        resource_dir: Option<&Path>,
        guest_layers: Arc<dyn PreviewGuestLayers>,
        install_gateways: Arc<InstallGatewayFactory>,
        values: Arc<dyn PreviewValueStore>,
    ) -> Self {
        if let Err(error) = crate::user_layers::remove_unfinished_builds(app_data_dir) {
            tracing::error!(%error, "unfinished disk builds were not removed");
        }
        let service_starter: Arc<dyn PreviewServiceStarter> = match resource_dir {
            Some(resources) => Arc::new(NativeServiceStarter {
                data_dir: app_data_dir.to_path_buf(),
                resource_dir: resources.to_path_buf(),
                store: Arc::clone(&store),
                install_gateways: Arc::clone(&install_gateways),
            }),
            None => Arc::new(UnavailableServiceStarter),
        };
        let launcher = Arc::new(ReloadingPreviewLauncher {
            paths: PreviewHostPaths {
                app_data: app_data_dir.to_path_buf(),
                resources: resource_dir.map(Path::to_path_buf),
            },
            install_gateways,
        });
        Self::with_launcher_and_clock(store, launcher, Arc::new(SystemPreviewClock), guest_layers)
            .with_service_starter(service_starter)
            .with_value_store(values)
    }

    pub fn with_value_store(mut self, values: Arc<dyn PreviewValueStore>) -> Self {
        self.values = values;
        self
    }

    pub fn with_service_starter(mut self, starter: Arc<dyn PreviewServiceStarter>) -> Self {
        self.service_starter = starter;
        self
    }

    async fn provision_guest_layers(&self, proposal: &PreviewProposal) -> Result<()> {
        let layers = crate::preview_guest_layers::required_layers(proposal)?;
        self.guest_layers.ensure(&layers).await
    }

    fn drain_recorded_residue_with(
        store: &SqlStore,
        launcher: &dyn PreviewGuestLauncher,
        identity: &PreviewIdentity,
        generation: u64,
        require_vm_record: bool,
        unproven_vm_may_be_running: bool,
    ) -> Result<bool> {
        let residue = PreviewResidue::load(store, identity, generation)?;
        let had_vm = !residue.vms.is_empty();
        if require_vm_record && !had_vm {
            return Err(state_error());
        }
        for vm in residue.vms {
            if unproven_vm_may_be_running {
                match &vm.liveness {
                    GuestLiveness::Unknown => {
                        return Err(Error::Ipc { detail: PREVIEW_LIVENESS_UNKNOWN.to_owned() });
                    }
                    GuestLiveness::ProcessIdentity(identity) => {
                        if agents::process_identity_live_json(identity)
                            .map_err(|error| Error::Ipc { detail: error.to_string() })?
                        {
                            return Err(state_error());
                        }
                    }
                    GuestLiveness::ConfirmedStopped(_) => {}
                }
            }
            launcher.recover(&vm)?;
            store.clear_preview_vm(identity.clone(), generation)?;
        }
        for workspace in residue.workspaces {
            engine_git::recover_local_check_worktree(
                Path::new(&workspace.common_path),
                &workspace.name,
                Path::new(&workspace.path),
            )?;
            store.clear_preview_workspace(identity.clone(), generation)?;
        }
        for snapshot in residue.snapshots {
            engine_git::recover_preview_snapshot(&snapshot)?;
            store.clear_preview_snapshot(identity.clone(), generation)?;
        }
        if !PreviewResidue::load(store, identity, generation)?.is_empty() {
            return Err(state_error());
        }
        Ok(had_vm)
    }

    fn drain_recorded_residue(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        require_vm_record: bool,
        unproven_vm_may_be_running: bool,
    ) -> Result<bool> {
        Self::drain_recorded_residue_with(
            &self.store,
            self.launcher.as_ref(),
            identity,
            generation,
            require_vm_record,
            unproven_vm_may_be_running,
        )
    }

    fn recover(
        store: &SqlStore,
        launcher: &dyn PreviewGuestLauncher,
        owner_process_identity: &str,
    ) -> Result<BTreeMap<PreviewIdentity, PreviewUnavailable>> {
        let mut unavailable = BTreeMap::new();
        let mut claims = BTreeMap::new();
        let mut residues = BTreeSet::new();
        let mut unproven_vms = BTreeSet::new();
        for vm in store.list_preview_recovery_vms()? {
            if cfg!(target_os = "linux")
                && vm.owner_process_identity.is_some()
                && vm.liveness == GuestLiveness::Unknown
            {
                unproven_vms.insert(vm.identity.clone());
            }
            residues.insert((vm.identity, vm.generation));
        }
        for workspace in store.list_preview_recovery_workspaces()? {
            residues.insert((workspace.identity, workspace.generation));
        }
        for snapshot in store.list_preview_recovery_snapshots()? {
            residues.insert((snapshot.identity, snapshot.generation));
        }
        for (identity, generation) in residues {
            let outcome = Self::recover_residue(
                store,
                launcher,
                &mut claims,
                &identity,
                generation,
                owner_process_identity,
                &unproven_vms,
            );
            if let Err(error) = outcome {
                Self::report_recovery_failure(store, &identity, generation, &error);
                unavailable.insert(identity, PreviewUnavailable::Workspace);
            }
        }
        let sessions = store.list_preview_sessions_for_recovery()?;
        for record in sessions {
            if record.owner_process_identity.is_some()
                && !unavailable.contains_key(&record.session.identity)
                && let Err(error) = Self::claim_for_recovery(
                    store,
                    &mut claims,
                    &record.session.identity,
                    record.session.generation,
                    owner_process_identity,
                )
            {
                tracing::error!(
                    identity = ?record.session.identity,
                    %error,
                    "preview recovery could not claim a session"
                );
                unavailable.insert(record.session.identity.clone(), PreviewUnavailable::Workspace);
            }
        }
        for (identity, claimed) in claims {
            if claimed && !unavailable.contains_key(&identity) {
                let generation = match store.get_preview_session(identity.clone()) {
                    Ok(Some(session)) => session.generation,
                    Ok(None) => {
                        unavailable.insert(identity, PreviewUnavailable::Session);
                        continue;
                    }
                    Err(error) => {
                        tracing::error!(
                            ?identity,
                            %error,
                            "preview recovery session lookup failed"
                        );
                        unavailable.insert(identity, PreviewUnavailable::Storage);
                        continue;
                    }
                };
                match store.finish_preview_session_recovery(
                    identity.clone(),
                    generation,
                    owner_process_identity.to_owned(),
                ) {
                    Ok(true) => {}
                    Ok(false) => {
                        unavailable.insert(identity, PreviewUnavailable::Workspace);
                    }
                    Err(error) => {
                        Self::report_recovery_failure(store, &identity, generation, &error);
                        unavailable.insert(identity, PreviewUnavailable::Workspace);
                    }
                }
            }
        }
        store.recover_preview_sessions()?;
        Ok(unavailable)
    }

    fn recover_residue(
        store: &SqlStore,
        launcher: &dyn PreviewGuestLauncher,
        claims: &mut BTreeMap<PreviewIdentity, bool>,
        identity: &PreviewIdentity,
        generation: u64,
        owner_process_identity: &str,
        unproven_vms: &BTreeSet<PreviewIdentity>,
    ) -> Result<()> {
        if !Self::claim_for_recovery(store, claims, identity, generation, owner_process_identity)? {
            return Ok(());
        }
        let session = store.get_preview_session(identity.clone())?.ok_or_else(state_error)?;
        Self::drain_recorded_residue_with(
            store,
            launcher,
            identity,
            generation,
            false,
            session.cleanup_error || unproven_vms.contains(identity),
        )
        .map(|_| ())
    }

    fn report_recovery_failure(
        store: &SqlStore,
        identity: &PreviewIdentity,
        generation: u64,
        error: &Error,
    ) {
        if let Err(record_error) = Self::record_recovery_error(store, identity, generation, error) {
            tracing::error!(
                ?identity,
                %record_error,
                %error,
                "preview recovery failed to record a session error"
            );
        }
    }

    fn record_recovery_error(
        store: &SqlStore,
        identity: &PreviewIdentity,
        generation: u64,
        error: &Error,
    ) -> Result<()> {
        let session = store.get_preview_session(identity.clone())?.ok_or_else(state_error)?;
        let mut logs =
            PreviewLogs { bytes: session.logs.into(), dropped: session.dropped_log_bytes };
        logs.push(format!("{error}\n").as_bytes(), PREVIEW_LOG_CAPACITY_BYTES)?;
        store.put_preview_logs(
            identity.clone(),
            generation,
            logs.bytes.into_iter().collect(),
            logs.dropped,
        )
    }

    fn claim_for_recovery(
        store: &SqlStore,
        claims: &mut BTreeMap<PreviewIdentity, bool>,
        identity: &PreviewIdentity,
        generation: u64,
        owner_process_identity: &str,
    ) -> Result<bool> {
        if let Some(claimed) = claims.get(identity) {
            return Ok(*claimed);
        }
        let record =
            store.get_durable_preview_session(identity.clone())?.ok_or_else(state_error)?;
        if record.session.generation != generation {
            return Err(state_error());
        }
        if let Some(owner) = &record.owner_process_identity
            && agents::process_identity_live_json(owner)
                .map_err(|error| Error::Ipc { detail: error.to_string() })?
        {
            claims.insert(identity.clone(), false);
            return Ok(false);
        }
        let claimed = store.claim_preview_session_owner(
            identity.clone(),
            generation,
            record.owner_process_identity,
            owner_process_identity.to_owned(),
        )?;
        claims.insert(identity.clone(), claimed);
        Ok(claimed)
    }

    fn register_preparing(
        live: &mut BTreeMap<PreviewIdentity, PreviewWorkspace>,
        session: &PreviewSession,
    ) -> Result<()> {
        if live.contains_key(&session.identity) {
            return Err(invalid());
        }
        live.insert(session.identity.clone(), PreviewWorkspace::Preparing { cancelled: false });
        Ok(())
    }

    fn enter_service_build(&self, session: &PreviewSession) -> Result<bool> {
        let live = self.live.lock().map_err(|_| state_error())?;
        let preparing = matches!(
            live.get(&session.identity),
            Some(PreviewWorkspace::Preparing { cancelled: false })
        );
        if preparing {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::BuildingServices,
                None,
                None,
                false,
            )?;
        }
        Ok(preparing)
    }

    fn fail_preparation(
        &self,
        session: &PreviewSession,
        failure: PreviewFailure,
        cleanup_error: bool,
    ) -> Result<()> {
        let recovery =
            self.drain_recorded_residue(&session.identity, session.generation, false, false);
        let cleanup_error = cleanup_error || recovery.is_err();
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Preparing { cancelled } => cancelled,
            PreviewWorkspace::Starting { .. } | PreviewWorkspace::Live { .. } => {
                return Err(state_error());
            }
        };
        if cancelled && !cleanup_error {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Stopped,
                None,
                Some(PreviewStopReason::Cancelled),
                false,
            )?;
        } else {
            self.store.advance_preview_session(
                session.identity.clone(),
                session.generation,
                PreviewPhase::Failed,
                Some(failure),
                None,
                cleanup_error,
            )?;
        }
        recovery.map(|_| ())
    }

    fn discard_preparation(
        &self,
        session: PreviewSession,
        workspace: engine_git::PreviewSnapshot,
        reason: PreviewStopReason,
    ) -> Result<()> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Preparing { cancelled } => cancelled,
            PreviewWorkspace::Starting { .. } | PreviewWorkspace::Live { .. } => {
                return Err(state_error());
            }
        };
        let reason = if cancelled { PreviewStopReason::Cancelled } else { reason };
        let transition = if cancelled {
            Ok(())
        } else {
            self.store
                .advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Stopping,
                    None,
                    Some(reason),
                    false,
                )
                .map(|_| ())
        };
        let cleanup =
            self.drain_recorded_residue(&session.identity, session.generation, false, false);
        let cleanup_failed = cleanup.is_err();
        if cleanup_failed {
            workspace.preserve();
        } else {
            drop(workspace);
        }
        match cleanup_failed {
            false => {
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    PreviewPhase::Stopped,
                    None,
                    Some(reason),
                    false,
                )?;
            }
            true => {
                self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    PreviewPhase::Failed,
                    Some(PreviewFailure::Cleanup),
                    Some(PreviewStopReason::CleanupFailed),
                    true,
                )?;
            }
        }
        finish_cleanup(transition, cleanup.map(|_| ()))
    }

    pub fn new(store: Arc<SqlStore>) -> Self {
        Self::with_launcher_and_clock(
            store,
            Arc::new(UnavailablePreviewLauncher),
            Arc::new(SystemPreviewClock),
            Arc::new(UnavailableGuestLayers),
        )
    }

    pub fn peer(store: Arc<SqlStore>) -> Self {
        Self {
            store,
            live: Arc::new(Mutex::new(BTreeMap::new())),
            serving: Arc::new(Mutex::new(BTreeSet::new())),
            stops: Arc::new(watch::Sender::new(())),
            route_indexes: Arc::default(),
            recovery: Ok(BTreeMap::new()),
            launcher: Arc::new(UnavailablePreviewLauncher),
            clock: Arc::new(SystemPreviewClock),
            logs: Arc::new(Mutex::new(BTreeMap::new())),
            owner_process_identity: None,
            peer: true,
            repository_scope: None,
            scheduler: None,
            guest_layers: Arc::new(UnavailableGuestLayers),
            service_starter: Arc::new(UnavailableServiceStarter),
            values: Arc::new(UnavailableValueStore),
            masks: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn with_launcher_and_clock(
        store: Arc<SqlStore>,
        launcher: Arc<dyn PreviewGuestLauncher>,
        clock: Arc<dyn PreviewClock>,
        guest_layers: Arc<dyn PreviewGuestLayers>,
    ) -> Self {
        let (owner_process_identity, recovery) = match agents::current_process_identity_json() {
            Ok(owner) => {
                let recovery = Self::recover(&store, launcher.as_ref(), &owner);
                (Some(owner), recovery)
            }
            Err(error) => (None, Err(Error::Ipc { detail: error.to_string() })),
        };
        Self {
            store,
            live: Arc::new(Mutex::new(BTreeMap::new())),
            serving: Arc::new(Mutex::new(BTreeSet::new())),
            stops: Arc::new(watch::Sender::new(())),
            route_indexes: Arc::default(),
            recovery,
            launcher,
            clock,
            logs: Arc::new(Mutex::new(BTreeMap::new())),
            owner_process_identity,
            peer: false,
            repository_scope: None,
            scheduler: None,
            guest_layers,
            service_starter: Arc::new(UnavailableServiceStarter),
            values: Arc::new(UnavailableValueStore),
            masks: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn save_proposals(
        &self,
        identity: PreviewIdentity,
        layers: Vec<PreviewProposalLayer>,
        context: ResolutionContext,
        expected_prior_digest: Option<String>,
    ) -> Result<String> {
        identity.validate().map_err(|_| invalid())?;
        let proposal = resolve_preview_proposal(&layers, &context)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        self.store.put_preview_layers(identity, layers, proposal, expected_prior_digest)
    }

    pub fn set_backend(
        &self,
        identity: PreviewIdentity,
        backend: Option<PreviewBackend>,
    ) -> Result<()> {
        let live = self.live.lock().map_err(|_| state_error())?;
        if live.keys().any(|running| running.repository_identity == identity.repository_identity) {
            return Err(Error::Validation { reason: copy::BACKEND_WHILE_RUNNING.to_owned() });
        }
        self.store.set_preview_backend(identity, backend)
    }

    pub async fn preflight(&self) -> Result<Vec<PreviewUnavailable>> {
        let launcher = Arc::clone(&self.launcher);
        crate::blocking::run_blocking(PREVIEW_REPOSITORY_JOB, move || launcher.preflight()).await
    }

    pub async fn configuration_source(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
        context: &ResolutionContext,
        detection_only: bool,
    ) -> Result<PreviewConfigurationOutcome> {
        self.ranked_source(repository_path, identity, context, detection_only, true).await
    }

    async fn ranked_source(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
        context: &ResolutionContext,
        detection_only: bool,
        by_pull_request: bool,
    ) -> Result<PreviewConfigurationOutcome> {
        identity.validate().map_err(|_| invalid())?;
        let images = match self.managed_images().await? {
            Ok(images) => images,
            Err(reason) => return Ok(PreviewConfigurationOutcome::Unavailable(reason)),
        };
        let path = repository_path.to_owned();
        let revision = identity.revision.clone();
        let context = context.clone();
        let pull_request_id = RecordId::parse(&identity.pull_request_id)?;
        let pull_request = self.store.find_pull_request(pull_request_id).await?;
        let compared = pull_request
            .filter(|_| by_pull_request)
            .and_then(|found| Some((found.base_oid?, found.head_oid)));
        let choices = self.setup_choices(identity)?;
        self.scheduled_repository(repository_path, move || {
            Ok(crate::preview_configuration::preview_configuration(
                &path,
                &revision,
                &context,
                &|toolchain| images.get(toolchain).cloned(),
                detection_only,
                compared.as_ref().map(|(base, head)| [base.as_str(), head.as_str()]),
                &choices,
            ))
        })
        .await
    }

    async fn managed_images(
        &self,
    ) -> Result<std::result::Result<BTreeMap<&'static str, String>, PreviewUnavailable>> {
        let launcher = Arc::clone(&self.launcher);
        let images = crate::blocking::run_blocking(PREVIEW_REPOSITORY_JOB, move || {
            launcher.managed_images()
        });
        match images.await {
            Ok(images) => Ok(Ok(images)),
            Err(Error::MicroVmRefused { stage, reason }) => Ok(Err(match reason {
                MicroVmRefusal::GuestLayerUnavailable
                | MicroVmRefusal::GuestImageOutdated
                | MicroVmRefusal::MissingGuestImage => PreviewUnavailable::GuestImage,
                MicroVmRefusal::InvalidGuestDigest => PreviewUnavailable::GuestImageInvalid,
                MicroVmRefusal::MissingSidecar
                | MicroVmRefusal::SidecarDigestMismatch
                | MicroVmRefusal::SidecarChangeableByOthers => PreviewUnavailable::Sidecars,
                reason => return Err(Error::MicroVmRefused { stage, reason }),
            })),
            Err(error) => Err(error),
        }
    }

    pub async fn configuration_has_comments(
        &self,
        repository_path: &str,
    ) -> Result<std::result::Result<bool, PreviewRejection>> {
        let path = repository_path.to_owned();
        self.scheduled_repository(repository_path, move || {
            Ok(crate::preview_configuration::configuration_has_comments(&path))
        })
        .await
    }

    pub async fn edit_configuration(
        &self,
        repository_path: &str,
        identity: PreviewIdentity,
        edit: PreviewConfigurationEdit,
    ) -> Result<PreviewConfigurationOutcome> {
        let context = match self.configuration_context(repository_path, &identity).await? {
            Ok(context) => context,
            Err(reason) => return Ok(PreviewConfigurationOutcome::Unavailable(reason)),
        };
        let settings = self.settings(identity.clone())?;
        let layers = match self.store.get_preview_layers(identity.clone())? {
            Some(layers) => layers,
            None => {
                match self.configuration_source(repository_path, &identity, &context, false).await?
                {
                    PreviewConfigurationOutcome::Draft(draft) => draft.layers,
                    refused => return Ok(refused),
                }
            }
        };
        let images = match self.managed_images().await? {
            Ok(images) => images,
            Err(reason) => return Ok(PreviewConfigurationOutcome::Unavailable(reason)),
        };
        let path = repository_path.to_owned();
        let revision = identity.revision.clone();
        let edited = self
            .scheduled_repository(repository_path, move || {
                crate::preview_configuration::edit_preview_configuration(
                    &path,
                    &revision,
                    layers,
                    edit,
                    &|toolchain| images.get(toolchain).cloned(),
                    &context,
                )
            })
            .await?;
        if let PreviewConfigurationOutcome::Draft(draft) = &edited {
            self.save_proposals(
                identity,
                draft.layers.clone(),
                draft.context.clone(),
                settings.map(|settings| settings.proposal_sha256),
            )?;
        }
        Ok(edited)
    }

    pub async fn export_configuration(
        &self,
        repository_path: &str,
        proposal: PreviewProposal,
    ) -> Result<PreviewExportOutcome> {
        let path = repository_path.to_owned();
        self.scheduled_repository(repository_path, move || {
            Ok(crate::preview_configuration::write_preview_configuration(&path, &proposal))
        })
        .await
    }

    pub fn copy_configuration(
        &self,
        source: PreviewIdentity,
        target: PreviewIdentity,
    ) -> Result<()> {
        let running = self.live.lock().map_err(|_| state_error())?.contains_key(&target);
        if running
            || source.repository_identity != target.repository_identity
            || source.pull_request_id != target.pull_request_id
        {
            return Err(invalid());
        }
        let held = self.settings(source)?.ok_or_else(invalid)?.proposal;
        let proposal = PreviewProposal { recipe: None, ..held };
        let prior = self.settings(target.clone())?.map(|settings| settings.proposal_sha256);
        let layer = PreviewProposalLayer { scope: ConfigurationScope::Repository, proposal };
        self.save_proposals(target, vec![layer], ResolutionContext::default(), prior).map(|_| ())
    }

    pub async fn kept_place(&self, identity: PreviewIdentity) -> Result<Option<String>> {
        let store = Arc::clone(&self.store);
        run_blocking(PREVIEW_PLACE_OPERATION, move || store.preview_place(&identity)).await
    }

    pub async fn keep_place(
        &self,
        repository_path: &str,
        identity: PreviewIdentity,
        route: String,
    ) -> Result<()> {
        let store = Arc::clone(&self.store);
        let place = StoredPreviewPlace {
            repository_path: repository_path.to_owned(),
            repository_identity: identity.repository_identity,
            pull_request_id: identity.pull_request_id,
            route,
        };
        run_blocking(PREVIEW_PLACE_OPERATION, move || store.keep_preview_place(&place)).await
    }

    pub async fn file_routes(
        &self,
        repository_path: &str,
        revision: String,
        source_prefix: String,
        path: String,
        cancel: Arc<AtomicBool>,
    ) -> Result<PreviewFileRoutes> {
        if let Some(scope) = &self.repository_scope {
            scope.require_granted_repository_path(Path::new(repository_path))?;
        }
        let repository_path = repository_path.to_owned();
        let key = RouteIndexKey { repository_path, revision, source_prefix };
        let cell = {
            let mut indexes = self.route_indexes.lock().await;
            match indexes.iter().find(|(held, _)| *held == key) {
                Some((_, cell)) => Arc::clone(cell),
                None => {
                    let cell = Arc::<OnceCell<RouteIndex>>::default();
                    indexes.push_back((key.clone(), Arc::clone(&cell)));
                    if indexes.len() > MAX_CACHED_ROUTE_INDEXES {
                        indexes.pop_front();
                    }
                    cell
                }
            }
        };
        let index = cell.get_or_try_init(|| self.route_index(key, &cancel)).await?;
        Ok(index.showing(&path))
    }

    async fn route_index(&self, key: RouteIndexKey, cancel: &AtomicBool) -> Result<RouteIndex> {
        let RouteIndexKey { repository_path, revision, source_prefix } = key;
        let read = {
            let repository_path = repository_path.clone();
            move |checkpoint: &dyn Fn() -> Result<()>| {
                RouteIndex::read(&repository_path, &revision, &source_prefix, checkpoint)
            }
        };
        let (Some(scope), Some(scheduler)) = (&self.repository_scope, &self.scheduler) else {
            return self.with_repository(&repository_path, || read(&|| Ok(())));
        };
        let path = PathBuf::from(&repository_path);
        let job = mutation_submission_job(named_job_for_scope(PREVIEW_ROUTE_JOB, &path)?)?;
        let scope = Arc::clone(scope);
        scheduler
            .run_owned_cancellable(
                GitOperationKind::BackgroundRead,
                Some(path.clone()),
                Some(job),
                cancel,
                move |context| {
                    let admission = scope.admit(&path)?;
                    scope.with_valid_admission(&admission, || {
                        admission.with_binding(|| read(&|| context.checkpoint()))
                    })
                },
            )
            .await
    }

    pub async fn configuration_context(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
    ) -> Result<std::result::Result<ResolutionContext, PreviewUnavailable>> {
        let request = StartPreviewRequest {
            repository_path: repository_path.to_owned(),
            identity: identity.clone(),
        };
        request.validate().map_err(|_| invalid())?;
        self.check_source(&request).await
    }

    pub async fn read_configuration(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
        detection_only: bool,
    ) -> Result<PreviewConfigurationOutcome> {
        let context = match self.configuration_context(repository_path, identity).await? {
            Ok(context) => context,
            Err(reason) => return Ok(PreviewConfigurationOutcome::Unavailable(reason)),
        };
        self.configuration_source(repository_path, identity, &context, detection_only).await
    }

    async fn checkout_draft(
        &self,
        repository_path: &str,
        identity: &PreviewIdentity,
    ) -> Result<Option<std::result::Result<PreviewConfigurationDraft, PreviewRejection>>> {
        let Ok(context) = self.configuration_context(repository_path, identity).await? else {
            return Ok(None);
        };
        let Ok(images) = self.managed_images().await? else {
            return Ok(None);
        };
        let path = repository_path.to_owned();
        let revision = identity.revision.clone();
        self.scheduled_repository(repository_path, move || {
            crate::preview_configuration::checkout_configuration(
                &path,
                &revision,
                &context,
                &|toolchain| images.get(toolchain).cloned(),
            )
        })
        .await
    }

    pub async fn use_checkout_configuration(
        &self,
        repository_path: &str,
        identity: PreviewIdentity,
    ) -> Result<PreviewConfigurationOutcome> {
        Ok(match self.checkout_draft(repository_path, &identity).await? {
            Some(Ok(draft)) => {
                let prior = self.settings(identity.clone())?.map(|held| held.proposal_sha256);
                let (layers, context) = (draft.layers.clone(), draft.context.clone());
                self.save_proposals(identity, layers, context, prior)?;
                PreviewConfigurationOutcome::Draft(Box::new(draft))
            }
            Some(Err(rejection)) => PreviewConfigurationOutcome::Rejected(rejection),
            None => PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Configuration),
        })
    }

    pub async fn open_review(
        &self,
        common: &Path,
        repository_path: &str,
        pull_request_id: &str,
        revision: &str,
    ) -> Result<PreviewReview> {
        let identity = match self.resolve_identity(common, pull_request_id, revision).await? {
            PreviewIdentityOutcome::Identity(identity) => identity,
            PreviewIdentityOutcome::Unavailable(reason) => {
                return Ok(PreviewReview::Unavailable(reason));
            }
        };
        let (mut preconditions, preflight_error) = match self.preflight().await {
            Ok(preconditions) => (preconditions, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let mut settings = self.settings(identity.clone())?;
        let readable =
            preflight_error.is_none() && !preconditions.iter().any(|reason| reason.is_image());
        let mut foreign_commands = false;
        if readable {
            let own = self.read_configuration(repository_path, &identity, false).await;
            match settings.clone() {
                Some(held) => match own {
                    Ok(PreviewConfigurationOutcome::Draft(draft))
                        if draft.source == PreviewConfigurationSource::Detected
                            && !same_commands(&held.proposal, &draft.proposal) =>
                    {
                        let context = &draft.context;
                        match self
                            .ranked_source(repository_path, &identity, context, true, false)
                            .await?
                        {
                            PreviewConfigurationOutcome::Draft(earlier)
                                if same_from_repository(&earlier.proposal, &held.proposal) =>
                            {
                                let prior = Some(held.proposal_sha256);
                                let (layers, context) = (draft.layers, draft.context);
                                self.save_proposals(identity.clone(), layers, context, prior)?;
                                settings = self.settings(identity.clone())?;
                            }
                            earlier => foreign_commands = !from_revision(&earlier, &held.proposal),
                        }
                    }
                    own => {
                        foreign_commands = own.is_ok_and(|own| !from_revision(&own, &held.proposal))
                    }
                },
                None => match own? {
                    PreviewConfigurationOutcome::Draft(draft) => {
                        let draft = *draft;
                        self.save_proposals(identity.clone(), draft.layers, draft.context, None)?;
                        settings = self.settings(identity.clone())?;
                    }
                    PreviewConfigurationOutcome::Rejected(_) => {
                        preconditions.push(PreviewUnavailable::Configuration)
                    }
                    PreviewConfigurationOutcome::Unavailable(reason)
                        if preconditions.contains(&reason) => {}
                    PreviewConfigurationOutcome::Unavailable(reason) => preconditions.push(reason),
                },
            }
        }
        if settings.as_ref().is_some_and(|held| {
            crate::preview_guest_layers::required_layers(&held.proposal).is_err()
        }) {
            preconditions.push(PreviewUnavailable::GuestCommand);
        }
        let offer = match readable {
            true => self.checkout_draft(repository_path, &identity).await.ok().flatten(),
            false => None,
        };
        let checkout_offered = offer.is_some_and(|draft| {
            !draft.is_ok_and(|draft| {
                settings.as_ref().is_some_and(|held| same_commands(&held.proposal, &draft.proposal))
            })
        });
        let session = self.session(identity.clone())?;
        Ok(PreviewReview::Opened(Box::new(PreviewReviewState {
            identity,
            foreign_commands,
            checkout_offered,
            settings,
            session,
            preconditions,
            preflight_error,
            images: None,
        })))
    }

    pub fn authorize(
        &self,
        identity: PreviewIdentity,
        authorization: PreviewLocalAuthorization,
    ) -> Result<()> {
        self.store.set_preview_authorization(identity, authorization)
    }

    pub fn approve(
        &self,
        identity: PreviewIdentity,
        expected_proposal_digest: String,
        approval: PreviewApproval,
    ) -> Result<()> {
        self.store.approve_preview_proposal(identity, expected_proposal_digest, approval)
    }

    pub fn settings(&self, identity: PreviewIdentity) -> Result<Option<PreviewSettings>> {
        self.store.get_preview_settings(identity)
    }

    pub fn settings_outcome(&self, identity: PreviewIdentity) -> Result<PreviewSettingsOutcome> {
        Ok(match self.settings(identity)? {
            Some(settings) => PreviewSettingsOutcome::Settings(Box::new(settings)),
            None => PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Configuration),
        })
    }

    pub async fn resolve_identity(
        &self,
        common: &Path,
        pull_request_id: &str,
        revision: &str,
    ) -> Result<PreviewIdentityOutcome> {
        let repository_identity = repository_identity_from_directory(common)?;
        let common_path = LocalDirectoryPath::parse(common.to_str().ok_or_else(invalid)?)?;
        let Some(repository) = self.store.find_repository_by_canonical_git_dir(common_path).await?
        else {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository));
        };
        let Some(link) =
            self.store.find_repository_provider_link_by_local_repository(repository.id).await?
        else {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository));
        };
        let Ok(id) = RecordId::parse(pull_request_id) else {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::PullRequest));
        };
        let Some(pull_request) = self.store.find_pull_request(id).await? else {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::PullRequest));
        };
        if pull_request.provider_repository_id != link.provider_repository_id {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::PullRequest));
        }
        if !preview_revision_is_current(
            revision,
            pull_request.head_oid.as_str(),
            pull_request.base_oid.as_ref().map(|oid| oid.as_str()),
        ) {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Revision));
        }
        let identity = PreviewIdentity {
            repository_identity: repository_identity.as_str().to_owned(),
            provider_repository_id: link.provider_repository_id.as_str().to_owned(),
            pull_request_id: pull_request.id.as_str().to_owned(),
            revision: revision.to_owned(),
        };
        if identity.validate().is_err() {
            return Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Revision));
        }
        Ok(PreviewIdentityOutcome::Identity(identity))
    }

    pub async fn resolve_comparison(
        &self,
        common: &Path,
        pull_request_id: &str,
    ) -> Result<PreviewComparisonIdentityOutcome> {
        let Ok(id) = RecordId::parse(pull_request_id) else {
            return Ok(PreviewComparisonIdentityOutcome::Unavailable(
                PreviewUnavailable::PullRequest,
            ));
        };
        let Some(pull_request) = self.store.find_pull_request(id).await? else {
            return Ok(PreviewComparisonIdentityOutcome::Unavailable(
                PreviewUnavailable::PullRequest,
            ));
        };
        let after =
            self.resolve_identity(common, pull_request_id, pull_request.head_oid.as_str()).await?;
        if let PreviewIdentityOutcome::Unavailable(reason) = &after {
            return Ok(PreviewComparisonIdentityOutcome::Unavailable(*reason));
        }
        let before = match pull_request.base_oid {
            Some(base) => self.resolve_identity(common, pull_request_id, base.as_str()).await?,
            None => PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Revision),
        };
        Ok(PreviewComparisonIdentityOutcome::Comparison(Box::new(PreviewComparisonIdentities {
            before,
            after,
        })))
    }

    pub fn session(&self, identity: PreviewIdentity) -> Result<PreviewSessionOutcome> {
        if self.peer {
            return Ok(match self.store.get_durable_preview_session(identity) {
                Ok(Some(record))
                    if matches!(
                        record.session.phase,
                        PreviewPhase::Stopped | PreviewPhase::Failed
                    ) && !record.session.cleanup_error =>
                {
                    match PreviewResidue::load(
                        &self.store,
                        &record.session.identity,
                        record.session.generation,
                    ) {
                        Ok(residue) if !residue.is_empty() => {
                            PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
                        }
                        Ok(_) => PreviewSessionOutcome::Session(record.session),
                        Err(error) => return Err(error),
                    }
                }
                Ok(Some(record)) if cleanup_pending(&record.session) => {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
                }
                Ok(Some(record))
                    if !matches!(
                        record.session.phase,
                        PreviewPhase::Stopped | PreviewPhase::Failed
                    ) && record
                        .owner_process_identity
                        .as_deref()
                        .map(agents::process_identity_live_json)
                        .transpose()
                        .map_err(|error| Error::Ipc { detail: error.to_string() })?
                        != Some(true) =>
                {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
                }
                Ok(Some(record)) => PreviewSessionOutcome::Session(record.session),
                Ok(None) => PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session),
                Err(error) => return Err(error),
            });
        }
        self.poll_session(identity, true)
    }

    pub fn publish_adapter(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        adapter: PreviewAdapterSnapshot,
        changed_paths: Option<Vec<String>>,
    ) -> Result<bool> {
        let Some(source_prefix) = self.source_prefix(&identity, generation)? else {
            return Ok(false);
        };
        crate::preview_mapping::publish(
            &self.store,
            identity,
            generation,
            source_prefix,
            adapter,
            changed_paths,
        )
    }

    pub fn source_prefix(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
    ) -> Result<Option<String>> {
        let live = self.live.lock().map_err(|_| state_error())?;
        let Some(PreviewWorkspace::Live { project_root, .. }) = live.get(identity) else {
            return Ok(None);
        };
        let current = self
            .store
            .get_preview_session(identity.clone())?
            .is_some_and(|session| session.generation == generation);
        Ok(current
            .then(|| if project_root == "." { String::new() } else { format!("{project_root}/") }))
    }

    pub fn bootstrap_url(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
    ) -> Result<Option<String>> {
        let PreviewSessionOutcome::Session(session) = self.session(identity.clone())? else {
            return Ok(None);
        };
        if session.generation != generation
            || !matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
        {
            return Ok(None);
        }
        let live = self.live.lock().map_err(|_| state_error())?;
        match live.get(identity) {
            Some(PreviewWorkspace::Live { guest, .. }) => guest.bootstrap_url(),
            _ => Ok(None),
        }
    }

    pub fn probe_route(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        route: &str,
    ) -> Result<Option<u16>> {
        let PreviewSessionOutcome::Session(session) = self.session(identity.clone())? else {
            return Ok(None);
        };
        if session.generation != generation
            || !matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
        {
            return Ok(None);
        }
        let live = self.live.lock().map_err(|_| state_error())?;
        match live.get(identity) {
            Some(PreviewWorkspace::Live { guest, .. }) => guest.probe_route(route).map(Some),
            _ => Ok(None),
        }
    }

    fn poll_session(
        &self,
        identity: PreviewIdentity,
        activity: bool,
    ) -> Result<PreviewSessionOutcome> {
        let unavailable = match &self.recovery {
            Ok(unavailable) => unavailable,
            Err(error) => return Err(error.clone()),
        };
        if let Some(reason) = unavailable.get(&identity) {
            return Ok(PreviewSessionOutcome::Unavailable(*reason));
        }
        let record = match self.store.get_durable_preview_session(identity.clone()) {
            Ok(Some(record)) => record,
            Ok(None) => {
                let live = self.live.lock().map_err(|_| state_error())?;
                return Ok(if live.contains_key(&identity) {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session)
                } else {
                    PreviewSessionOutcome::Absent
                });
            }
            Err(error) => return Err(error),
        };
        let mut session = record.session;
        if matches!(session.phase, PreviewPhase::Stopped | PreviewPhase::Failed)
            && !cleanup_pending(&session)
        {
            match PreviewResidue::load(&self.store, &identity, session.generation) {
                Ok(residue) if !residue.is_empty() => {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
                }
                Ok(_) => {}
                Err(error) => return Err(error),
            }
        }
        if record.stop_requested
            && session.phase != PreviewPhase::Stopped
            && (session.phase != PreviewPhase::Failed || cleanup_pending(&session))
        {
            return self.stop(identity, session.generation);
        }
        let mut live = self.live.lock().map_err(|_| state_error())?;
        if !live.contains_key(&identity)
            && !matches!(
                session.phase,
                PreviewPhase::Stopped | PreviewPhase::Failed | PreviewPhase::Stopping
            )
            && record
                .owner_process_identity
                .as_deref()
                .map(agents::process_identity_live_json)
                .transpose()
                .map_err(|error| Error::Ipc { detail: error.to_string() })?
                == Some(true)
        {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime));
        }
        let mut terminal = None;
        let mut guest_failure = None;
        if let Some(PreviewWorkspace::Live { guest, guest_running, last_activity, .. }) =
            live.get_mut(&identity)
        {
            let logs_result = guest.logs();
            let exit = if *guest_running { guest.wait() } else { Ok(None) };
            if let Ok(chunks) = &logs_result {
                let mut logs = self.logs.lock().map_err(|_| state_error())?;
                if logs.is_empty() {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
                }
                let capacity = PREVIEW_LOG_CAPACITY_BYTES / logs.len();
                let Some(buffer) = logs.get_mut(&identity) else {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
                };
                for chunk in chunks {
                    buffer.push(chunk, capacity)?;
                }
            }
            match (logs_result, exit) {
                (Err(error), _) => {
                    terminal = Some((PreviewStopReason::Completed, Some(PreviewFailure::Guest)));
                    guest_failure = Some(error);
                }
                (Ok(_), Ok(None))
                    if *guest_running
                        && self.clock.now().saturating_duration_since(*last_activity)
                            >= PREVIEW_IDLE_TIMEOUT =>
                {
                    terminal = Some((PreviewStopReason::Completed, None));
                }
                (Ok(_), Ok(None)) => {
                    if activity {
                        *last_activity = self.clock.now();
                    }
                }
                (Ok(_), Ok(Some(()))) => {
                    terminal = Some((PreviewStopReason::Completed, Some(PreviewFailure::Guest)));
                }
                (Ok(_), Err(error)) => {
                    let failure = match &error {
                        Error::MicroVmRefused {
                            reason: MicroVmRefusal::GuestTaskTimedOut, ..
                        } => PreviewFailure::TimeLimit,
                        _ => PreviewFailure::Guest,
                    };
                    terminal = Some((PreviewStopReason::Completed, Some(failure)));
                    guest_failure = Some(error);
                }
            }
        }
        drop(live);
        if let Some((reason, failure)) = terminal {
            let stopped = self.stop_live(identity.clone(), session.generation, reason, failure);
            if let Some(error) = &guest_failure {
                self.record_session_error(&identity, session.generation, error)?;
            }
            stopped?;
            session = match self.store.get_preview_session(identity.clone()) {
                Ok(Some(session)) => session,
                Ok(None) => {
                    return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
                }
                Err(error) => return Err(error),
            };
        }
        let persisted_logs = session.logs.clone();
        let persisted_dropped_log_bytes = session.dropped_log_bytes;
        let logs = self.logs.lock().map_err(|_| state_error())?;
        if let Some(logs) = logs.get(&identity) {
            session.logs = self.masked(&identity, logs.bytes.iter().copied().collect())?;
            session.dropped_log_bytes = logs.dropped;
        }
        drop(logs);
        if session.logs != persisted_logs
            || session.dropped_log_bytes != persisted_dropped_log_bytes
        {
            self.persist_session_logs(&session)?;
        }
        let live = self.live.lock().map_err(|_| state_error())?;
        if let Some(PreviewWorkspace::Live { guest, guest_running, .. }) = live.get(&identity) {
            session.guest_running = Some(*guest_running);
            session.snapshot_residue = session.cleanup_error.then_some(true);
            if matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready) {
                session.endpoint = guest.endpoint();
            }
        } else if !session.cleanup_error {
            session.guest_running = Some(false);
            session.snapshot_residue = Some(false);
        } else {
            let pending = self.store.list_preview_recovery_snapshots()?;
            session.snapshot_residue = pending
                .iter()
                .any(|snapshot| {
                    snapshot.identity == identity && snapshot.generation == session.generation
                })
                .then_some(true);
        }
        Ok(PreviewSessionOutcome::Session(session))
    }

    async fn check_source(
        &self,
        request: &StartPreviewRequest,
    ) -> Result<std::result::Result<ResolutionContext, PreviewUnavailable>> {
        let pull_request_id = RecordId::parse(&request.identity.pull_request_id)?;
        let repository_path = request.repository_path.clone();
        let (common, branch_name, worktree_identity, actual) = self
            .scheduled_repository(&request.repository_path, move || {
                let common = engine_git::repository_identity(&repository_path)?;
                let (worktree_path, branch_name) =
                    engine_git::preview_source_context(&repository_path)?;
                let worktree_identity =
                    repository_identity_from_directory(&worktree_path)?.as_str().to_owned();
                let actual = repository_identity_from_directory(&common)?.as_str().to_owned();
                Ok((common, branch_name, worktree_identity, actual))
            })
            .await?;
        if actual != request.identity.repository_identity {
            return Ok(Err(PreviewUnavailable::Repository));
        }
        let local_path = LocalDirectoryPath::parse(common.to_str().ok_or_else(invalid)?)?;
        let Some(local_repository) =
            self.store.find_repository_by_canonical_git_dir(local_path).await?
        else {
            return Ok(Err(PreviewUnavailable::Repository));
        };
        let Some(link) = self
            .store
            .find_repository_provider_link_by_local_repository(local_repository.id)
            .await?
        else {
            return Ok(Err(PreviewUnavailable::Repository));
        };
        if link.provider_repository_id.as_str() != request.identity.provider_repository_id {
            return Ok(Err(PreviewUnavailable::Repository));
        }
        let Some(pull_request) = self.store.find_pull_request(pull_request_id).await? else {
            return Ok(Err(PreviewUnavailable::PullRequest));
        };
        if pull_request.provider_repository_id != link.provider_repository_id {
            return Ok(Err(PreviewUnavailable::PullRequest));
        }
        if !preview_revision_is_current(
            &request.identity.revision,
            pull_request.head_oid.as_str(),
            pull_request.base_oid.as_ref().map(|oid| oid.as_str()),
        ) {
            return Ok(Err(PreviewUnavailable::Revision));
        }
        Ok(Ok(ResolutionContext { branch_name, worktree_identity: Some(worktree_identity) }))
    }

    pub async fn start(&self, request: StartPreviewRequest) -> Result<PreviewStartOutcome> {
        self.start_inner(request, None).await
    }

    pub async fn start_with_capacity(
        &self,
        request: StartPreviewRequest,
        capacity: usize,
    ) -> Result<PreviewStartOutcome> {
        self.start_inner(request, Some(capacity)).await
    }

    pub async fn start_pair(
        &self,
        repository_path: &str,
        identities: impl Into<Vec<PreviewIdentity>>,
        capacity: usize,
    ) -> Result<PreviewPairStart> {
        let identities = identities.into();
        if capacity < identities.len() {
            return Ok(PreviewPairStart::Refused(PreviewUnavailable::Capacity));
        }
        let mut started = Vec::new();
        let mut sessions = Vec::new();
        for identity in identities {
            let outcome = match self.session(identity.clone()) {
                Ok(PreviewSessionOutcome::Session(session)) if session_active(&session) => {
                    sessions.push(PreviewLaunch {
                        session: PreviewSessionOutcome::Session(session),
                        started: false,
                    });
                    continue;
                }
                Ok(_) => {
                    let repository_path = repository_path.to_owned();
                    let request = StartPreviewRequest { repository_path, identity };
                    self.start_with_capacity(request, capacity).await
                }
                Err(error) => Err(error),
            };
            let refusal = match outcome {
                Ok(PreviewStartOutcome::Session(session)) => {
                    started.push((session.identity.clone(), session.generation));
                    sessions.push(PreviewLaunch {
                        session: PreviewSessionOutcome::Session(session),
                        started: true,
                    });
                    continue;
                }
                Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::ServicesRunning))
                    if !sessions.is_empty() =>
                {
                    sessions.push(PreviewLaunch {
                        session: PreviewSessionOutcome::Unavailable(
                            PreviewUnavailable::ServicesRunning,
                        ),
                        started: false,
                    });
                    continue;
                }
                Ok(PreviewStartOutcome::Unavailable(reason)) => {
                    Ok(PreviewPairStart::Refused(reason))
                }
                Err(error) => Err(error),
            };
            let service = self.clone();
            let stopped = run_blocking(PREVIEW_PAIR_STOP_OPERATION, move || {
                started.into_iter().try_for_each(|(identity, generation)| {
                    service.stop(identity, generation).map(|_| ())
                })
            })
            .await;
            return finish_cleanup(refusal, stopped);
        }
        Ok(PreviewPairStart::Started(sessions))
    }

    async fn start_inner(
        &self,
        request: StartPreviewRequest,
        capacity: Option<usize>,
    ) -> Result<PreviewStartOutcome> {
        request.validate().map_err(|_| invalid())?;
        let mut stopped = self.stops.subscribe();
        self.admit_repository(&request.repository_path).await?;
        if self.peer {
            return Ok(PreviewStartOutcome::Unavailable(
                match self.check_source(&request).await? {
                    Ok(_) => PreviewUnavailable::GuestRuntime,
                    Err(reason) => reason,
                },
            ));
        }
        let canonical_repository_path = Path::new(&request.repository_path)
            .canonicalize()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        let canonical_repository_path =
            canonical_repository_path.to_str().ok_or_else(invalid)?.to_owned();
        let unavailable = match &self.recovery {
            Ok(unavailable) => unavailable,
            Err(error) => return Err(error.clone()),
        };
        let owner_process_identity =
            self.owner_process_identity.as_ref().ok_or_else(state_error)?;
        if let Some(reason) = unavailable.get(&request.identity) {
            return Ok(PreviewStartOutcome::Unavailable(*reason));
        }
        let authorization = PreviewStartAuthorization::reviewer_action(request.identity.clone())
            .map_err(|_| invalid())?;
        let context = match self.check_source(&request).await? {
            Ok(context) => context,
            Err(reason) => {
                return Ok(PreviewStartOutcome::Unavailable(reason));
            }
        };
        self.admit_repository(&request.repository_path).await?;
        let settings = match self.store.get_preview_settings(request.identity.clone()) {
            Ok(Some(settings)) => settings,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(error) => return Err(error),
        };
        let layers = match self.store.get_preview_layers(request.identity.clone()) {
            Ok(Some(layers)) => layers,
            Ok(None) => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
            Err(error) => return Err(error),
        };
        let proposal = match resolve_preview_proposal(&layers, &context).map_err(|_| invalid())? {
            Some(proposal) => proposal,
            None => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration));
            }
        };
        if !settings.local_authorization.as_ref().is_some_and(|authorization| {
            authorization.validate(&proposal).is_ok() && authorization.allows_hosts(&proposal)
        }) {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization));
        }
        if agents::microvm::task_protocol::supported_preview_command(&proposal.install).is_err()
            || agents::microvm::task_protocol::supported_preview_command(&proposal.start).is_err()
        {
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::GuestCommand));
        }
        if let Some(reason) = self.preflight().await?.iter().find(|reason| !reason.is_image()) {
            return Ok(PreviewStartOutcome::Unavailable(*reason));
        }
        tokio::select! {
            provisioned = self.provision_guest_layers(&proposal) => provisioned?,
            Ok(()) = stopped.changed() => {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
            }
        }
        let compose = match &proposal.backend {
            Some(_) => PreviewCompose::default(),
            None => {
                let identity = request.identity.clone();
                preview_compose(self, &request.repository_path, identity).await?
            }
        };
        self.keep_masks(&request.identity, compose.released)?;
        let (frontend, planned) = (compose.frontend, compose.images);
        let services_memory = preview_services_vm_memory_bytes(self.launcher.total_memory_bytes()?);
        if let Some(plan) = &planned {
            let approved = proposal.digest().map_err(|_| invalid())?;
            if !plan.configuration_approved || plan.proposal_sha256 != approved {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization));
            }
            if !preview_services_memory_fits(self.launcher.memory_bytes()?, services_memory) {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::ServiceMemory));
            }
            self.guest_layers.ensure(&SERVICE_LAYERS).await?;
        }
        let session = {
            let mut live = self.live.lock().map_err(|_| state_error())?;
            if stopped.has_changed().map_err(|_| state_error())? {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
            }
            if live.contains_key(&request.identity) {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Running));
            }
            let mut serving = self.serving.lock().map_err(|_| state_error())?;
            serving.retain(|identity| live.contains_key(identity));
            if planned.is_some() && !serving.is_empty() {
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::ServicesRunning));
            }
            let admitted = match capacity {
                Some(capacity) => self.store.begin_preview_session_with_capacity(
                    request.identity.clone(),
                    owner_process_identity.clone(),
                    capacity,
                ),
                None => self
                    .store
                    .begin_preview_session_for_pull_request_with_owner(
                        request.identity.clone(),
                        Some(owner_process_identity.clone()),
                    )
                    .map(|session| match session {
                        Some(session) => PreviewStartOutcome::Session(session),
                        None => PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision),
                    }),
            };
            let session = match admitted {
                Ok(PreviewStartOutcome::Session(session)) => session,
                Ok(PreviewStartOutcome::Unavailable(reason)) => {
                    return Ok(PreviewStartOutcome::Unavailable(reason));
                }
                Err(Error::Validation { .. }) => {
                    return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
                }
                Err(error) => return Err(error),
            };
            self.store.set_preview_session_repository_path(
                session.identity.clone(),
                session.generation,
                canonical_repository_path.clone(),
            )?;
            Self::register_preparing(&mut live, &session)?;
            if planned.is_some() {
                serving.insert(session.identity.clone());
            }
            let mut logs = self.logs.lock().map_err(|_| state_error())?;
            logs.retain(|identity, _| live.contains_key(identity));
            logs.insert(session.identity.clone(), PreviewLogs::new());
            let capacity = PREVIEW_LOG_CAPACITY_BYTES / logs.len();
            for buffer in logs.values_mut() {
                buffer.trim_to(capacity)?;
            }
            session
        };
        let repository_path = request.repository_path;
        let preparation_path = repository_path.clone();
        let scope = self.repository_scope.clone();
        let store = Arc::clone(&self.store);
        let snapshot_identity = session.identity.clone();
        let snapshot_generation = session.generation;
        let launch_proposal = proposal.clone();
        let prepared = tokio::task::spawn_blocking(move || {
            let prepare = || {
                prepare_preview_workspace_recorded(
                    &authorization,
                    &preparation_path,
                    &proposal,
                    |path| {
                        let path = path.to_str().ok_or_else(invalid)?;
                        store.record_preview_snapshot(
                            snapshot_identity,
                            snapshot_generation,
                            path.to_owned(),
                        )
                    },
                )
            };
            match scope {
                Some(scope) => scope
                    .require_granted_repository_path(Path::new(&preparation_path))
                    .and_then(|()| scope.admit(Path::new(&preparation_path)))
                    .and_then(|admission| {
                        scope.with_valid_admission(&admission, || admission.with_binding(prepare))
                    }),
                None => prepare(),
            }
        })
        .await;
        let workspace = match prepared {
            Ok(Ok(workspace)) => workspace,
            Ok(Err(error)) => {
                let cleanup_error = matches!(error, Error::LocalCheckCleanupFailed { .. });
                let failed =
                    self.fail_preparation(&session, PreviewFailure::Workspace, cleanup_error);
                return finish_cleanup(Err(error), failed);
            }
            Err(error) => {
                return finish_cleanup(
                    Err(Error::Ipc { detail: error.to_string() }),
                    self.fail_preparation(&session, PreviewFailure::Workspace, true),
                );
            }
        };
        let pull_request_id = RecordId::parse(&session.identity.pull_request_id)?;
        let latest = self.store.find_pull_request(pull_request_id).await;
        match latest {
            Ok(Some(pull_request))
                if preview_revision_is_current(
                    &session.identity.revision,
                    pull_request.head_oid.as_str(),
                    pull_request.base_oid.as_ref().map(|oid| oid.as_str()),
                ) && pull_request.provider_repository_id.as_str()
                    == session.identity.provider_repository_id => {}
            Ok(_) => {
                self.discard_preparation(session, workspace, PreviewStopReason::Superseded)?;
                return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Revision));
            }
            Err(error) => {
                return finish_cleanup(
                    Err(error),
                    self.discard_preparation(session, workspace, PreviewStopReason::Disconnected),
                );
            }
        }
        let services = match planned {
            Some(plan) => {
                let halt =
                    build_stopped(Arc::clone(&self.live), stopped.clone(), &session.identity);
                let (service, identity) = (self.clone(), session.identity.clone());
                let sources = PreviewServiceSources {
                    directory: launch_proposal.project_root.clone(),
                    cache_key: build_cache_key(&session.identity),
                    workspace: workspace.path().to_path_buf(),
                    hosts: launch_proposal.egress_hosts.clone(),
                    output: Arc::new(move |bytes: &[u8]| {
                        if let Err(error) = service.push_logs(&identity, vec![bytes.to_vec()]) {
                            tracing::error!(%error, "preview build output was not kept");
                        }
                    }),
                };
                let prepared = match self.enter_service_build(&session)? {
                    true => self.service_starter.prepare(&plan, sources, halt).await,
                    false => Err(Error::PreviewStartStopped),
                };
                match prepared {
                    Ok(Ok(services)) => Some(services),
                    Ok(Err(reason)) => {
                        self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)?;
                        return Ok(PreviewStartOutcome::Unavailable(reason));
                    }
                    Err(Error::PreviewStartStopped) => {
                        self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)?;
                        return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
                    }
                    Err(error) => {
                        drop(workspace);
                        let failed =
                            self.fail_preparation(&session, PreviewFailure::Service, false);
                        return finish_cleanup(Err(error), failed);
                    }
                }
            }
            None => None,
        };
        let cancelled = {
            let mut live = self.live.lock().map_err(|_| state_error())?;
            let cancelled = matches!(
                live.get(&session.identity),
                Some(PreviewWorkspace::Preparing { cancelled: true })
            );
            if !cancelled {
                self.store.advance_preview_session(
                    session.identity.clone(),
                    session.generation,
                    PreviewPhase::Starting,
                    None,
                    None,
                    false,
                )?;
                live.insert(
                    session.identity.clone(),
                    PreviewWorkspace::Starting { cancelled: false },
                );
            }
            cancelled
        };
        if cancelled {
            self.discard_preparation(session, workspace, PreviewStopReason::Cancelled)?;
            return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
        }
        let (directory, limits) = match &services {
            Some(_) => (
                workspace.path().to_path_buf(),
                PreviewGuestLimits {
                    memory_bytes: services_memory,
                    disk_bytes: PREVIEW_SERVICES_VM_DISK_BYTES,
                    ..PreviewGuestLimits::default()
                },
            ),
            None => (
                workspace.path().join(&launch_proposal.project_root),
                PreviewGuestLimits::default(),
            ),
        };
        let launch_project_root = launch_proposal.project_root.clone();
        let launcher = Arc::clone(&self.launcher);
        let store = Arc::clone(&self.store);
        let launch_identity = session.identity.clone();
        let launch_generation = session.generation;
        let live_sessions = Arc::clone(&self.live);
        let output_sink = self.clone();
        let launched = tokio::task::spawn_blocking(move || {
            let held =
                File::open(&directory).map_err(|error| Error::Ipc { detail: error.to_string() })?;
            launcher.launch(
                PreviewLaunchRequest {
                    snapshot: held,
                    snapshot_path: &directory,
                    image: &launch_proposal.image,
                    toolchain: &launch_proposal.toolchain,
                    install: &launch_proposal.install,
                    start: &launch_proposal.start,
                    readiness: &launch_proposal.readiness,
                    egress_hosts: &launch_proposal.egress_hosts,
                    backend: launch_proposal.backend.as_ref(),
                    limits,
                    services: services.as_ref(),
                    frontend: frontend.as_ref(),
                    stopped: &|| {
                        live_sessions.lock().is_ok_and(|live| {
                            matches!(
                                live.get(&launch_identity),
                                Some(PreviewWorkspace::Starting { cancelled: true })
                            )
                        })
                    },
                    output: &|bytes| {
                        if let Err(error) = output_sink.push_logs(&launch_identity, vec![bytes]) {
                            tracing::error!(%error, "preview output was not kept");
                        }
                    },
                },
                &|ownership| {
                    if ownership.launched {
                        store.record_preview_vm_liveness(
                            launch_identity.clone(),
                            launch_generation,
                            ownership.session_id.to_string(),
                            ownership.liveness,
                        )
                    } else {
                        let share_path = ownership.share_path.to_str().ok_or_else(invalid)?;
                        let scratch_path = ownership.scratch_path.to_str().ok_or_else(invalid)?;
                        store.record_preview_vm(
                            launch_identity.clone(),
                            launch_generation,
                            ownership.session_id.to_string(),
                            share_path.to_owned(),
                            scratch_path.to_owned(),
                        )
                    }
                },
            )
        })
        .await;
        let launch_result = match launched {
            Ok(result) => result,
            Err(error) => Err(Error::Ipc { detail: error.to_string() }),
        };
        let launch_residue = matches!(&launch_result, Err(Error::MicroVmTeardown { .. }));
        let guest = match launch_result {
            Ok(guest) => guest,
            Err(error) => {
                let mut live = self.live.lock().map_err(|_| state_error())?;
                let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
                    PreviewWorkspace::Starting { cancelled } => cancelled,
                    _ => return Err(state_error()),
                };
                drop(live);
                let cleanup = self.drain_recorded_residue(
                    &session.identity,
                    session.generation,
                    launch_residue,
                    launch_residue,
                );
                let cleanup_failed = cleanup.is_err();
                if cleanup_failed {
                    workspace.preserve();
                } else {
                    drop(workspace);
                }
                let phase = if cancelled && !cleanup_failed {
                    PreviewPhase::Stopped
                } else {
                    PreviewPhase::Failed
                };
                let mut ended = self.store.advance_preview_session(
                    session.identity,
                    session.generation,
                    phase,
                    if phase == PreviewPhase::Failed {
                        Some(if cleanup_failed {
                            PreviewFailure::Cleanup
                        } else {
                            match &error {
                                Error::MicroVmRefused {
                                    reason: MicroVmRefusal::PreviewNotReady,
                                    ..
                                } => PreviewFailure::Readiness,
                                Error::MicroVmRefused {
                                    reason: MicroVmRefusal::PreviewInstallFailed,
                                    ..
                                } => PreviewFailure::Install,
                                Error::PreviewServiceFailed { .. } => PreviewFailure::Service,
                                Error::PreviewPortUnavailable { .. } => PreviewFailure::Port,
                                _ => PreviewFailure::Start,
                            }
                        })
                    } else {
                        None
                    },
                    cancelled.then_some(PreviewStopReason::Cancelled),
                    cleanup_failed,
                )?;
                self.attach_logs(&ended.identity.clone(), &mut ended)?;
                self.persist_session_logs(&ended)?;
                if phase == PreviewPhase::Stopped {
                    return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
                }
                return finish_cleanup(Err(error), cleanup.map(|_| ()));
            }
        };
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let cancelled = match live.remove(&session.identity).ok_or_else(state_error)? {
            PreviewWorkspace::Starting { cancelled } => cancelled,
            _ => return Err(state_error()),
        };
        let endpoint = guest.endpoint();
        let guest_exit = guest.wait();
        let guest_exited = !matches!(&guest_exit, Ok(None));
        let missing_endpoint = endpoint.is_none();
        live.insert(
            session.identity.clone(),
            PreviewWorkspace::Live {
                snapshot: workspace,
                project_root: launch_project_root,
                guest,
                guest_running: true,
                last_activity: self.clock.now(),
            },
        );
        if !cancelled && !guest_exited && !missing_endpoint {
            let monitor_identity = session.identity.clone();
            let mut running = self.store.advance_preview_session(
                session.identity,
                session.generation,
                PreviewPhase::Running,
                None,
                None,
                false,
            )?;
            let endpoint = endpoint.ok_or_else(state_error)?;
            if let Err(error) = self.store.set_preview_endpoint(
                running.identity.clone(),
                running.generation,
                endpoint.clone(),
            ) {
                drop(live);
                return match self.stop_live(
                    running.identity,
                    running.generation,
                    PreviewStopReason::Cancelled,
                    Some(PreviewFailure::Unknown),
                ) {
                    Ok(_) => Err(error),
                    Err(cleanup) => Err(Error::LocalCheckCleanupFailed {
                        check: Box::new(error),
                        cleanup: Box::new(cleanup),
                    }),
                };
            }
            running.endpoint = Some(endpoint);
            let monitor_generation = running.generation;
            let monitor = self.clone();
            tokio::spawn(async move {
                let mut last_error = None;
                loop {
                    tokio::time::sleep(PREVIEW_MONITOR_INTERVAL).await;
                    let polled =
                        monitor.poll_session(monitor_identity.clone(), false).and_then(|outcome| {
                            Ok(match outcome {
                                PreviewSessionOutcome::Session(current) => {
                                    current.generation == monitor_generation
                                        && (matches!(
                                            current.phase,
                                            PreviewPhase::Running | PreviewPhase::Stopping
                                        ) || cleanup_pending(&current))
                                }
                                PreviewSessionOutcome::Absent => false,
                                PreviewSessionOutcome::Unavailable(_) => monitor
                                    .live
                                    .lock()
                                    .map_err(|_| state_error())?
                                    .contains_key(&monitor_identity),
                            })
                        });
                    let active = match polled {
                        Ok(active) => active,
                        Err(error) => {
                            let text = error.to_string();
                            if last_error.as_ref() != Some(&text) {
                                if let Err(record_error) = monitor.record_session_error(
                                    &monitor_identity,
                                    monitor_generation,
                                    &error,
                                ) {
                                    tracing::error!(
                                        identity = ?monitor_identity,
                                        %record_error,
                                        %error,
                                        "preview monitor failed to record a session error"
                                    );
                                }
                                last_error = Some(text);
                            }
                            match monitor.live.lock() {
                                Ok(guard) => guard.contains_key(&monitor_identity),
                                Err(_) => {
                                    tracing::error!(
                                        identity = ?monitor_identity,
                                        "preview monitor live registry lock poisoned, stopping"
                                    );
                                    false
                                }
                            }
                        }
                    };
                    if !active {
                        break;
                    }
                }
            });
            return Ok(PreviewStartOutcome::Session(running));
        }
        drop(live);
        let stopped = self.stop_live(
            session.identity.clone(),
            session.generation,
            PreviewStopReason::Cancelled,
            if missing_endpoint {
                Some(PreviewFailure::Readiness)
            } else {
                guest_exited.then_some(PreviewFailure::Guest)
            },
        );
        if let Err(error) = guest_exit {
            self.record_session_error(&session.identity, session.generation, &error)?;
        }
        stopped?;
        Ok(PreviewStartOutcome::Unavailable(if missing_endpoint || guest_exited {
            PreviewUnavailable::GuestRuntime
        } else {
            PreviewUnavailable::Session
        }))
    }

    fn stop_live(
        &self,
        identity: PreviewIdentity,
        generation: u64,
        reason: PreviewStopReason,
        failure: Option<PreviewFailure>,
    ) -> Result<PreviewSessionOutcome> {
        let mut live = self.live.lock().map_err(|_| state_error())?;
        if !matches!(live.get(&identity), Some(PreviewWorkspace::Live { .. })) {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
        }
        let current = self.store.get_preview_session(identity.clone())?.ok_or_else(state_error)?;
        if current.phase != PreviewPhase::Stopping {
            self.store.advance_preview_session(
                identity.clone(),
                generation,
                PreviewPhase::Stopping,
                None,
                Some(reason),
                false,
            )?;
        }
        let entry = live.remove(&identity).ok_or_else(state_error)?;
        let (snapshot, project_root, guest) = match entry {
            PreviewWorkspace::Live { snapshot, project_root, guest, .. } => {
                (snapshot, project_root, guest)
            }
            _ => return Err(state_error()),
        };
        let first_logs = self.drain_guest_logs(&identity, &guest);
        let stopped = guest.stop();
        let logs = finish_cleanup(first_logs, self.drain_guest_logs(&identity, &guest));
        let log_failed = logs.is_err();
        let guest_running = matches!(stopped, PreviewGuestStop::Residue { guest_running: true });
        let proof = if guest_running {
            Ok(())
        } else {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| state_error())
                .and_then(|elapsed| u64::try_from(elapsed.as_millis()).map_err(|_| state_error()))
                .and_then(|at| {
                    self.store.confirm_preview_vm_stopped(identity.clone(), generation, at)
                })
        };
        if matches!(stopped, PreviewGuestStop::Residue { .. }) || proof.is_err() {
            live.insert(
                identity.clone(),
                PreviewWorkspace::Live {
                    snapshot,
                    project_root,
                    guest,
                    guest_running,
                    last_activity: self.clock.now(),
                },
            );
            let mut failed = self.store.advance_preview_session(
                identity.clone(),
                generation,
                PreviewPhase::Failed,
                Some(PreviewFailure::Cleanup),
                Some(PreviewStopReason::CleanupFailed),
                true,
            )?;
            failed.guest_running = Some(guest_running);
            failed.snapshot_residue = Some(true);
            for result in [&logs, &proof] {
                if let Err(error) = result {
                    self.record_session_error(&identity, generation, error)?;
                }
            }
            self.attach_logs(&identity, &mut failed)?;
            self.persist_session_logs(&failed)?;
            return finish_cleanup(
                Ok(PreviewSessionOutcome::Session(failed)),
                finish_cleanup(logs, proof),
            );
        }
        drop(live);
        let cleanup = self.drain_recorded_residue(&identity, generation, false, false).map(|_| ());
        let cleanup_failed = cleanup.is_err();
        if cleanup_failed {
            snapshot.preserve();
        } else {
            drop(snapshot);
        }
        let mut settled = self.store.advance_preview_session(
            identity.clone(),
            generation,
            if cleanup_failed || log_failed || failure.is_some() {
                PreviewPhase::Failed
            } else {
                PreviewPhase::Stopped
            },
            if cleanup_failed {
                Some(PreviewFailure::Cleanup)
            } else if log_failed {
                Some(PreviewFailure::Guest)
            } else {
                failure
            },
            Some(if cleanup_failed { PreviewStopReason::CleanupFailed } else { reason }),
            cleanup_failed,
        )?;
        settled.guest_running = Some(false);
        settled.snapshot_residue = Some(cleanup_failed);
        for result in [&logs, &cleanup] {
            if let Err(error) = result {
                self.record_session_error(&identity, generation, error)?;
            }
        }
        self.attach_logs(&identity, &mut settled)?;
        self.persist_session_logs(&settled)?;
        finish_cleanup(Ok(PreviewSessionOutcome::Session(settled)), finish_cleanup(logs, cleanup))
    }

    fn drain_guest_logs(
        &self,
        identity: &PreviewIdentity,
        guest: &Arc<dyn PreviewGuest>,
    ) -> Result<()> {
        self.push_logs(identity, guest.logs()?)
    }

    fn push_logs(&self, identity: &PreviewIdentity, chunks: Vec<Vec<u8>>) -> Result<()> {
        let mut logs = self.logs.lock().map_err(|_| state_error())?;
        let capacity =
            PREVIEW_LOG_CAPACITY_BYTES.checked_div(logs.len()).ok_or_else(state_error)?;
        let buffer = logs.get_mut(identity).ok_or_else(state_error)?;
        for chunk in chunks {
            buffer.push(&chunk, capacity)?;
        }
        Ok(())
    }

    fn keep_masks(
        &self,
        identity: &PreviewIdentity,
        released: Vec<PreviewPlanValue>,
    ) -> Result<()> {
        let mut masks = self.masks.lock().map_err(|_| state_error())?;
        let held = masks.entry(identity.clone()).or_default();
        for value in released {
            if !held.contains(&value) {
                held.push(value);
            }
        }
        held.sort_by_key(|value| std::cmp::Reverse(value.expose().len()));
        Ok(())
    }

    fn masked(&self, identity: &PreviewIdentity, mut bytes: Vec<u8>) -> Result<Vec<u8>> {
        let masks = self.masks.lock().map_err(|_| state_error())?;
        for value in masks.get(identity).into_iter().flatten() {
            bytes = masked_value(bytes, value.expose().as_bytes());
        }
        Ok(bytes)
    }

    fn record_session_error(
        &self,
        identity: &PreviewIdentity,
        generation: u64,
        error: &Error,
    ) -> Result<()> {
        let session = self.store.get_preview_session(identity.clone())?.ok_or_else(state_error)?;
        let line = format!("{error}\n");
        let persisted = {
            let mut logs = self.logs.lock().map_err(|_| state_error())?;
            logs.entry(identity.clone()).or_insert_with(|| PreviewLogs {
                bytes: session.logs.into(),
                dropped: session.dropped_log_bytes,
            });
            let capacity =
                PREVIEW_LOG_CAPACITY_BYTES.checked_div(logs.len()).ok_or_else(state_error)?;
            let buffer = logs.get_mut(identity).ok_or_else(state_error)?;
            if buffer.ends_with(line.as_bytes()) {
                None
            } else {
                buffer.trim_to(capacity)?;
                buffer.push(line.as_bytes(), capacity)?;
                let bytes = buffer.bytes.iter().copied().collect();
                Some((self.masked(identity, bytes)?, buffer.dropped))
            }
        };
        match persisted {
            Some((bytes, dropped)) => {
                self.store.put_preview_logs(identity.clone(), generation, bytes, dropped)
            }
            None => Ok(()),
        }
    }

    fn attach_logs(&self, identity: &PreviewIdentity, session: &mut PreviewSession) -> Result<()> {
        if let Some(logs) = self.logs.lock().map_err(|_| state_error())?.get(identity) {
            session.logs = logs.bytes.iter().copied().collect();
            session.dropped_log_bytes = logs.dropped;
        }
        Ok(())
    }

    fn persist_session_logs(&self, session: &PreviewSession) -> Result<()> {
        self.store.put_preview_logs(
            session.identity.clone(),
            session.generation,
            session.logs.clone(),
            session.dropped_log_bytes,
        )
    }

    fn retry_recorded_cleanup(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<PreviewSessionOutcome> {
        let recorded = PreviewResidue::load(&self.store, &identity, generation)?;
        if recorded.is_empty() {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
        }
        self.store.advance_preview_session(
            identity.clone(),
            generation,
            PreviewPhase::Stopping,
            None,
            Some(PreviewStopReason::Cancelled),
            true,
        )?;
        let cleanup = self.drain_recorded_residue(&identity, generation, false, true);
        let cleanup_failed = cleanup.is_err();
        let remaining = PreviewResidue::load(&self.store, &identity, generation)?;
        let cleanup_failed = cleanup_failed || !remaining.is_empty();
        let mut settled = self.store.advance_preview_session(
            identity.clone(),
            generation,
            if cleanup_failed { PreviewPhase::Failed } else { PreviewPhase::Stopped },
            cleanup_failed.then_some(PreviewFailure::Cleanup),
            Some(if cleanup_failed {
                PreviewStopReason::CleanupFailed
            } else {
                PreviewStopReason::Cancelled
            }),
            cleanup_failed,
        )?;
        settled.guest_running = remaining.vms.is_empty().then_some(false);
        settled.snapshot_residue = Some(!remaining.snapshots.is_empty());
        if let Err(error) = &cleanup {
            self.record_session_error(&identity, generation, error)?;
        }
        self.attach_logs(&identity, &mut settled)?;
        self.persist_session_logs(&settled)?;
        cleanup?;
        Ok(PreviewSessionOutcome::Session(settled))
    }

    pub fn stop_by_session_id(&self, session_id: &str) -> Result<PreviewSessionOutcome> {
        let record = match self.store.get_durable_preview_session_by_id(session_id.to_owned()) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
            }
            Err(error) => return Err(error),
        };
        if !self.peer {
            return self.stop(record.session.identity, record.session.generation);
        }
        if record.session.phase == PreviewPhase::Stopped && !record.session.cleanup_error {
            return self.session(record.session.identity);
        }
        let current_owner = agents::current_process_identity_json()
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        if let Some(owner) = &record.owner_process_identity {
            match agents::process_identity_live_json(owner) {
                Ok(true) => {
                    return match self.store.request_preview_stop(
                        record.session.identity.clone(),
                        record.session.generation,
                        owner.clone(),
                    ) {
                        Ok(true) => Ok(PreviewSessionOutcome::Session(record.session)),
                        Ok(false) => {
                            Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session))
                        }
                        Err(error) => Err(error),
                    };
                }
                Ok(false) => {}
                Err(error) => return Err(Error::Ipc { detail: error.to_string() }),
            }
        }
        let unproven_vm_may_be_running = record.session.cleanup_error || cfg!(target_os = "linux");
        let identity = record.session.identity;
        let generation = record.session.generation;
        match self.store.claim_preview_session_owner(
            identity.clone(),
            generation,
            record.owner_process_identity,
            current_owner.clone(),
        ) {
            Ok(true) => {}
            Ok(false) => {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime));
            }
            Err(error) => return Err(error),
        }
        let cleanup =
            self.drain_recorded_residue(&identity, generation, false, unproven_vm_may_be_running);
        if let Err(error) = &cleanup {
            return finish_cleanup(
                Err(error.clone()),
                self.record_session_error(&identity, generation, error),
            );
        }
        match self.store.finish_preview_session_recovery(
            identity.clone(),
            generation,
            current_owner,
        ) {
            Ok(true) => self.session(identity),
            Ok(false) => Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)),
            Err(error) => Err(error),
        }
    }

    pub async fn stop_all(&self) -> Result<()> {
        loop {
            let service = self.clone();
            let stopping =
                run_blocking(PREVIEW_STOP_ALL_OPERATION, move || service.stop_every()).await?;
            if !stopping {
                return Ok(());
            }
            tokio::time::sleep(PREVIEW_STOP_INTERVAL).await;
        }
    }

    pub fn stop_every(&self) -> Result<bool> {
        self.stops.send_replace(());
        let identities: Vec<_> =
            self.live.lock().map_err(|_| state_error())?.keys().cloned().collect();
        let mut stopping = false;
        let mut failure = None;
        for identity in identities {
            match self.cancel_start(identity) {
                Ok(phase) => stopping |= phase == Some(PreviewPhase::Stopping),
                Err(error) => failure = Some(error),
            }
        }
        failure.map_or(Ok(stopping), Err)
    }

    pub fn cancel_start(&self, identity: PreviewIdentity) -> Result<Option<PreviewPhase>> {
        if !self.live.lock().map_err(|_| state_error())?.contains_key(&identity) {
            return Ok(None);
        }
        let session = self.store.get_preview_session(identity.clone())?.ok_or_else(state_error)?;
        Ok(match self.stop(identity, session.generation)? {
            PreviewSessionOutcome::Session(session) => Some(session.phase),
            PreviewSessionOutcome::Unavailable(_) | PreviewSessionOutcome::Absent => None,
        })
    }

    pub fn stop(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> Result<PreviewSessionOutcome> {
        if self.peer {
            return Ok(match self.session(identity)? {
                PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session) => {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
                }
                PreviewSessionOutcome::Session(session) if session.generation != generation => {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session)
                }
                PreviewSessionOutcome::Session(_) => {
                    PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
                }
                unavailable => unavailable,
            });
        }
        let mut live = self.live.lock().map_err(|_| state_error())?;
        let current = match self.store.get_preview_session(identity.clone()) {
            Ok(Some(current)) => current,
            Ok(None) => {
                return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
            }
            Err(error) => return Err(error),
        };
        if current.generation != generation {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Session));
        }
        let Some(entry) = live.get_mut(&identity) else {
            drop(live);
            if current.phase == PreviewPhase::Failed && cleanup_pending(&current) {
                return self.retry_recorded_cleanup(identity, generation);
            }
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace));
        };
        match entry {
            PreviewWorkspace::Preparing { cancelled }
            | PreviewWorkspace::Starting { cancelled } => {
                if *cancelled {
                    return Ok(PreviewSessionOutcome::Session(current));
                }
                let stopping = self.store.advance_preview_session(
                    identity,
                    generation,
                    PreviewPhase::Stopping,
                    None,
                    Some(PreviewStopReason::Cancelled),
                    false,
                )?;
                *cancelled = true;
                Ok(PreviewSessionOutcome::Session(stopping))
            }
            PreviewWorkspace::Live { .. } => {
                drop(live);
                self.stop_live(identity, generation, PreviewStopReason::Cancelled, None)
            }
        }
    }
}

fn same_from_repository(own: &PreviewProposal, held: &PreviewProposal) -> bool {
    *own == PreviewProposal { backend: None, ..held.clone() }
}

fn same_commands(held: &PreviewProposal, other: &PreviewProposal) -> bool {
    (&held.project_root, &held.install, &held.start, &held.readiness)
        == (&other.project_root, &other.install, &other.start, &other.readiness)
}

fn from_revision(own: &PreviewConfigurationOutcome, held: &PreviewProposal) -> bool {
    match own {
        PreviewConfigurationOutcome::Draft(draft) => same_commands(held, &draft.proposal),
        PreviewConfigurationOutcome::Unavailable(reason) => {
            matches!(reason, PreviewUnavailable::Revision | PreviewUnavailable::Repository)
        }
        PreviewConfigurationOutcome::Rejected(_) => false,
    }
}

#[derive(Debug, Clone)]
pub struct PreviewReviewState {
    pub identity: PreviewIdentity,
    pub foreign_commands: bool,
    pub checkout_offered: bool,
    pub settings: Option<PreviewSettings>,
    pub session: PreviewSessionOutcome,
    pub preconditions: Vec<PreviewUnavailable>,
    pub preflight_error: Option<Error>,
    pub images: Option<Result<PreviewImagesState>>,
}

#[derive(Debug, Clone)]
pub struct PreviewLaunch {
    pub session: PreviewSessionOutcome,
    pub started: bool,
}

impl PreviewLaunch {
    pub fn owned_session(&self) -> Option<(PreviewIdentity, u64)> {
        match &self.session {
            PreviewSessionOutcome::Session(session) if self.started => {
                Some((session.identity.clone(), session.generation))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum PreviewPairStart {
    Started(Vec<PreviewLaunch>),
    Refused(PreviewUnavailable),
}

#[derive(Debug, Clone)]
pub enum PreviewReview {
    Opened(Box<PreviewReviewState>),
    Unavailable(PreviewUnavailable),
}

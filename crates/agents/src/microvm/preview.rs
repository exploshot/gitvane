use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustix::fs::{Dir, Mode, OFlags, openat};
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
    microvm::ResidueKind,
};
use shared_types::agent_runtime::AgentRunId;
use shared_types::microvm::{GuestArchitecture, GuestExit, SessionEvent};
use shared_types::preview::{GuestLiveness, PreviewCommand, PreviewGuestLimits, PreviewReadiness};
use shared_types::preview_backend::PreviewBackend;
use shared_types::preview_services::PreviewPlanFrontend;

use crate::{
    GuestTask, MAX_WORKER_OUTPUT_UPDATES, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile,
};

use super::backend::{
    BackendHandle, GuestResources, MAX_MEMORY_BYTES, MAX_SCRATCH_BYTES, MAX_VCPUS,
    MIN_MEMORY_BYTES, MIN_VCPUS,
};
use super::overlay::{ScratchLayer, ScratchQuota, ScratchRoot, require_space};
use super::preview_forward::{Gated, set_guest_read_timeout};
pub use super::preview_forward::{PreviewExposure, PreviewForwarder, PreviewForwarders};
use super::preview_services::{
    PreviewServiceLine, PreviewServicesLaunch, PreviewServicesWatch, PreviewStateSlot,
    start_preview_services,
};
use super::session::{
    BaseViewLeaseLoader, DevicePlanRequest, InstallEgress, InstallGatewayFactory, SessionArtifacts,
    await_guest_task_close_bounded, connect_worker_stream, registry_environment,
    release_base_view_lease, retain_base_view_lease, validate_preview_snapshot_mount,
};
use super::task_protocol::{
    FRAME_DRAIN, GuestTaskProtocol, MAX_OUTPUT_BYTES, MAX_PROCESS_CAP, supported_preview_command,
    write_request,
};
use store::AgentEnvironmentCache;

const TASK_RUNTIME: Duration = Duration::from_secs(60 * 60);
const SCRIPT_RUNTIME: Duration = Duration::from_secs(20 * 60);
const SCRIPT_SHELL: &str = "/bin/bash";
const SCRIPT_WRAPPER: &str = r#"exec /bin/docker --script "$0""#;
const SCRIPT_DIRECTORY: &str = ".";
const MAX_TASK_TAIL_BYTES: usize = 4 * 1024;
const MAX_LAST_LINE_CHARS: usize = 300;
const STOP_POLL: Duration = Duration::from_millis(200);
const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(5);
const PREVIEW_COMMAND_COUNT: usize = 2;
const LOG_CAPACITY_BYTES: usize = PREVIEW_COMMAND_COUNT * MAX_OUTPUT_BYTES;
const SINGLE_LINK: u64 = 1;
const VARIABLE_UNSET: &str = "gitvane: the repository gives no value to the variable ";
const STATE_REUSED: &str = "gitvane: the prepared state is reused, the install step is skipped\n";
const STATE_NOT_KEPT: &str = "gitvane: the prepared state was not kept: ";
const PREVIEW_SHARE_PREFIX: &str = "gitvane-preview-";
const PREVIEW_DIRECTORY_VARIABLE: &str = "GITVANE_PREVIEW_DIRECTORY";
const USER_LAYER_LEFT_OUT: &str =
    "gitvane: your own tool layer is not attached to a preview with services\n";
const COPY_DIRECTORY_MODE: u32 = 0o700;
const COPY_FILE_MODE_BITS: u32 = 0o777;
const MANAGED_PREVIEW_TOOLCHAINS: [&str; 3] = ["node", "python", "rust"];
const HOST_LINE_MARK: &[u8] = b"gitvane:";
const GUEST_LINE_MARK: &[u8] = b" (preview output)";
const START_ENVIRONMENT: [(&str, &str); 1] = [("npm_config_prefer_offline", "true")];

pub trait PreviewGuest: Send + Sync {
    fn stop(&self) -> PreviewGuestStop;
    fn wait(&self) -> Result<Option<()>>;
    fn logs(&self) -> Result<Vec<Vec<u8>>>;
    fn endpoint(&self) -> Option<String>;
    fn bootstrap_url(&self) -> Result<Option<String>>;
    fn probe_route(&self, route: &str) -> Result<u16>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PreviewGuestStop {
    Stopped,
    Residue { guest_running: bool },
}

pub trait PreviewGuestLauncher: Send + Sync {
    fn memory_bytes(&self) -> Result<Option<u64>> {
        Ok(None)
    }

    fn total_memory_bytes(&self) -> Result<Option<u64>> {
        self.memory_bytes()
    }

    fn preflight(&self) -> Result<Vec<shared_types::preview::PreviewUnavailable>> {
        Ok(Vec::new())
    }

    fn managed_image(&self, _toolchain: &str) -> Result<Option<String>> {
        Ok(None)
    }

    fn managed_images(&self) -> Result<BTreeMap<&'static str, String>> {
        let mut images = BTreeMap::new();
        for toolchain in MANAGED_PREVIEW_TOOLCHAINS {
            if let Some(image) = self.managed_image(toolchain)? {
                images.insert(toolchain, image);
            }
        }
        Ok(images)
    }

    fn launch(
        &self,
        request: PreviewLaunchRequest<'_>,
        record: &dyn Fn(PreviewVmOwnership) -> Result<()>,
    ) -> Result<Arc<dyn PreviewGuest>>;

    fn recover(&self, ownership: &PreviewVmOwnership) -> Result<()> {
        recover_preview_vm(ownership)
    }
}

pub struct PreviewLaunchRequest<'a> {
    pub snapshot: File,
    pub snapshot_path: &'a Path,
    pub image: &'a str,
    pub toolchain: &'a str,
    pub install: &'a PreviewCommand,
    pub start: &'a PreviewCommand,
    pub readiness: &'a PreviewReadiness,
    pub egress_hosts: &'a [String],
    pub backend: Option<&'a PreviewBackend>,
    pub limits: PreviewGuestLimits,
    pub services: Option<&'a PreviewServicesLaunch>,
    pub frontend: Option<&'a PreviewPlanFrontend>,
    pub stopped: &'a dyn Fn() -> bool,
    pub output: &'a dyn Fn(Vec<u8>),
}

#[derive(Clone)]
pub struct PreviewVmOwnership {
    pub session_id: MicroVmSessionId,
    pub share_path: PathBuf,
    pub scratch_path: PathBuf,
    pub liveness: GuestLiveness,
    pub launched: bool,
}

#[cfg(target_os = "macos")]
fn stop_failed_preview_actor(session_id: &MicroVmSessionId) -> Result<()> {
    super::backend::stop_failed_macos_boot(session_id).map_err(|_| Error::MicroVmTeardown {
        session_id: session_id.clone(),
        residue: vec![
            TeardownResidue { kind: ResidueKind::VmProcess, identifier: session_id.to_string() },
            TeardownResidue { kind: ResidueKind::Overlay, identifier: session_id.to_string() },
        ],
    })?;
    Ok(())
}

fn stop_or_retain_lease(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
    base_view_lease: &mut Option<Arc<dyn std::any::Any + Send + Sync>>,
    share: &Path,
) -> Result<()> {
    if backend.stop(DEFAULT_STOP_GRACE).is_err() {
        retain_base_view_lease(id, base_view_lease.take());
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::VmProcess,
                identifier: share.display().to_string(),
            }],
        });
    }
    release_base_view_lease(id);
    Ok(())
}

fn discard_failed_preview_launch(scratch: ScratchLayer) -> Result<()> {
    let session_id = scratch.session_id().clone();
    #[cfg(target_os = "macos")]
    stop_failed_preview_actor(&session_id)?;
    let residue = scratch.discard()?;
    if !residue.is_empty() {
        return Err(Error::MicroVmTeardown { session_id, residue });
    }
    Ok(())
}

pub fn recover_preview_vm(ownership: &PreviewVmOwnership) -> Result<()> {
    let root_path = ownership
        .scratch_path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree))?;
    let root = ScratchRoot::new(root_path.to_path_buf())?;
    if ownership.scratch_path != ScratchLayer::planned_path(&root, &ownership.session_id)
        || ownership.share_path.parent() != Some(root_path)
        || ownership.share_path
            != root_path.join(format!("{PREVIEW_SHARE_PREFIX}{}", ownership.session_id.as_str()))
    {
        return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree));
    }
    let share_exists = match fs::symlink_metadata(&ownership.share_path) {
        Ok(metadata)
            if metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == rustix::process::geteuid().as_raw()
                && metadata.mode() & COPY_FILE_MODE_BITS == COPY_DIRECTORY_MODE =>
        {
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Ok(_) | Err(_) => {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree));
        }
    };
    #[cfg(target_os = "linux")]
    if matches!(ownership.liveness, GuestLiveness::Unknown)
        && (ownership.launched || super::session::base_view_lease_held(&ownership.session_id))
    {
        return Err(Error::MicroVmTeardown {
            session_id: ownership.session_id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::VmProcess,
                identifier: ownership.session_id.to_string(),
            }],
        });
    }
    #[cfg(target_os = "linux")]
    if let GuestLiveness::ProcessIdentity(identity) = &ownership.liveness {
        let residue = super::linux::recover_session(&ownership.session_id, identity)?;
        if !residue.is_empty() {
            return Err(Error::MicroVmTeardown {
                session_id: ownership.session_id.clone(),
                residue,
            });
        }
    }
    #[cfg(target_os = "macos")]
    stop_failed_preview_actor(&ownership.session_id)?;
    let scratch = ScratchLayer::reclaim_recorded(&ownership.session_id, &ownership.scratch_path)?;
    if !scratch.is_empty() {
        return Err(Error::MicroVmTeardown {
            session_id: ownership.session_id.clone(),
            residue: scratch,
        });
    }
    if share_exists {
        fs::remove_dir_all(&ownership.share_path)
            .map_err(|_| refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree))?;
    }
    release_base_view_lease(&ownership.session_id);
    Ok(())
}

pub struct UnavailablePreviewLauncher;

impl PreviewGuestLauncher for UnavailablePreviewLauncher {
    fn launch(
        &self,
        _request: PreviewLaunchRequest<'_>,
        _record: &dyn Fn(PreviewVmOwnership) -> Result<()>,
    ) -> Result<Arc<dyn PreviewGuest>> {
        Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))
    }
}

pub fn preview_resources(limits: PreviewGuestLimits) -> Result<(GuestResources, u16)> {
    let max_processes = u16::try_from(limits.max_processes)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol))?;
    if max_processes == 0 || max_processes > MAX_PROCESS_CAP {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol));
    }
    if !(MIN_VCPUS..=MAX_VCPUS).contains(&limits.vcpus)
        || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&limits.memory_bytes)
        || !(1..=MAX_SCRATCH_BYTES).contains(&limits.disk_bytes)
    {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
    }
    Ok((
        GuestResources {
            vcpus: limits.vcpus,
            memory_bytes: limits.memory_bytes,
            scratch_bytes: limits.disk_bytes,
        },
        max_processes,
    ))
}

struct PreviewConfig {
    architecture: GuestArchitecture,
    manifest_digest: String,
    artifacts: SessionArtifacts,
    scratch_root: ScratchRoot,
}

pub struct MicroVmPreviewLauncher {
    config: std::result::Result<PreviewConfig, (MicroVmStage, MicroVmRefusal)>,
    base_view_lease_loader: Option<Arc<BaseViewLeaseLoader>>,
    install_gateways: Option<Arc<InstallGatewayFactory>>,
}

impl MicroVmPreviewLauncher {
    pub fn new(
        architecture: GuestArchitecture,
        manifest_digest: &str,
        artifacts: SessionArtifacts,
        scratch_root: ScratchRoot,
    ) -> Self {
        let config = artifacts.verify(architecture, manifest_digest).map_err(classify).map(|()| {
            PreviewConfig {
                architecture,
                manifest_digest: manifest_digest.to_owned(),
                artifacts,
                scratch_root,
            }
        });
        Self { config, base_view_lease_loader: None, install_gateways: None }
    }

    pub fn unavailable(error: Error) -> Self {
        Self { config: Err(classify(error)), base_view_lease_loader: None, install_gateways: None }
    }

    pub fn with_base_view_lease_loader(mut self, loader: Arc<BaseViewLeaseLoader>) -> Self {
        self.base_view_lease_loader = Some(loader);
        self
    }

    pub fn with_install_gateways(mut self, gateways: Arc<InstallGatewayFactory>) -> Self {
        self.install_gateways = Some(gateways);
        self
    }

    fn open_install_egress(
        &self,
        backend: &BackendHandle,
        id: &MicroVmSessionId,
        hosts: &[String],
        state: &Arc<Mutex<PreviewTaskState>>,
    ) -> Result<Option<InstallEgress>> {
        if hosts.is_empty() {
            return Ok(None);
        }
        let gateways = self
            .install_gateways
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Egress, MicroVmRefusal::EgressDenied))?;
        let state = Arc::clone(state);
        let log = Box::new(move |line: &str| locked(&state).push_host_line(line));
        InstallEgress::start(backend, id, gateways(hosts, &[])?, log).map(Some)
    }
}

impl PreviewGuestLauncher for MicroVmPreviewLauncher {
    fn managed_image(&self, toolchain: &str) -> Result<Option<String>> {
        if !MANAGED_PREVIEW_TOOLCHAINS.contains(&toolchain) {
            return Ok(None);
        }
        let config = self.config.as_ref().map_err(|(stage, reason)| refused(*stage, *reason))?;
        let digest = config
            .artifacts
            .image_digest()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(Some(format!("sha256:{digest}")))
    }

    fn launch(
        &self,
        request: PreviewLaunchRequest<'_>,
        record: &dyn Fn(PreviewVmOwnership) -> Result<()>,
    ) -> Result<Arc<dyn PreviewGuest>> {
        let PreviewLaunchRequest {
            snapshot,
            snapshot_path,
            image,
            install,
            start,
            readiness,
            egress_hosts,
            backend: test_backend,
            limits,
            services,
            frontend,
            stopped,
            output,
            ..
        } = request;
        let config = self.config.as_ref().map_err(|(stage, reason)| refused(*stage, *reason))?;
        let mut base_view_lease =
            self.base_view_lease_loader.as_ref().map(|loader| loader()).transpose()?;
        config.artifacts.verify(config.architecture, &config.manifest_digest)?;
        let (resources, max_processes) = preview_resources(limits)?;
        supported_preview_command(install)?;
        supported_preview_command(start)?;
        readiness.validate().map_err(|_| invalid())?;
        let digest = config
            .artifacts
            .image_digest()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if image != format!("sha256:{digest}") {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        validate_preview_snapshot_mount(&snapshot, snapshot_path)?;
        let required = walk_snapshot(&snapshot, None, limits.disk_bytes)?
            .checked_add(resources.scratch_bytes)
            .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit))?;
        require_space(&config.scratch_root, required)?;
        let exposure = match services {
            Some(services) => {
                let port = frontend_host_port(frontend, readiness.port);
                PreviewExposure::expected(port, &services.ports)
            }
            None => PreviewExposure::private(),
        }
        .inspect_err(|error| output(format!("{error}\n").into_bytes()))?;
        let id = MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())?;
        let share =
            config.scratch_root.path().join(format!("{PREVIEW_SHARE_PREFIX}{}", id.as_str()));
        record(PreviewVmOwnership {
            session_id: id.clone(),
            share_path: share.clone(),
            scratch_path: ScratchLayer::planned_path(&config.scratch_root, &id),
            liveness: GuestLiveness::Unknown,
            launched: false,
        })?;
        fs::DirBuilder::new()
            .mode(COPY_DIRECTORY_MODE)
            .create(&share)
            .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        walk_snapshot(&snapshot, Some(&share), limits.disk_bytes)?;
        validate_preview_snapshot_mount(&snapshot, snapshot_path)?;
        let copied = File::open(&share)
            .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        validate_preview_snapshot_mount(&copied, &share)?;
        let scratch = ScratchLayer::create(
            &id,
            &config.scratch_root,
            &config.artifacts.preview_base_image(),
            ScratchQuota::new(resources.scratch_bytes)?,
        )?;
        let artifacts = match services {
            Some(services) => config.artifacts.clone().with_service_disk(services.disk.clone()),
            None => config.artifacts.clone(),
        };
        let slot = services.and_then(|services| services.state.as_ref());
        let mut reused = false;
        let prepared = (|| {
            let restored = restore_state(&scratch, slot)?;
            reused = restored.is_some();
            #[cfg(target_os = "macos")]
            let launch_started = Instant::now();
            let plan = artifacts.device_plan(DevicePlanRequest {
                session_id: id.clone(),
                architecture: config.architecture,
                scratch_disk: scratch.scratch_path(),
                share: share.clone(),
                resources,
                held_share: Some(&copied),
                restored_source: restored.as_ref(),
                fresh_scratch: restored.is_none().then_some(&scratch),
                read_only_share: true,
            })?;
            #[cfg(target_os = "linux")]
            {
                let sidecar = config.artifacts.sidecar_directory().ok_or_else(|| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar)
                })?;
                let sidecars = super::linux::LinuxSidecars::resolve(sidecar, config.architecture)?;
                super::backend::start_linux(&plan, &sidecars, config.artifacts.runtime_directory())
            }
            #[cfg(target_os = "macos")]
            {
                super::backend::start_macos(&plan, launch_started)
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                Err(refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture))
            }
        })();
        let backend = match prepared {
            Ok(backend) => backend,
            Err(error) => {
                if let Err(cleanup) = discard_failed_preview_launch(scratch) {
                    retain_base_view_lease(&id, base_view_lease.take());
                    return Err(error.with_cleanup(cleanup));
                }
                return Err(error);
            }
        };
        retain_base_view_lease(&id, base_view_lease.clone());
        let backend = Arc::new(backend);
        let process_identity = match backend.recovery_identity() {
            Ok(identity) => identity,
            Err(error) => {
                stop_or_retain_lease(&backend, &id, &mut base_view_lease, &share)?;
                return Err(error);
            }
        };
        if let Err(error) = record(PreviewVmOwnership {
            session_id: id.clone(),
            share_path: share.clone(),
            scratch_path: scratch.scratch_path(),
            liveness: match process_identity {
                Some(identity) => GuestLiveness::ProcessIdentity(identity),
                None => GuestLiveness::Unknown,
            },
            launched: true,
        }) {
            stop_or_retain_lease(&backend, &id, &mut base_view_lease, &share)?;
            return Err(error);
        }
        let state = Arc::new(Mutex::new(PreviewTaskState::new()));
        if services.is_some() && config.artifacts.has_user_layer() {
            locked(&state).push_host_line(USER_LAYER_LEFT_OUT);
        }
        if reused {
            locked(&state).push_host_line(STATE_REUSED);
        }
        for name in frontend.iter().flat_map(|frontend| &frontend.unset) {
            locked(&state).push_host_line(&format!("{VARIABLE_UNSET}{name}\n"));
        }
        let egress = match reused {
            true => Ok(None),
            false => self.open_install_egress(&backend, &id, egress_hosts, &state),
        };
        let launched = egress.and_then(|egress| {
            let kept = (&scratch, reused);
            let plan =
                TaskPlan { install, start, frontend, test_backend, services, max_processes, kept };
            launch_tasks(&backend, &id, plan, &state, egress, (stopped, output))
        });
        let (reader, services_watch) = match launched {
            Ok(launched) => launched,
            Err(error) => {
                output(locked(&state).drain());
                if backend.stop(DEFAULT_STOP_GRACE).is_err() {
                    retain_base_view_lease(&id, base_view_lease.take());
                    let residue = vec![
                        TeardownResidue {
                            kind: ResidueKind::VmProcess,
                            identifier: id.to_string(),
                        },
                        TeardownResidue {
                            kind: ResidueKind::Mount,
                            identifier: share.display().to_string(),
                        },
                        TeardownResidue {
                            kind: ResidueKind::Overlay,
                            identifier: scratch.scratch_path().display().to_string(),
                        },
                    ];
                    return Err(Error::MicroVmTeardown { session_id: id, residue });
                }
                release_base_view_lease(&id);
                let residue = scratch.discard()?;
                if !residue.is_empty() {
                    return Err(Error::MicroVmTeardown { session_id: id, residue });
                }
                return Err(error);
            }
        };
        let guest = Arc::new(MicroVmPreviewGuest {
            id,
            backend,
            base_view_lease: Mutex::new(base_view_lease),
            scratch: Mutex::new(Some(scratch)),
            share: Mutex::new(Some(share)),
            state,
            reader: Mutex::new(Some(reader)),
            forwarder: Mutex::new(None),
            published: Mutex::new(Vec::new()),
            _services: services_watch,
        });
        let PreviewForwarders { frontend: mut forwarder, published } =
            match exposure.serve(&guest.backend, readiness.port) {
                Ok(forwarders) => forwarders,
                Err(error) => {
                    guest.stop();
                    return Err(error);
                }
            };
        *guest.published.lock().map_err(|_| invalid())? = published;
        let activity = || {
            let state = guest.state.lock().ok()?;
            (!stopped() && state.terminal.is_none()).then_some(state.received)
        };
        if let Err(error) = forwarder.probe(&readiness.route, &activity) {
            output(locked(&guest.state).drain());
            let forwarding_stop = forwarder.stop();
            guest.stop();
            forwarding_stop?;
            return Err(match error {
                Error::MicroVmRefused { .. } => {
                    refused(MicroVmStage::Stream, MicroVmRefusal::PreviewNotReady)
                }
                other => other,
            });
        }
        *guest.forwarder.lock().map_err(|_| invalid())? = Some(forwarder);
        Ok(guest)
    }
}

pub(super) fn locked<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    match state.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[derive(Default)]
pub struct GuestOutput {
    mark_bytes: usize,
}

impl GuestOutput {
    pub fn marked(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut shown = Vec::with_capacity(bytes.len());
        for byte in bytes {
            if *byte == HOST_LINE_MARK[self.mark_bytes] {
                self.mark_bytes += 1;
            } else {
                self.mark_bytes = usize::from(*byte == HOST_LINE_MARK[0]);
            }
            if self.mark_bytes == HOST_LINE_MARK.len() {
                self.mark_bytes = 0;
                shown.extend_from_slice(GUEST_LINE_MARK);
            }
            shown.push(*byte);
        }
        shown
    }
}

struct PreviewTaskState {
    logs: VecDeque<u8>,
    received: u64,
    guest: GuestOutput,
    terminal: Option<bool>,
    time_limit: bool,
}

impl PreviewTaskState {
    fn new() -> Self {
        Self {
            logs: VecDeque::new(),
            received: 0,
            guest: GuestOutput::default(),
            terminal: None,
            time_limit: false,
        }
    }

    fn drain(&mut self) -> Vec<u8> {
        self.logs.drain(..).collect()
    }

    fn push_host_line(&mut self, line: &str) {
        if self.logs.back().is_some_and(|last| *last != b'\n') {
            self.push(b"\n");
        }
        self.push(line.as_bytes());
    }

    fn push_guest(&mut self, bytes: &[u8]) {
        let shown = self.guest.marked(bytes);
        self.push(&shown);
    }

    fn push(&mut self, bytes: &[u8]) {
        self.received = self.received.saturating_add(1);
        for byte in bytes {
            if self.logs.len() == LOG_CAPACITY_BYTES {
                self.logs.pop_front();
            }
            self.logs.push_back(*byte);
        }
    }
}

struct MicroVmPreviewGuest {
    id: MicroVmSessionId,
    backend: Arc<BackendHandle>,
    base_view_lease: Mutex<Option<Arc<dyn std::any::Any + Send + Sync>>>,
    scratch: Mutex<Option<ScratchLayer>>,
    share: Mutex<Option<PathBuf>>,
    state: Arc<Mutex<PreviewTaskState>>,
    reader: Mutex<Option<JoinHandle<()>>>,
    forwarder: Mutex<Option<PreviewForwarder>>,
    published: Mutex<Vec<PreviewForwarder>>,
    _services: Option<PreviewServicesWatch>,
}

impl PreviewGuest for MicroVmPreviewGuest {
    fn stop(&self) -> PreviewGuestStop {
        let Ok(mut forwarder) = self.forwarder.lock() else {
            return PreviewGuestStop::Residue { guest_running: true };
        };
        let Ok(mut published) = self.published.lock() else {
            return PreviewGuestStop::Residue { guest_running: true };
        };
        let mut forwarder_failed = false;
        for mut active in forwarder.take().into_iter().chain(published.drain(..)) {
            forwarder_failed |= active.stop().is_err();
        }
        drop(published);
        drop(forwarder);
        if self.backend.stop(DEFAULT_STOP_GRACE).is_err() {
            let lease = match self.base_view_lease.lock() {
                Ok(mut lease) => lease.take(),
                Err(poisoned) => poisoned.into_inner().take(),
            };
            retain_base_view_lease(&self.id, lease);
            return PreviewGuestStop::Residue { guest_running: true };
        }
        release_base_view_lease(&self.id);
        let Ok(mut base_view_lease) = self.base_view_lease.lock() else {
            return PreviewGuestStop::Residue { guest_running: false };
        };
        base_view_lease.take();
        drop(base_view_lease);
        if forwarder_failed {
            return PreviewGuestStop::Residue { guest_running: false };
        }
        let Ok(mut reader) = self.reader.lock() else {
            return PreviewGuestStop::Residue { guest_running: false };
        };
        if let Some(handle) = reader.take()
            && handle.join().is_err()
        {
            return PreviewGuestStop::Residue { guest_running: false };
        }
        drop(reader);
        let Ok(mut scratch) = self.scratch.lock() else {
            return PreviewGuestStop::Residue { guest_running: false };
        };
        let scratch_removed = match scratch.as_ref() {
            Some(layer) => match layer.clone().discard() {
                Ok(residue) if residue.is_empty() => {
                    scratch.take();
                    true
                }
                Ok(_) | Err(_) => false,
            },
            None => true,
        };
        if !scratch_removed {
            return PreviewGuestStop::Residue { guest_running: false };
        }
        let Ok(mut share) = self.share.lock() else {
            return PreviewGuestStop::Residue { guest_running: false };
        };
        match share.as_ref() {
            Some(directory) if fs::remove_dir_all(directory).is_ok() => {
                share.take();
                PreviewGuestStop::Stopped
            }
            Some(_) => PreviewGuestStop::Residue { guest_running: false },
            None => PreviewGuestStop::Stopped,
        }
    }

    fn wait(&self) -> Result<Option<()>> {
        let state = self.state.lock().map_err(|_| invalid())?;
        match state.terminal {
            None => Ok(None),
            Some(true) => Ok(Some(())),
            Some(false) if state.time_limit => {
                Err(refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut))
            }
            Some(false) => Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stream,
                session_id: self.id.clone(),
                cause: None,
            }),
        }
    }

    fn logs(&self) -> Result<Vec<Vec<u8>>> {
        let mut state = self.state.lock().map_err(|_| invalid())?;
        if state.logs.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![state.logs.drain(..).collect()])
    }

    fn endpoint(&self) -> Option<String> {
        let forwarder = self.forwarder.lock().ok()?;
        let forwarder = forwarder.as_ref()?;
        forwarder.is_available().then(|| forwarder.endpoint())
    }

    fn bootstrap_url(&self) -> Result<Option<String>> {
        let forwarder = self.forwarder.lock().map_err(|_| invalid())?;
        match forwarder.as_ref() {
            Some(forwarder) if forwarder.is_available() => forwarder.bootstrap_url().map(Some),
            _ => Ok(None),
        }
    }

    fn probe_route(&self, route: &str) -> Result<u16> {
        let forwarder = self.forwarder.lock().map_err(|_| invalid())?;
        let forwarder = forwarder.as_ref().ok_or_else(invalid)?;
        forwarder.probe_status(route)
    }
}

#[derive(Clone, Copy)]
struct TaskPlan<'a> {
    install: &'a PreviewCommand,
    start: &'a PreviewCommand,
    frontend: Option<&'a PreviewPlanFrontend>,
    test_backend: Option<&'a PreviewBackend>,
    services: Option<&'a PreviewServicesLaunch>,
    max_processes: u16,
    kept: (&'a ScratchLayer, bool),
}

struct TaskRun {
    task: GuestTask,
    runtime: Duration,
}

enum TaskEnd {
    Succeeded,
    Failed(String),
}

fn last_line(tail: &[u8]) -> String {
    let text = String::from_utf8_lossy(tail);
    let line = text.lines().rev().find(|line| !line.trim().is_empty());
    line.into_iter()
        .flat_map(str::chars)
        .filter(|character| !character.is_control())
        .take(MAX_LAST_LINE_CHARS)
        .collect()
}

fn frontend_host_port(frontend: Option<&PreviewPlanFrontend>, guest_port: u16) -> u16 {
    let mapped = frontend
        .iter()
        .flat_map(|frontend| &frontend.ports)
        .filter(|port| port.container == guest_port)
        .find_map(|port| port.published);
    match mapped {
        Some(port) => port,
        None => guest_port,
    }
}

fn run_to_end(
    backend: &Arc<BackendHandle>,
    id: &MicroVmSessionId,
    run: TaskRun,
    state: &Arc<Mutex<PreviewTaskState>>,
    stopped: &dyn Fn() -> bool,
) -> Result<TaskEnd> {
    let TaskRun { task: install_task, runtime } = run;
    let mut tail = VecDeque::new();
    let mut install_stream = connect_worker_stream(backend, id)?;
    write_request(&mut install_stream, &install_task)?;
    let mut protocol = GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES)?;
    protocol.acknowledge(&mut install_stream)?;
    let deadline = Instant::now() + runtime + FRAME_DRAIN;
    set_guest_read_timeout(&*install_stream, STOP_POLL)?;
    let running = || !stopped();
    loop {
        let next =
            protocol.next(&mut Gated { inner: &mut install_stream, open: &running }, deadline);
        if stopped() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::GuestStreamClosed));
        }
        let (event, residue) = match next {
            Ok(next) => next,
            Err(error) => {
                let error = error.to_string();
                state.lock().map_err(|_| invalid())?.push(error.as_bytes());
                return Ok(TaskEnd::Failed(error));
            }
        };
        match event {
            SessionEvent::Stdout { bytes, .. } | SessionEvent::Stderr { bytes, .. } => {
                tail.extend(bytes.as_slice());
                tail.drain(..tail.len().saturating_sub(MAX_TASK_TAIL_BYTES));
                state.lock().map_err(|_| invalid())?.push_guest(bytes.as_slice());
            }
            SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. } if !residue => break,
            SessionEvent::Exited { .. } => {
                return Ok(TaskEnd::Failed(last_line(tail.make_contiguous())));
            }
            _ => {}
        }
    }
    await_guest_task_close_bounded(&mut *install_stream, id, Instant::now() + DEFAULT_STOP_GRACE)?;
    Ok(TaskEnd::Succeeded)
}

fn install_task(
    command: &PreviewCommand,
    max_processes: u16,
    directory: Option<&str>,
    registry: bool,
) -> Result<TaskRun> {
    let environment: Vec<_> = match registry {
        true => registry_environment().collect(),
        false => Vec::new(),
    };
    let task = preview_task(command, max_processes, environment, directory)?;
    Ok(TaskRun { task, runtime: TASK_RUNTIME })
}

fn script_task(script: &str, max_processes: u16) -> Result<TaskRun> {
    let arguments = vec!["-c".into(), SCRIPT_WRAPPER.into(), format!("./{script}").into()];
    let program = (SCRIPT_SHELL, arguments, SCRIPT_RUNTIME);
    let task = task(program, max_processes, Vec::new(), Some(SCRIPT_DIRECTORY))?;
    Ok(TaskRun { task, runtime: SCRIPT_RUNTIME })
}

fn restore_state(scratch: &ScratchLayer, slot: Option<&PreviewStateSlot>) -> Result<Option<File>> {
    let Some(slot) = slot else { return Ok(None) };
    let cache = AgentEnvironmentCache::open(&slot.app_data)?;
    match cache.select_setup_snapshot(&slot.key)? {
        Some(selected) => scratch.restore_environment(&cache, &selected),
        None => Ok(None),
    }
}

fn keep_state(
    watch: &PreviewServicesWatch,
    scratch: &ScratchLayer,
    slot: &PreviewStateSlot,
    stopped: &dyn Fn() -> bool,
) -> Result<()> {
    let cache = AgentEnvironmentCache::open(&slot.app_data)?;
    let kept = watch.while_frozen(stopped, || {
        scratch.publish_environment(&cache, &slot.key)?;
        cache.record_setup(&slot.key)
    });
    if kept.is_err() {
        cache.rebuild(&slot.key)?;
    }
    kept
}

fn launch_tasks(
    backend: &Arc<BackendHandle>,
    id: &MicroVmSessionId,
    plan: TaskPlan<'_>,
    state: &Arc<Mutex<PreviewTaskState>>,
    egress: Option<InstallEgress>,
    (stopped, output): (&dyn Fn() -> bool, &dyn Fn(Vec<u8>)),
) -> Result<(JoinHandle<()>, Option<PreviewServicesWatch>)> {
    let TaskPlan { install, start, frontend, test_backend, services, max_processes, kept } = plan;
    let (scratch, reused) = kept;
    let directory = services.map(|services| services.directory.as_str());
    if !reused {
        let run = install_task(install, max_processes, directory, egress.is_some())?;
        if let TaskEnd::Failed(_) = run_to_end(backend, id, run, state, stopped)? {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::PreviewInstallFailed));
        }
    }
    if let Some(egress) = egress {
        egress.finish()?;
    }
    let services_watch = match services {
        Some(services) => {
            let shown = Arc::clone(state);
            let lines = Arc::new(move |line: PreviewServiceLine| match line {
                PreviewServiceLine::Status(line) => locked(&shown).push_host_line(&line),
                PreviewServiceLine::Output(bytes) => locked(&shown).push_guest(&bytes),
            });
            let drain = || {
                let logs = locked(state).drain();
                if !logs.is_empty() {
                    output(logs);
                }
            };
            let connect = || connect_worker_stream(backend, id);
            let watch = start_preview_services(&connect, services, lines, stopped, &drain);
            drain();
            let watch = watch?;
            if let Some(script) = &services.script {
                let shown_stopped = || {
                    drain();
                    stopped()
                };
                let run = script_task(script, max_processes)?;
                let ended = run_to_end(backend, id, run, state, &shown_stopped)?;
                drain();
                if let TaskEnd::Failed(line) = ended {
                    return Err(Error::PreviewScriptStopped { line });
                }
                watch.settle(&services.names, stopped, &drain)?;
                drain();
            }
            Some(watch)
        }
        None => None,
    };
    let slot = services.and_then(|services| services.state.as_ref()).filter(|_| !reused);
    if let (Some(watch), Some(slot)) = (&services_watch, slot)
        && let Err(error) = keep_state(watch, scratch, slot, stopped)
    {
        locked(state).push_host_line(&format!("{STATE_NOT_KEPT}{error}\n"));
    }
    let start_environment = frontend
        .iter()
        .flat_map(|frontend| &frontend.environment)
        .map(|(name, value)| (OsString::from(name), OsString::from(value.expose())))
        .chain(
            START_ENVIRONMENT
                .into_iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        )
        .chain(
            test_backend
                .map(|test| (OsString::from(&test.variable), OsString::from(&test.address))),
        )
        .collect();
    let start_task = preview_task(start, max_processes, start_environment, directory)?;
    let mut start_stream = connect_worker_stream(backend, id)?;
    write_request(&mut start_stream, &start_task)?;
    let mut protocol = GuestTaskProtocol::with_output_updates(MAX_WORKER_OUTPUT_UPDATES)?;
    protocol.acknowledge(&mut start_stream)?;
    let reader_state = Arc::clone(state);
    let reader = std::thread::Builder::new()
        .name("gitvane-preview-output".to_owned())
        .spawn(move || {
            let deadline = Instant::now() + TASK_RUNTIME + FRAME_DRAIN;
            loop {
                let event = protocol.next(&mut start_stream, deadline);
                let mut state = match reader_state.lock() {
                    Ok(state) => state,
                    Err(_) => return,
                };
                match event {
                    Ok((
                        SessionEvent::Stdout { bytes, .. } | SessionEvent::Stderr { bytes, .. },
                        _,
                    )) => {
                        state.push_guest(bytes.as_slice());
                    }
                    Ok((
                        SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. },
                        false,
                    )) => {
                        state.terminal = Some(true);
                        return;
                    }
                    Ok((SessionEvent::Exited { .. }, _)) => {
                        state.terminal = Some(false);
                        return;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        state.time_limit = matches!(
                            error,
                            Error::MicroVmRefused { reason: MicroVmRefusal::GuestTaskTimedOut, .. }
                        );
                        state.terminal = Some(false);
                        return;
                    }
                }
            }
        })
        .map_err(|_| Error::MicroVmFailed {
            stage: MicroVmStage::Stream,
            session_id: id.clone(),
            cause: None,
        })?;
    Ok((reader, services_watch))
}

fn preview_task(
    command: &PreviewCommand,
    max_processes: u16,
    environment: Vec<(OsString, OsString)>,
    services_directory: Option<&str>,
) -> Result<GuestTask> {
    let executable = supported_preview_command(command)?;
    let arguments = command.args.iter().map(|argument| OsString::from(argument.as_str())).collect();
    let program = (executable, arguments, TASK_RUNTIME);
    task(program, max_processes, environment, services_directory)
}

fn task(
    (executable, arguments, max_runtime): (&str, Vec<OsString>, Duration),
    max_processes: u16,
    mut environment: Vec<(OsString, OsString)>,
    services_directory: Option<&str>,
) -> Result<GuestTask> {
    if let Some(directory) = services_directory {
        environment.push((PREVIEW_DIRECTORY_VARIABLE.into(), directory.into()));
    }
    let profile = WorkerProcessProfile::new(PathBuf::from(executable), arguments, environment)
        .map_err(|_| invalid())?;
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime,
            termination_grace: DEFAULT_STOP_GRACE,
            drain_deadline: DEFAULT_STOP_GRACE,
            output_updates: MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .map_err(|_| invalid())?
    .with_process_cap(max_processes)
    .map(match services_directory {
        Some(_) => GuestTask::for_preview_beside_services,
        None => GuestTask::for_preview,
    })
}

fn walk_snapshot(source: &File, destination: Option<&Path>, limit: u64) -> Result<u64> {
    let device = source.metadata().map_err(|_| invalid())?.dev();
    let mut copied = 0_u64;
    let root = source.try_clone().map_err(|_| invalid())?;
    let mut pending = vec![(root, destination.map(Path::to_path_buf))];
    while let Some((directory, target)) = pending.pop() {
        let entries = Dir::read_from(&directory).map_err(|_| invalid())?;
        for entry in entries {
            let entry = entry.map_err(|_| invalid())?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            let name = OsStr::from_bytes(name);
            let opened = File::from(
                openat(
                    &directory,
                    name,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|_| invalid())?,
            );
            let metadata = opened.metadata().map_err(|_| invalid())?;
            if metadata.dev() != device {
                return Err(invalid());
            }
            let path = target.as_ref().map(|target| target.join(name));
            if metadata.is_dir() {
                if let Some(path) = &path {
                    fs::DirBuilder::new()
                        .mode(COPY_DIRECTORY_MODE)
                        .create(path)
                        .map_err(|_| invalid())?;
                }
                pending.push((opened, path));
            } else if metadata.is_file() && metadata.nlink() == SINGLE_LINK {
                copied = copied.checked_add(metadata.len()).ok_or_else(invalid)?;
                if copied > limit {
                    return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
                }
                if let Some(path) = path {
                    let mut output = File::create(path).map_err(|_| invalid())?;
                    let mut input = opened;
                    let actual = std::io::copy(&mut input, &mut output).map_err(|_| invalid())?;
                    if actual != metadata.len() {
                        return Err(invalid());
                    }
                    output
                        .set_permissions(fs::Permissions::from_mode(
                            metadata.mode() & COPY_FILE_MODE_BITS,
                        ))
                        .map_err(|_| invalid())?;
                    output.flush().map_err(|_| invalid())?;
                }
            } else {
                return Err(invalid());
            }
        }
    }
    Ok(copied)
}

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

fn classify(error: Error) -> (MicroVmStage, MicroVmRefusal) {
    match error {
        Error::MicroVmRefused { stage, reason } => (stage, reason),
        _ => (MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
    }
}

fn invalid() -> Error {
    refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree)
}

use agents::ContainedWorkerBackend;
use agents::microvm::backend::{AntigravityDisks, GuestLayerDisk};
#[cfg(all(target_os = "linux", feature = "test-support"))]
use agents::microvm::linux::SidecarOwnerPolicy;
use agents::microvm::overlay::ScratchRoot;
use agents::microvm::preview::MicroVmPreviewLauncher;
#[cfg(target_os = "linux")]
use agents::microvm::session::DevicePlanRequest;
use agents::microvm::session::{
    GuestTransport, MicroVmRunner, MicroVmSession, MicroVmWorkerBackend, NativeGuestTransport,
    NativeSessionBackend, ResourceLimits, SessionArtifactFiles, SessionArtifacts, SessionCapacity,
    SessionGateway, SessionServices, SessionSpec, SqlSessionRecords, SystemSessionClock,
};
use agents::{
    GuestTask, RepositoryLeaseFence, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile,
};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunFailure, RunGroupId,
    RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition, WorktreeId,
};
use shared_types::guest_artifact::GuestLayerFetch;
use shared_types::guest_manifest::decode_guest_manifest;
use shared_types::microvm::{GuestArchitecture, read_bounded_sha256};
use shared_types::microvm::{SessionDescription, SessionEvent};
use shared_types::user_guest_layer::UserLayerBuildRequest;
use shared_types::user_guest_layer::UserLayerBuildStage;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use store::guest_layer_cache::GuestLayerStaging;
use store::{AgentRunRecord, SqlStore};

#[cfg(target_os = "linux")]
use agents::microvm::{
    backend::{BackendHandle, GuestResources, MIN_MEMORY_BYTES, MIN_VCPUS},
    linux::{LinuxBackend, LinuxSidecars},
    session::connect_worker_stream,
    task_protocol::{GuestTaskProtocol, write_request},
};
#[cfg(target_os = "linux")]
use shared_errors::MicroVmSessionId;
#[cfg(target_os = "linux")]
use shared_types::microvm::GuestExit;
#[cfg(target_os = "linux")]
use std::time::Instant;

const GUEST_DIRECTORY: &str = "guest-image";
#[cfg(target_os = "linux")]
const SIDECAR_DIRECTORY: &str = "sidecars";
const MANIFEST_FILE: &str = "manifest.json";
const KERNEL_FILE: &str = "kernel";
const BASE_DISK_FILE: &str = "rootfs.squashfs";
#[cfg(not(target_os = "macos"))]
const SCRATCH_DIRECTORY: &str = "microvm-scratch";
const SCRATCH_ROOT_ENVIRONMENT: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
#[cfg(target_os = "macos")]
const DISKUTIL_PATH: &str = "/usr/sbin/diskutil";
#[cfg(target_os = "macos")]
const DISKUTIL_EXTERNAL_PHYSICAL_ARGS: [&str; 4] = ["list", "-plist", "external", "physical"];
#[cfg(target_os = "macos")]
const DISK_DEVICE_PREFIX: &str = "/dev/disk";
#[cfg(target_os = "macos")]
const DISK_DEVICE_DIRECTORY_PREFIX: &str = "/dev/";
#[cfg(target_os = "macos")]
const DISK_INTERNAL_KEY: &str = "Internal";
#[cfg(target_os = "macos")]
const DISK_DEVICE_KEY: &str = "DeviceNode";
#[cfg(target_os = "macos")]
const DISK_LIST_KEY: &str = "AllDisks";
#[cfg(target_os = "macos")]
const APFS_CONTAINERS_KEY: &str = "Containers";
#[cfg(target_os = "macos")]
const DISKUTIL_INFO_ARGS: [&str; 2] = ["info", "-plist"];
#[cfg(target_os = "macos")]
const DISKUTIL_APFS_LIST_ARGS: [&str; 3] = ["apfs", "list", "-plist"];
const RUNTIME_DIRECTORY: &str = "microvm-runtime";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const WRITABLE_MODE_BITS: u32 = 0o222;
const SECURE_DIRECTORY_MODE: u32 = 0o700;
const UNTRUSTED_MODE_BITS: u32 = 0o077;
const SINGLE_LINK: u64 = 1;
const SHA256_BYTES: usize = 32;
const SHA256_HEX_BYTES: usize = SHA256_BYTES * 2;
const EGRESS_REVISION: u64 = 1;
const DEFAULT_VCPUS: u8 = 2;
const DEFAULT_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
const DEFAULT_SCRATCH_BYTES: u64 = 1024 * 1024 * 1024;
const DEFAULT_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_RUNTIME: Duration = Duration::from_secs(3600);
const BUILDER_FENCE: u64 = 1;
const BUILDER_STOP_GRACE: Duration = Duration::from_secs(5);
const BUILDER_OUTPUT_UPDATES: usize = 256;
const BUILDER_PROGRAM: &str = "/bin/gitvane-layer-build";
const BUILDER_NAME_FLAG: &str = "--name";
const BUILDER_REVISION_FLAG: &str = "--nixpkgs-revision";
const BUILDER_PACKAGES_FLAG: &str = "--packages";
const BUILDER_FLAKE_FLAG: &str = "--flake-ref";
const BUILDER_LAYER_FILE: &str = "layer.squashfs";
const BUILDER_MANIFEST_FILE: &str = "manifest.json";
const BUILDER_SUCCESS_CODE: i32 = 0;
const BUILDER_TASK_REF_PREFIX: &str = "user-layer:";
const ACCOUNT_TASK_REF_PREFIX: &str = "account-sign-in:";
const BUILDER_FIRST_ATTEMPT: u64 = 0;
const BUILDER_ACTIVE_ATTEMPT: u64 = 1;
const BUILDER_FIRST_REVISION: u64 = 0;
const BUILDER_CLOCK_UNAVAILABLE: &str = "builder clock unavailable";
const BUILDER_STARTING_UNITS: u64 = 1;
const BUILDER_BUILDING_UNITS: u64 = 2;
#[cfg(target_os = "linux")]
const PROBE_SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(target_os = "linux")]
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(target_os = "linux")]
const PROBE_STOP_GRACE: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const PROBE_OUTPUT_UPDATES: usize = agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
#[cfg(target_os = "linux")]
const PROBE_SHARE_DIRECTORY: &str = "worktree";
#[cfg(target_os = "linux")]
const PROBE_SCRATCH_FILE: &str = "scratch.img";
#[cfg(target_os = "linux")]
const PROBE_SHELL: &str = "/bin/sh";
#[cfg(target_os = "linux")]
const PROBE_SHELL_COMMAND_ARGUMENT: &str = "-c";
#[cfg(target_os = "linux")]
const PROBE_VM_KEY: &str = "vm";
#[cfg(target_os = "linux")]
const PROBE_VIRTIO_KEY: &str = "virtiofsd";
#[cfg(target_os = "linux")]
const PROBE_PID_KEY: &str = "pid";
#[cfg(target_os = "linux")]
const PROBE_COMMAND: &str = "set -- /sys/class/net/*; [ \"$#\" -eq 1 ] && [ \"$1\" = /sys/class/net/lo ] && [ -b /dev/vda ] && [ -b /dev/vdb ] && [ ! -e /dev/vdc ] && [ ! -e /dev/kvm ] && exec /bin/true";
#[cfg(target_os = "linux")]
const PROBE_APP_PROFILE: &str = "gitvane (enforce)";
#[cfg(target_os = "linux")]
const PROBE_VM_PROFILE: &str = "gitvane-cloud-hypervisor (enforce)";
#[cfg(target_os = "linux")]
const PROBE_VIRTIO_PROFILE: &str = "gitvane-virtiofsd (enforce)";
#[cfg(target_os = "linux")]
const PROBE_SUCCESS_CODE: i32 = 0;

#[cfg(target_os = "linux")]
pub struct LinuxProbeReport {
    pub app_profile: String,
    pub vm_profile: String,
    pub virtio_profile: String,
    pub exit: GuestExit,
}

#[cfg(target_os = "macos")]
#[derive(serde::Deserialize)]
struct ApfsDevice {
    #[serde(rename = "DeviceIdentifier")]
    identifier: String,
}

#[cfg(target_os = "macos")]
#[derive(serde::Deserialize)]
struct ApfsContainer {
    #[serde(rename = "Volumes")]
    volumes: Vec<ApfsDevice>,
    #[serde(rename = "PhysicalStores")]
    physical_stores: Vec<ApfsDevice>,
}
const VCPUS_ENV: &str = "GITVANE_MICROVM_VCPUS";
const MEMORY_BYTES_ENV: &str = "GITVANE_MICROVM_MEMORY_BYTES";
const SCRATCH_BYTES_ENV: &str = "GITVANE_MICROVM_SCRATCH_BYTES";
const OUTPUT_BYTES_ENV: &str = "GITVANE_MICROVM_OUTPUT_BYTES";
const RUNTIME_SECONDS_ENV: &str = "GITVANE_MICROVM_RUNTIME_SECONDS";

fn resource_setting<T: FromStr>(name: &str, default: T) -> Result<T> {
    match std::env::var(name) {
        Ok(value) => value.parse().map_err(|_| resource_setting_error()),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(std::env::VarError::NotUnicode(_)) => Err(resource_setting_error()),
    }
}

fn resource_setting_error() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason: MicroVmRefusal::DiskLimit }
}

pub fn configured_resource_limits() -> Result<ResourceLimits> {
    let scratch_bytes = resource_setting(SCRATCH_BYTES_ENV, DEFAULT_SCRATCH_BYTES)?;
    ResourceLimits::new(
        resource_setting(VCPUS_ENV, DEFAULT_VCPUS)?,
        resource_setting(MEMORY_BYTES_ENV, DEFAULT_MEMORY_BYTES)?,
        scratch_bytes,
        resource_setting(OUTPUT_BYTES_ENV, DEFAULT_OUTPUT_BYTES)?,
        Duration::from_secs(resource_setting(RUNTIME_SECONDS_ENV, DEFAULT_RUNTIME.as_secs())?),
    )
}

pub fn limits_for_app_settings(
    base: ResourceLimits,
    settings: &shared_types::SandboxingSettings,
) -> Result<ResourceLimits> {
    ResourceLimits::new(
        settings.cpu_count,
        settings.memory_bytes,
        base.scratch_bytes(),
        settings.output_bytes,
        Duration::from_secs(settings.runtime_seconds),
    )
}

pub struct MicroVmBundle {
    architecture: GuestArchitecture,
    manifest_digest: String,
    artifacts: SessionArtifacts,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
    app_data_dir: PathBuf,
}

struct BuilderSessionRun<'a> {
    request: &'a UserLayerBuildRequest,
    revision: &'a str,
    record: &'a mut AgentRunRecord,
    store: &'a SqlStore,
    max_runtime: Duration,
    publish: crate::user_layers::UserLayerProgressPublisher,
}

struct ServiceRun {
    root: Arc<tempfile::TempDir>,
    checkout: PathBuf,
    worktree: git_engine::AgentWorktreeIdentity,
    record: AgentRunRecord,
}

pub struct AccountSession {
    pub session: MicroVmSession,
    pub events: tokio::sync::mpsc::Receiver<SessionEvent>,
    store: Arc<SqlStore>,
    record: AgentRunRecord,
    _root: Arc<tempfile::TempDir>,
}

impl AccountSession {
    pub async fn finish(mut self, succeeded: bool) -> Result<()> {
        let stopped = self.session.stop(BUILDER_STOP_GRACE).await;
        let ended = succeeded && stopped.is_ok();
        let settled = finish_service_run(self.store.as_ref(), &mut self.record, ended).await;
        stopped?;
        settled
    }
}

pub struct BuiltUserLayerOutput {
    _root: Arc<tempfile::TempDir>,
    pub layer: PathBuf,
    pub manifest: PathBuf,
    store: Arc<SqlStore>,
    record: AgentRunRecord,
}

impl BuiltUserLayerOutput {
    pub async fn finish(mut self, succeeded: bool) -> Result<()> {
        finish_service_run(self.store.as_ref(), &mut self.record, succeeded).await
    }
}

async fn finish_service_run(
    store: &SqlStore,
    record: &mut AgentRunRecord,
    succeeded: bool,
) -> Result<()> {
    let (state, failure) = if succeeded {
        (RunState::Completed, None)
    } else {
        (RunState::Failed, Some(RunFailure::RunnerFailed))
    };
    advance_builder_run(store, record, state, RunStepKind::GuestExit, failure).await
}

impl MicroVmBundle {
    pub async fn open_account_session(
        self,
        store: Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
        account: AccountId,
        launcher: GuestLayerDisk,
        disks: AntigravityDisks,
    ) -> Result<AccountSession> {
        let task_ref = format!("{ACCOUNT_TASK_REF_PREFIX}{}", account.as_str());
        let ServiceRun { root, checkout, worktree, mut record } =
            self.prepare_service_run(store.as_ref(), RunKind::AccountSignIn, task_ref).await?;
        let lease = Arc::clone(&root);
        let started = async {
            let (spec, services) = self.service_session(
                &store,
                gateway,
                record.run.run_id,
                (checkout, worktree),
                |artifacts| artifacts.with_antigravity(launcher, disks).with_artifact_lease(lease),
            )?;
            MicroVmSession::start(spec.with_egress_account_id(Some(account)), services).await
        }
        .await;
        let (session, events) = match started {
            Ok(started) => started,
            Err(error) => {
                finish_service_run(store.as_ref(), &mut record, false).await?;
                return Err(error);
            }
        };
        let running = advance_builder_run(
            store.as_ref(),
            &mut record,
            RunState::Running,
            RunStepKind::RunnerStart,
            None,
        )
        .await;
        let opened = AccountSession { session, events, store, record, _root: root };
        match running {
            Ok(()) => Ok(opened),
            Err(error) => {
                opened.finish(false).await?;
                Err(error)
            }
        }
    }

    async fn prepare_service_run(
        &self,
        store: &SqlStore,
        kind: RunKind,
        task_ref: String,
    ) -> Result<ServiceRun> {
        let root = Arc::new(
            tempfile::tempdir_in(&self.app_data_dir)
                .map_err(|_| artifact_error(MicroVmRefusal::GuestLayerUnavailable))?,
        );
        let run_id = AgentRunId::generate()?;
        let worktree_id = WorktreeId::generate()?;
        let (checkout, worktree) =
            git_engine::create_private_builder_worktree(root.path(), run_id, worktree_id)?;
        let mut record = builder_run_record(run_id, &checkout, &worktree, kind, task_ref)?;
        store.insert_agent_run(record.clone()).await?;
        advance_builder_run(store, &mut record, RunState::Preparing, RunStepKind::Admission, None)
            .await?;
        record.run.worktree_id = Some(worktree.worktree_id);
        record.run.worktree_path = Some(
            worktree
                .canonical_path
                .to_str()
                .ok_or_else(|| artifact_error(MicroVmRefusal::UnsafeWorktree))?
                .to_owned(),
        );
        record.worktree_admin_identity = Some(worktree.admin_identity.clone());
        record.run.disposition = WorktreeDisposition::Active;
        advance_builder_run(
            store,
            &mut record,
            RunState::Preparing,
            RunStepKind::WorktreeCreate,
            None,
        )
        .await?;
        Ok(ServiceRun { root, checkout, worktree, record })
    }

    fn service_session(
        self,
        store: &Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
        run_id: AgentRunId,
        (checkout, worktree): (PathBuf, git_engine::AgentWorktreeIdentity),
        attach: impl FnOnce(SessionArtifacts) -> SessionArtifacts,
    ) -> Result<(SessionSpec, SessionServices)> {
        let description = SessionDescription::new(
            run_id,
            IsolationClass::MicroVm,
            self.architecture,
            self.manifest_digest,
        )?;
        let spec = SessionSpec::new(
            description,
            RepositoryLeaseFence::new(BUILDER_FENCE)
                .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?,
            worktree,
            checkout,
            attach(self.artifacts),
            SessionCapacity::new(self.scratch_root, self.limits),
            EGRESS_REVISION,
        )?;
        let services = SessionServices::new(
            Arc::new(NativeSessionBackend),
            Arc::new(SqlSessionRecords::new(Arc::clone(store))),
            gateway,
            Arc::new(NativeGuestTransport::new()),
            Arc::new(SystemSessionClock),
        )
        .with_transport_factory(Arc::new(|| -> Arc<dyn GuestTransport> {
            Arc::new(NativeGuestTransport::new())
        }));
        Ok((spec, services))
    }

    pub async fn run_user_layer_builder(
        self,
        store: Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
        request: &UserLayerBuildRequest,
        revision: &str,
        builder: GuestLayerDisk,
        publish: crate::user_layers::UserLayerProgressPublisher,
    ) -> Result<BuiltUserLayerOutput> {
        request.validate()?;
        let task_ref = format!("{BUILDER_TASK_REF_PREFIX}{}", request.name);
        let ServiceRun { root, checkout, worktree, mut record } =
            self.prepare_service_run(store.as_ref(), RunKind::UserLayerBuild, task_ref).await?;
        let layer = worktree.canonical_path.join(BUILDER_LAYER_FILE);
        let manifest = worktree.canonical_path.join(BUILDER_MANIFEST_FILE);
        let max_runtime = self.limits.runtime();
        let lease = Arc::clone(&root);
        let result = async {
            let (spec, services) = self.service_session(
                &store,
                gateway,
                record.run.run_id,
                (checkout, worktree),
                |artifacts| artifacts.with_layers(vec![builder]).with_artifact_lease(lease),
            )?;
            Self::run_builder_session(
                spec,
                services,
                BuilderSessionRun {
                    request,
                    revision,
                    record: &mut record,
                    store: store.as_ref(),
                    max_runtime,
                    publish: Arc::clone(&publish),
                },
            )
            .await
        }
        .await;
        if let Err(error) = result {
            finish_service_run(store.as_ref(), &mut record, false).await?;
            return Err(error);
        }
        Ok(BuiltUserLayerOutput { _root: root, layer, manifest, store, record })
    }

    async fn run_builder_session(
        spec: SessionSpec,
        services: SessionServices,
        run: BuilderSessionRun<'_>,
    ) -> Result<()> {
        let BuilderSessionRun { request, revision, record, store, max_runtime, publish } = run;
        let profile = WorkerProcessProfile::new(
            PathBuf::from(BUILDER_PROGRAM),
            builder_arguments(request, revision)?,
            Vec::new(),
        )
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?;
        let task = GuestTask::new(WorkerProcessLaunch {
            profile: Arc::new(profile),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime,
                termination_grace: BUILDER_STOP_GRACE,
                drain_deadline: BUILDER_STOP_GRACE,
                output_updates: BUILDER_OUTPUT_UPDATES,
            },
        })
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?
        .for_agent_git();
        crate::user_layers::publish_progress(
            &publish,
            &request.name,
            UserLayerBuildStage::Starting,
            BUILDER_STARTING_UNITS,
        )?;
        let (session, mut events) = MicroVmSession::start(spec, services).await?;
        if let Err(error) =
            advance_builder_run(store, record, RunState::Running, RunStepKind::RunnerStart, None)
                .await
        {
            session.stop(BUILDER_STOP_GRACE).await?;
            return Err(error);
        }
        let result = async {
            crate::user_layers::publish_progress(&publish, &request.name, UserLayerBuildStage::Building, BUILDER_BUILDING_UNITS)?;
            let run = session.run_guest_task(&task);
            tokio::pin!(run);
            let mut events_open = true;
            loop {
                tokio::select! {
                    result = &mut run => break result,
                    event = events.recv(), if events_open => match event {
                        Some(SessionEvent::Stdout { .. } | SessionEvent::Stderr { .. }) => {
                            crate::user_layers::publish_progress(&publish, &request.name, UserLayerBuildStage::Building, BUILDER_BUILDING_UNITS)?;
                        }
                        Some(_) => {}
                        None => events_open = false,
                    },
                }
            }
        }.await;
        let stopped = session.stop(BUILDER_STOP_GRACE).await;
        let result = match (result, stopped) {
            (_, Err(error)) => return Err(error),
            (Err(error), Ok(_)) => return Err(error),
            (Ok(result), Ok(_)) => result,
        };
        if result.exit_code != BUILDER_SUCCESS_CODE {
            return Err(artifact_error(MicroVmRefusal::GuestLayerUnavailable));
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    pub fn probe_linux_guest(&self) -> Result<LinuxProbeReport> {
        let app_profile = probe_profile(std::process::id())?;
        if app_profile != PROBE_APP_PROFILE {
            return Err(probe_refused(
                MicroVmStage::Preflight,
                MicroVmRefusal::InsufficientIsolation,
            ));
        }
        let root = tempfile::tempdir()
            .map_err(|_| probe_refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        let share = root.path().join(PROBE_SHARE_DIRECTORY);
        fs::create_dir(&share)
            .map_err(|_| probe_refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        let scratch = root.path().join(PROBE_SCRATCH_FILE);
        File::create(&scratch)
            .and_then(|file| file.set_len(PROBE_SCRATCH_BYTES))
            .map_err(|_| probe_refused(MicroVmStage::Mount, MicroVmRefusal::DiskLimit))?;
        let sidecar_dir = self
            .artifacts
            .sidecar_directory()
            .ok_or_else(|| probe_refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        let sidecars = LinuxSidecars::resolve(sidecar_dir, self.architecture)?;
        let session = MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())?;
        let plan = self.artifacts.device_plan(DevicePlanRequest {
            session_id: session.clone(),
            architecture: self.architecture,
            scratch_disk: scratch,
            share,
            resources: GuestResources {
                vcpus: MIN_VCPUS,
                memory_bytes: MIN_MEMORY_BYTES,
                scratch_bytes: PROBE_SCRATCH_BYTES,
            },
            held_share: None,
            restored_source: None,
            fresh_scratch: None,
            read_only_share: false,
        })?;
        let handle = LinuxBackend::start(&plan, &sidecars, self.artifacts.runtime_directory())?;
        let result = (|| -> Result<LinuxProbeReport> {
            let identity = handle.recovery_identity()?.ok_or_else(|| {
                probe_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)
            })?;
            let identity: serde_json::Value = serde_json::from_str(&identity).map_err(|_| {
                probe_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)
            })?;
            let vm_profile = probe_child_profile(&identity, PROBE_VM_KEY)?;
            let virtio_profile = probe_child_profile(&identity, PROBE_VIRTIO_KEY)?;
            if vm_profile != PROBE_VM_PROFILE || virtio_profile != PROBE_VIRTIO_PROFILE {
                return Err(probe_refused(
                    MicroVmStage::Preflight,
                    MicroVmRefusal::InsufficientIsolation,
                ));
            }
            let profile = WorkerProcessProfile::new(
                PathBuf::from(PROBE_SHELL),
                vec![OsString::from(PROBE_SHELL_COMMAND_ARGUMENT), OsString::from(PROBE_COMMAND)],
                Vec::new(),
            )
            .map_err(|_| {
                probe_refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)
            })?;
            let task = GuestTask::new(WorkerProcessLaunch {
                profile: Arc::new(profile),
                input: None,
                limits: WorkerProcessLimits {
                    max_runtime: PROBE_TIMEOUT,
                    termination_grace: PROBE_STOP_GRACE,
                    drain_deadline: PROBE_STOP_GRACE,
                    output_updates: PROBE_OUTPUT_UPDATES,
                },
            })
            .map_err(|_| {
                probe_refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)
            })?;
            let deadline = Instant::now() + PROBE_TIMEOUT;
            let exit = probe_linux_guest_task(&handle, &session, &task, deadline)?;
            Ok(LinuxProbeReport { app_profile, vm_profile, virtio_profile, exit })
        })();
        let stopped = handle.stop(PROBE_STOP_GRACE);
        match (result, stopped) {
            (_, Err(error)) => Err(error),
            (Err(error), Ok(_)) => Err(error),
            (Ok(report), Ok(_)) => Ok(report),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn scratch_device(&self) -> Result<u64> {
        self.scratch_root.device()
    }

    pub fn preview_launcher(&self) -> MicroVmPreviewLauncher {
        MicroVmPreviewLauncher::new(
            self.architecture,
            &self.manifest_digest,
            self.artifacts.clone(),
            self.scratch_root.clone(),
        )
    }

    pub fn replaceable_preview_launcher(mut self) -> MicroVmPreviewLauncher {
        self.artifacts.release_base_view_lease();
        let app_data_dir = self.app_data_dir.clone();
        self.preview_launcher().with_base_view_lease_loader(Arc::new(move || {
            let cache = store::guest_layer_cache::GuestLayerCache::new(&app_data_dir)?;
            let lease: Arc<dyn std::any::Any + Send + Sync> = Arc::new(cache.lease_base_view()?);
            Ok(lease)
        }))
    }

    pub fn worker_backend(&self) -> Result<Arc<dyn ContainedWorkerBackend>> {
        Ok(Arc::new(MicroVmWorkerBackend::new(
            self.architecture,
            self.manifest_digest.clone(),
            self.artifacts.clone(),
            self.scratch_root.clone(),
            self.limits,
        )?))
    }

    pub fn locate(resource_dir: &Path, app_data_dir: &Path) -> Result<Self> {
        let limits = configured_resource_limits()?;
        Self::locate_with_limits(resource_dir, app_data_dir, limits)
    }

    pub fn locate_for_user_layer_build(resource_dir: &Path, app_data_dir: &Path) -> Result<Self> {
        let limits = configured_resource_limits()?;
        #[cfg(target_os = "macos")]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                None,
                false,
                verify_external_scratch,
                |artifacts| artifacts,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                None,
                false,
                |_, _| Ok(()),
                |artifacts| artifacts,
            )
        }
    }

    pub fn limits(&self) -> ResourceLimits {
        self.limits
    }

    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }

    pub fn locate_with_limits(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
    ) -> Result<Self> {
        #[cfg(target_os = "macos")]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                None,
                true,
                verify_external_scratch,
                |artifacts| artifacts,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                None,
                true,
                |_, _| Ok(()),
                |artifacts| artifacts,
            )
        }
    }

    #[cfg(feature = "test-support")]
    pub fn locate_with_trusted_manifest_for_test(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
        trusted_manifest_digest: &str,
    ) -> Result<Self> {
        #[cfg(target_os = "macos")]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                Some(trusted_manifest_digest),
                true,
                verify_external_scratch,
                |artifacts| artifacts,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                Some(trusted_manifest_digest),
                true,
                |_, _| Ok(()),
                |artifacts| artifacts,
            )
        }
    }

    #[cfg(all(target_os = "linux", feature = "test-support"))]
    pub fn locate_with_trusted_sidecar_owner_for_test(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
        trusted_manifest_digest: &str,
        owner_policy: SidecarOwnerPolicy,
    ) -> Result<Self> {
        Self::locate_with_verifier(
            resource_dir,
            app_data_dir,
            limits,
            Some(trusted_manifest_digest),
            true,
            |_, _| Ok(()),
            |artifacts| artifacts.with_trusted_sidecar_owner_for_test(owner_policy),
        )
    }

    fn locate_with_verifier<F, G>(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
        trusted_manifest_digest: Option<&str>,
        include_user_layer: bool,
        verify_scratch: F,
        configure_artifacts: G,
    ) -> Result<Self>
    where
        F: FnOnce(&Path, &ScratchRoot) -> Result<()>,
        G: FnOnce(SessionArtifacts) -> SessionArtifacts,
    {
        if !resource_dir.is_absolute() || !app_data_dir.is_absolute() {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        let cache = store::guest_layer_cache::GuestLayerCache::new(app_data_dir)?;
        let base_view_lease = Arc::new(cache.lease_base_view()?);
        let guest_dir = app_data_dir.join(GUEST_DIRECTORY);
        let manifest_path = guest_dir.join(MANIFEST_FILE);
        let bytes = read_manifest(&manifest_path, trusted_manifest_digest)?;
        let manifest = decode_guest_manifest(&bytes).map_err(artifact_error)?;
        let architecture = match manifest.arch() {
            "aarch64-linux" => GuestArchitecture::Aarch64,
            "x86_64-linux" => GuestArchitecture::X86_64,
            _ => return Err(artifact_error(MicroVmRefusal::WrongArchitecture)),
        };
        if architecture != host_architecture()? {
            return Err(artifact_error(MicroVmRefusal::WrongArchitecture));
        }
        let kernel_digest = manifest.kernel_digest();
        let base_digest = manifest.rootfs_digest();
        let manifest_digest = format!("{:x}", Sha256::digest(&bytes));
        #[cfg(target_os = "linux")]
        let sidecar = {
            let directory = resource_dir.join(SIDECAR_DIRECTORY);
            let bytes = read_artifact(&directory.join(MANIFEST_FILE), MAX_MANIFEST_BYTES)
                .map_err(|_| artifact_error(MicroVmRefusal::MissingSidecar))?;
            Some((directory, format!("{:x}", Sha256::digest(bytes))))
        };
        #[cfg(not(target_os = "linux"))]
        let sidecar = None;
        let runtime_directory = secure_directory(app_data_dir.join(RUNTIME_DIRECTORY))?;
        let kernel = guest_dir.join(KERNEL_FILE);
        let _kernel = File::from(
            open(&kernel, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
                .map_err(artifact_open_error)?,
        );
        let base_disk = guest_dir.join(BASE_DISK_FILE);
        if verify_disk(&base_disk, base_digest, manifest.rootfs_shipped_bytes(), false)?
            != manifest.rootfs_shipped_bytes()
        {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        let mut layers = Vec::new();
        for name in ["codex", "claude-code", "rust-toolchain"] {
            let layer = manifest
                .layers()
                .iter()
                .find(|entry| entry.name() == name)
                .ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
            if let Some(path) = cache.verified_layer(name, layer.sha256(), layer.shipped_bytes())? {
                let lease = cache.lease_object(layer.sha256())?;
                layers.push(
                    GuestLayerDisk::new(
                        name.to_owned(),
                        path,
                        layer.sha256_bytes().map_err(artifact_error)?,
                        layer.shipped_bytes(),
                    )
                    .with_lease(Arc::new(lease)),
                );
            }
        }
        let user_layer = if include_user_layer {
            match crate::user_layers::verified_attachment(
                app_data_dir,
                manifest.nixpkgs_revision().map_err(artifact_error)?,
            )? {
                Some((user, attachment)) => {
                    layers.push(user);
                    Some(attachment)
                }
                None => None,
            }
        } else {
            None
        };
        let artifacts = configure_artifacts(SessionArtifacts::new(
            SessionArtifactFiles {
                manifest: manifest_path,
                manifest_bytes: bytes.len() as u64,
                kernel,
                kernel_sha256: kernel_digest,
                kernel_bytes: manifest.kernel_bytes(),
                base_disk,
                base_disk_sha256: base_digest,
                base_disk_bytes: manifest.rootfs_shipped_bytes(),
            },
            sidecar,
            runtime_directory,
        )?)
        .with_layers(layers)
        .with_user_layer(user_layer)
        .with_base_view_lease(base_view_lease);
        artifacts.verify(architecture, &manifest_digest)?;
        let scratch_root = open_scratch_root(app_data_dir)?;
        verify_scratch(app_data_dir, &scratch_root)?;
        Ok(Self {
            architecture,
            manifest_digest,
            artifacts,
            scratch_root,
            limits,
            app_data_dir: app_data_dir.to_path_buf(),
        })
    }

    pub fn replaceable_runner(
        mut self,
        store: Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
        scheduler: crate::jobs::GitScheduler,
        fetcher: Arc<dyn GuestLayerFetch<GuestLayerStaging>>,
    ) -> Result<MicroVmRunner> {
        self.artifacts.release_base_view_lease();
        let app_data_dir = self.app_data_dir.clone();
        let runner = self.runner(store, gateway, scheduler, fetcher)?;
        Ok(runner.with_base_view_lease_loader(Arc::new(move || {
            let cache = store::guest_layer_cache::GuestLayerCache::new(&app_data_dir)?;
            let lease: Arc<dyn std::any::Any + Send + Sync> = Arc::new(cache.lease_base_view()?);
            Ok(lease)
        })))
    }

    pub fn runner(
        self,
        store: Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
        scheduler: crate::jobs::GitScheduler,
        fetcher: Arc<dyn GuestLayerFetch<GuestLayerStaging>>,
    ) -> Result<MicroVmRunner> {
        let services = SessionServices::new(
            Arc::new(NativeSessionBackend),
            Arc::new(SqlSessionRecords::new(store)),
            gateway,
            Arc::new(NativeGuestTransport::new()),
            Arc::new(SystemSessionClock),
        )
        .with_transport_factory(Arc::new(|| -> Arc<dyn GuestTransport> {
            Arc::new(NativeGuestTransport::new())
        }));
        let app_data_dir = self.app_data_dir.clone();
        let runner = MicroVmRunner::new(
            self.architecture,
            self.manifest_digest,
            self.artifacts,
            self.scratch_root,
            self.limits,
            EGRESS_REVISION,
            services,
        )?;
        Ok(runner.with_layer_loader(Arc::new(move |name| {
            let root = app_data_dir.clone();
            let selector = name.to_owned();
            let scheduler = scheduler.clone();
            let fetcher = Arc::clone(&fetcher);
            Box::pin(async move {
                let name = if selector.starts_with("sha256:") {
                    crate::guest_layers::layer_name_for_digest(&root, &selector)?
                } else {
                    selector
                };
                let job = crate::jobs::named_job_for_scope(&format!("guest-layer-{name}"), &root)?;
                let fetch_root = root.clone();
                let fetch_name = name.clone();
                let fetcher = Arc::clone(&fetcher);
                scheduler
                    .run_background_async(job, move |context| async move {
                        context.report(0, Some(1))?;
                        let status =
                            crate::guest_layers::fetch(&fetch_root, &fetch_name, fetcher.as_ref())
                                .await?;
                        context.report(1, Some(1))?;
                        Ok(status)
                    })
                    .await?;
                crate::guest_layers::verified_layer_disk(&root, &name).await
            })
        })))
    }
}

fn builder_arguments(request: &UserLayerBuildRequest, revision: &str) -> Result<Vec<OsString>> {
    request.validate()?;
    let mut arguments = vec![
        OsString::from(BUILDER_NAME_FLAG),
        OsString::from(&request.name),
        OsString::from(BUILDER_REVISION_FLAG),
        OsString::from(revision),
    ];
    if request.packages.is_empty() {
        let reference = request
            .flake_ref
            .as_ref()
            .ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?;
        arguments.push(OsString::from(BUILDER_FLAKE_FLAG));
        arguments.push(OsString::from(reference));
    } else {
        arguments.push(OsString::from(BUILDER_PACKAGES_FLAG));
        arguments.push(OsString::from(request.packages.join(",")));
    }
    Ok(arguments)
}

fn builder_run_record(
    run_id: AgentRunId,
    checkout: &Path,
    worktree: &git_engine::AgentWorktreeIdentity,
    kind: RunKind,
    task_ref: String,
) -> Result<AgentRunRecord> {
    let now = builder_now()?;
    let checkout =
        checkout.to_str().ok_or_else(|| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    Ok(AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(run_id.to_hex())?,
            repository_id: worktree.repository_id.clone(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(BUILDER_FIRST_ATTEMPT),
            revision: BUILDER_FIRST_REVISION,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: now,
            updated_at_ms: now,
        },
        resume_session_id: None,
        source_worktree_path: Some(checkout.to_owned()),
        task_ref,
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    })
}

async fn advance_builder_run(
    store: &SqlStore,
    record: &mut AgentRunRecord,
    state: RunState,
    kind: RunStepKind,
    failure: Option<RunFailure>,
) -> Result<()> {
    let previous_revision = record.run.revision;
    let mut next = record.clone();
    next.run.revision = previous_revision
        .checked_add(1)
        .ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?;
    next.run.state = state;
    next.run.updated_at_ms = builder_now()?.max(next.run.updated_at_ms);
    next.run.failure = failure.clone();
    if previous_revision == BUILDER_FIRST_REVISION && state == RunState::Preparing {
        next.run.attempt = RunAttempt::new(BUILDER_ACTIVE_ATTEMPT);
    }
    if state == RunState::Running {
        next.run.actual_isolation = Some(IsolationClass::MicroVm);
    }
    if matches!(state, RunState::Completed | RunState::Failed) {
        next.run.disposition = WorktreeDisposition::CleanRemovable;
        next.ended_at_ms = Some(next.run.updated_at_ms);
    }
    let sequence = next
        .run
        .revision
        .checked_add(1)
        .ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?;
    let step = AgentRunStep {
        run_id: record.run.run_id,
        sequence,
        event_sequence: 0,
        attempt: next.run.attempt,
        revision: next.run.revision,
        run_state: state,
        kind,
        state: if failure.is_some() { RunStepState::Failed } else { RunStepState::Succeeded },
        started_at_ms: next.run.updated_at_ms,
        finished_at_ms: Some(next.run.updated_at_ms),
        failure,
    };
    store.transition_agent_run(record.run.run_id, previous_revision, next.clone(), step).await?;
    *record = next;
    Ok(())
}

fn builder_now() -> Result<i64> {
    crate::unix_millis::now()
        .map_err(|_| Error::Validation { reason: BUILDER_CLOCK_UNAVAILABLE.to_owned() })
}

#[cfg(target_os = "linux")]
pub fn probe_linux_guest_task(
    handle: &BackendHandle,
    session: &MicroVmSessionId,
    task: &GuestTask,
    deadline: Instant,
) -> Result<GuestExit> {
    let mut stream = connect_worker_stream(handle, session)?;
    write_request(&mut stream, task)?;
    let mut protocol = GuestTaskProtocol::new();
    protocol.acknowledge_until(&mut stream, deadline)?;
    loop {
        let (event, residue) = protocol.next(&mut stream, deadline)?;
        if residue {
            return Err(probe_refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        if let SessionEvent::Exited { outcome, .. } = event {
            if outcome != (GuestExit::Code { code: PROBE_SUCCESS_CODE }) {
                return Err(probe_refused(
                    MicroVmStage::Stream,
                    MicroVmRefusal::InvalidGuestProtocol,
                ));
            }
            return Ok(outcome);
        }
    }
}

#[cfg(target_os = "linux")]
fn probe_refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

#[cfg(target_os = "linux")]
fn probe_profile(pid: u32) -> Result<String> {
    fs::read_to_string(format!("/proc/{pid}/attr/current"))
        .map(|profile| profile.trim_end().to_owned())
        .map_err(|_| probe_refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))
}

#[cfg(target_os = "linux")]
fn probe_child_profile(identity: &serde_json::Value, name: &str) -> Result<String> {
    let pid = identity
        .get(name)
        .and_then(|child| child.get(PROBE_PID_KEY))
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| probe_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    probe_profile(pid)
}

fn verify_disk(
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
    read_only: bool,
) -> Result<u64> {
    let mut file = open_artifact(path, bytes)?;
    let metadata =
        file.metadata().map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if metadata.len() != bytes || (read_only && metadata.mode() & WRITABLE_MODE_BITS != 0) {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    let actual = read_bounded_sha256(&mut file, bytes, bytes)
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if actual.digest != expected {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(actual.bytes)
}

fn read_manifest(path: &Path, trusted_manifest_digest: Option<&str>) -> Result<Vec<u8>> {
    let (manifest_limit, trusted_manifest_digest, exact_manifest_bytes) =
        match trusted_manifest_digest {
            Some(digest) => (MAX_MANIFEST_BYTES, digest.to_owned(), false),
            None => {
                let pin = crate::guest_layers::pinned_artifact(host_architecture()?, "base")?;
                (pin.manifest_bytes(), pin.manifest_sha256().to_owned(), true)
            }
        };
    let bytes = read_artifact(path, MAX_MANIFEST_BYTES)?;
    if exact_manifest_bytes && bytes.len() as u64 != manifest_limit {
        return Err(artifact_error(MicroVmRefusal::MissingGuestImage));
    }
    let manifest_digest = format!("{:x}", Sha256::digest(&bytes));
    if trusted_manifest_digest.len() != SHA256_HEX_BYTES
        || !trusted_manifest_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    if manifest_digest != trusted_manifest_digest {
        return Err(artifact_error(if exact_manifest_bytes {
            MicroVmRefusal::MissingGuestImage
        } else {
            MicroVmRefusal::InvalidGuestDigest
        }));
    }
    Ok(bytes)
}

pub fn check_preview_image(app_data: &Path) -> Result<()> {
    let directory = app_data.join(GUEST_DIRECTORY);
    let bytes = read_manifest(&directory.join(MANIFEST_FILE), None)?;
    let manifest = decode_guest_manifest(&bytes).map_err(artifact_error)?;
    open_artifact(&directory.join(KERNEL_FILE), manifest.kernel_bytes())?;
    open_artifact(&directory.join(BASE_DISK_FILE), manifest.rootfs_shipped_bytes())?;
    Ok(())
}

fn open_artifact(path: &Path, max_bytes: u64) -> Result<File> {
    let file = File::from(
        open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(artifact_open_error)?,
    );
    let metadata =
        file.metadata().map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > max_bytes
        || metadata.nlink() != SINGLE_LINK
        || (metadata.uid() != 0 && metadata.uid() != rustix::process::geteuid().as_raw())
    {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(file)
}

fn read_artifact(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let file = open_artifact(path, max_bytes)?;
    let expected =
        file.metadata().map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?.len();
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if bytes.len() as u64 != expected {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(bytes)
}

fn secure_directory(path: PathBuf) -> Result<PathBuf> {
    if !path.exists() {
        fs::DirBuilder::new()
            .mode(SECURE_DIRECTORY_MODE)
            .create(&path)
            .map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    }
    let metadata =
        fs::symlink_metadata(&path).map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & UNTRUSTED_MODE_BITS != 0
    {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(path)
}

fn blank(raw: &std::ffi::OsStr) -> bool {
    raw.to_str().is_some_and(|text| text.trim().is_empty())
}

fn open_scratch_root(app_data_dir: &Path) -> Result<ScratchRoot> {
    let environment = std::env::var_os(SCRATCH_ROOT_ENVIRONMENT).filter(|raw| !blank(raw));
    #[cfg(target_os = "macos")]
    let configured = match environment {
        Some(raw) => Some(raw),
        None => {
            store::configured_microvm_scratch_root_in(app_data_dir)?.map(std::ffi::OsString::from)
        }
    };
    #[cfg(not(target_os = "macos"))]
    let configured = environment;
    let Some(raw) = configured else {
        #[cfg(target_os = "macos")]
        return Err(artifact_error(MicroVmRefusal::ScratchRootMissing));
        #[cfg(not(target_os = "macos"))]
        return ScratchRoot::new(secure_directory(app_data_dir.join(SCRATCH_DIRECTORY))?);
    };
    if !raw.to_str().is_some_and(shared_types::durable::scratch_root_shape_valid) {
        return Err(artifact_error(MicroVmRefusal::ScratchRootInvalid));
    }
    ScratchRoot::new(PathBuf::from(raw)).map_err(scratch_root_invalid)
}

#[cfg(target_os = "macos")]
pub fn scratch_root_refusal(app_data_dir: &Path) -> Result<Option<MicroVmRefusal>> {
    let verified = check_scratch_root(app_data_dir);
    match verified {
        Ok(_) => Ok(None),
        Err(Error::MicroVmRefused {
            reason:
                reason @ (MicroVmRefusal::ScratchRootMissing | MicroVmRefusal::ScratchRootInvalid),
            ..
        }) => Ok(Some(reason)),
        Err(error) => Err(error),
    }
}

pub fn check_scratch_root(app_data_dir: &Path) -> Result<()> {
    let _root = open_scratch_root(app_data_dir)?;
    #[cfg(target_os = "macos")]
    verify_external_scratch(app_data_dir, &_root)?;
    Ok(())
}

pub fn check_preview_sidecars(resource_dir: Option<&Path>) -> Result<()> {
    let _directory = resource_dir.ok_or_else(|| artifact_error(MicroVmRefusal::MissingSidecar))?;
    #[cfg(target_os = "linux")]
    LinuxSidecars::resolve(&_directory.join(SIDECAR_DIRECTORY), host_architecture()?)?;
    Ok(())
}

fn scratch_root_invalid(error: Error) -> Error {
    match error {
        Error::MicroVmRefused {
            reason:
                MicroVmRefusal::UnsafeWorktree
                | MicroVmRefusal::InvalidPropertyList
                | MicroVmRefusal::MissingPropertyListKey,
            ..
        } => artifact_error(MicroVmRefusal::ScratchRootInvalid),
        other => other,
    }
}

#[cfg(target_os = "macos")]
fn verify_external_scratch(app_data_dir: &Path, root: &ScratchRoot) -> Result<()> {
    let app_device = fs::metadata(app_data_dir)
        .map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?
        .dev();
    let scratch_device = root.device()?;
    if scratch_device == app_device {
        return Err(artifact_error(MicroVmRefusal::ScratchRootInvalid));
    }
    let mounted_device = root.mounted_device()?;
    if !valid_disk_device(&mounted_device) {
        return Err(artifact_error(MicroVmRefusal::ScratchRootInvalid));
    }
    let info_args = [DISKUTIL_INFO_ARGS[0], DISKUTIL_INFO_ARGS[1], mounted_device.as_str()];
    let info = run_diskutil(&info_args)?;
    let internal: bool = disk_property(&info, DISK_INTERNAL_KEY).map_err(scratch_root_invalid)?;
    let device: String = disk_property(&info, DISK_DEVICE_KEY).map_err(scratch_root_invalid)?;
    let physical = run_diskutil(&DISKUTIL_EXTERNAL_PHYSICAL_ARGS)?;
    let physical_devices: Vec<String> =
        disk_property(&physical, DISK_LIST_KEY).map_err(scratch_root_invalid)?;
    let mounted_identifier = mounted_device
        .strip_prefix(DISK_DEVICE_DIRECTORY_PREFIX)
        .ok_or_else(|| artifact_error(MicroVmRefusal::ScratchRootInvalid))?;
    let stores = if physical_devices.iter().any(|device| device == mounted_identifier) {
        Vec::new()
    } else {
        let apfs = run_diskutil(&DISKUTIL_APFS_LIST_ARGS)?;
        apfs_physical_stores(&apfs, mounted_identifier).map_err(scratch_root_invalid)?
    };
    verify_external_scratch_device(
        app_device,
        scratch_device,
        &mounted_device,
        &device,
        internal,
        &physical_devices,
        &stores,
    )
    .map_err(scratch_root_invalid)
}

#[cfg(target_os = "macos")]
fn run_diskutil(args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new(DISKUTIL_PATH)
        .args(args)
        .output()
        .map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    if !output.status.success() {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(output.stdout)
}

#[cfg(target_os = "macos")]
fn apfs_physical_stores(plist: &[u8], mounted_identifier: &str) -> Result<Vec<String>> {
    let containers: Vec<ApfsContainer> = disk_property(plist, APFS_CONTAINERS_KEY)?;
    let mut matches = containers.into_iter().filter(|container| {
        container.volumes.iter().any(|volume| volume.identifier == mounted_identifier)
    });
    let container = matches.next().ok_or_else(|| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    if matches.next().is_some() {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(container.physical_stores.into_iter().map(|store| store.identifier).collect())
}

#[cfg(target_os = "macos")]
pub fn verify_external_scratch_device(
    app_device: u64,
    scratch_device: u64,
    mounted_device: &str,
    reported_device: &str,
    internal: bool,
    physical_devices: &[String],
    apfs_stores: &[String],
) -> Result<()> {
    let identifier = mounted_device.strip_prefix(DISK_DEVICE_DIRECTORY_PREFIX);
    if scratch_device == app_device
        || !valid_disk_device(mounted_device)
        || mounted_device != reported_device
        || internal
        || !identifier.is_some_and(|identifier| {
            physical_devices.iter().any(|device| device == identifier)
                || (!apfs_stores.is_empty()
                    && apfs_stores.iter().all(|store| {
                        valid_disk_device(&format!("{DISK_DEVICE_DIRECTORY_PREFIX}{store}"))
                            && physical_devices.iter().any(|device| device == store)
                    }))
        })
    {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn valid_disk_device(device: &str) -> bool {
    let Some(suffix) = device.strip_prefix(DISK_DEVICE_PREFIX) else {
        return false;
    };
    let mut sections = suffix.split('s');
    sections.next().is_some_and(|section| {
        !section.is_empty() && section.bytes().all(|byte| byte.is_ascii_digit())
    }) && sections
        .all(|section| !section.is_empty() && section.bytes().all(|byte| byte.is_ascii_digit()))
}

pub fn disk_property<T: serde::de::DeserializeOwned>(document: &[u8], key: &str) -> Result<T> {
    let plist = plist::Value::from_reader(std::io::Cursor::new(document))
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidPropertyList))?;
    let dictionary =
        plist.as_dictionary().ok_or_else(|| artifact_error(MicroVmRefusal::InvalidPropertyList))?;
    let value = dictionary
        .get(key)
        .ok_or_else(|| artifact_error(MicroVmRefusal::MissingPropertyListKey))?;
    plist::from_value(value).map_err(|_| artifact_error(MicroVmRefusal::InvalidPropertyList))
}

fn host_architecture() -> Result<GuestArchitecture> {
    shared_types::microvm::host_guest_architecture()
        .ok_or_else(|| artifact_error(MicroVmRefusal::WrongArchitecture))
}

fn artifact_open_error(error: rustix::io::Errno) -> Error {
    if error == rustix::io::Errno::NOENT {
        artifact_error(MicroVmRefusal::GuestLayerUnavailable)
    } else {
        artifact_error(MicroVmRefusal::InvalidGuestDigest)
    }
}

fn artifact_error(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

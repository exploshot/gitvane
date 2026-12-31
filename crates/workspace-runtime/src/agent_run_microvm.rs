use crate::agent_runs::bounded_cli_stderr_tail;
use crate::lease_gate::LeaseMutationAdmission;
use crate::repository_leases::RepositoryLocalLeasePermit;
use crate::repository_scope::{GrantSource, RepositoryScope, repository_identity_from_directory};
use agents::ContainedWorkerBackend;
use agents::microvm::backend::{AccountDisks, GuestLayerDisk};
use agents::microvm::overlay::ScratchRoot;
use agents::microvm::preview::{GuestOutput, MicroVmPreviewLauncher};
use agents::microvm::session::{
    GuestTransport, MicroVmRunner, MicroVmSession, MicroVmWorkerBackend, NativeGuestTransport,
    NativeSessionBackend, ResourceLimits, SessionArtifactFiles, SessionArtifacts, SessionCapacity,
    SessionGateway, SessionServices, SessionSpec, SqlSessionRecords, SystemSessionClock,
    refused_connection,
};
use agents::{
    GuestTask, LeaseService, RepositoryLeaseFence, SystemLeaseClock, WorkerProcessLaunch,
    WorkerProcessLimits, WorkerProcessProfile,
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
use shared_types::text_safety::bounded_line;
use shared_types::user_guest_layer::UserLayerBuildRequest;
use shared_types::user_guest_layer::UserLayerBuildStage;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use store::guest_layer_cache::GuestLayerStaging;
use store::{AgentRunRecord, SqlStore};

const GUEST_DIRECTORY: &str = "guest-image";
#[cfg(target_os = "linux")]
const SIDECAR_DIRECTORY: &str = "sidecars";
const MANIFEST_FILE: &str = "manifest.json";
const KERNEL_FILE: &str = "kernel";
const BASE_DISK_FILE: &str = "rootfs.squashfs";
const SCRATCH_DIRECTORY: &str = "microvm-scratch";
#[cfg(target_os = "macos")]
const BACKUP_EXCLUSION_ATTRIBUTE: &str = "com.apple.metadata:com_apple_backup_excludeItem";
#[cfg(target_os = "macos")]
const BACKUP_EXCLUSION_VALUE: &[u8] = b"bplist00_\x10\x11com.apple.backupd\x08\0\0\0\0\0\0\x01\x01\
\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x1c";
const SCRATCH_ROOT_ENVIRONMENT: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
const RUNTIME_DIRECTORY: &str = "microvm-runtime";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const WRITABLE_MODE_BITS: u32 = 0o222;
const SECURE_DIRECTORY_MODE: u32 = 0o700;
const UNTRUSTED_MODE_BITS: u32 = 0o077;
const OTHERS_WRITE_BITS: u32 = 0o022;
const SINGLE_LINK: u64 = 1;
const SHA256_BYTES: usize = 32;
const SHA256_HEX_BYTES: usize = SHA256_BYTES * 2;
const EGRESS_REVISION: u64 = 1;
const SERVICE_RUN_LEASES: usize = 1;
const SERVICE_LEASE_OWNER: &str = "service";
const SERVICE_LEASE_TASK: &str = "service-run";
const DEFAULT_VCPUS: u8 = 2;
const DEFAULT_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
const DEFAULT_SCRATCH_BYTES: u64 = 1024 * 1024 * 1024;
const DEFAULT_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_RUNTIME: Duration = Duration::from_secs(3600);
const BUILDER_FENCE: u64 = 1;
const BUILDER_STOP_GRACE: Duration = Duration::from_secs(5);
const BUILDER_OUTPUT_UPDATES: usize = 256;
pub const LAYER_BUILD_DIRECTORY: &str = "layer-builds";
const BUILDER_CHECK_INTERVAL: Duration = Duration::from_millis(500);
const BUILDER_FOLDER_ENTRY_LIMIT: usize = 100_000;
const BUILDER_MANIFEST_ROOM_BYTES: u64 = 64 * 1024 * 1024;
const BUILDER_PROGRAM: &str = "/bin/gitvane-layer-build";
const BUILDER_NAME_FLAG: &str = "--name";
const BUILDER_REVISION_FLAG: &str = "--nixpkgs-revision";
const BUILDER_PACKAGES_FLAG: &str = "--packages";
const BUILDER_FLAKE_FLAG: &str = "--flake-ref";
const BUILDER_LAYER_FILE: &str = "layer.squashfs";
const BUILDER_MANIFEST_FILE: &str = "manifest.json";
const BUILDER_SUCCESS_CODE: i32 = 0;
const BUILDER_TAIL_LINES: usize = 8;
const BUILDER_TAIL_LINE_CHARACTERS: usize = 300;
const BUILDER_TAIL_SEPARATOR: &str = " / ";
const BUILDER_TASK_REF_PREFIX: &str = "user-layer:";
const ACCOUNT_TASK_REF_PREFIX: &str = "account-sign-in:";
const BUILDER_FIRST_ATTEMPT: u64 = 0;
const BUILDER_ACTIVE_ATTEMPT: u64 = 1;
const BUILDER_FIRST_REVISION: u64 = 0;
const BUILDER_CLOCK_UNAVAILABLE: &str = "builder clock unavailable";
const BUILDER_STARTING_UNITS: u64 = 1;
const BUILDER_BUILDING_UNITS: u64 = 2;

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

pub struct LayerBuild {
    pub task_ref: String,
    pub arguments: Vec<OsString>,
    pub builder: GuestLayerDisk,
    pub data_disk: Option<AccountDisks>,
    pub progress: LayerBuildProgress,
    pub stopped: LayerBuildStopped,
    pub output_limit: u64,
    pub output: LayerBuildOutput,
}

pub type LayerBuildOutput = Arc<dyn Fn(&[u8]) + Send + Sync>;

pub type LayerBuildStopped = Arc<dyn Fn() -> bool + Send + Sync>;

pub type LayerBuildProgress = Arc<dyn Fn(UserLayerBuildStage) -> Result<()> + Send + Sync>;

struct BuilderSessionRun<'a> {
    arguments: Vec<OsString>,
    record: &'a mut AgentRunRecord,
    store: &'a SqlStore,
    max_runtime: Duration,
    progress: LayerBuildProgress,
    watch: BuilderWatch,
    output: LayerBuildOutput,
}

pub struct BuilderWatch {
    pub folder: PathBuf,
    pub limit: u64,
    pub stopped: LayerBuildStopped,
}

impl BuilderWatch {
    pub fn check(&self) -> Result<()> {
        if (self.stopped)() {
            return Err(Error::PreviewStartStopped);
        }
        if folder_bytes(&self.folder)? > self.limit {
            return Err(artifact_error(MicroVmRefusal::DiskLimit));
        }
        Ok(())
    }
}

fn folder_bytes(root: &Path) -> Result<u64> {
    let unreadable = |_: std::io::Error| artifact_error(MicroVmRefusal::UnsafeWorktree);
    let mut pending = vec![root.to_path_buf()];
    let mut bytes = 0_u64;
    let mut entries = 0_usize;
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            entries += 1;
            if entries > BUILDER_FOLDER_ENTRY_LIMIT {
                return Err(artifact_error(MicroVmRefusal::DiskLimit));
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(unreadable(error)),
            };
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok(bytes)
}

pub fn builder_output_tail(output: &[u8]) -> Result<String> {
    let Some(tail) = bounded_cli_stderr_tail(output)? else {
        return Ok(String::new());
    };
    let mut lines: Vec<String> = tail
        .as_str()
        .lines()
        .rev()
        .map(|line| bounded_line(line, BUILDER_TAIL_LINE_CHARACTERS))
        .filter(|line| !line.is_empty())
        .take(BUILDER_TAIL_LINES)
        .collect();
    lines.reverse();
    Ok(lines.join(BUILDER_TAIL_SEPARATOR))
}

pub struct ServiceRun {
    lease: RepositoryLocalLeasePermit,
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
    _lease: RepositoryLocalLeasePermit,
    _root: Arc<tempfile::TempDir>,
}

impl AccountSession {
    pub async fn finish(mut self, succeeded: bool) -> Result<()> {
        let stopped = self.session.stop(BUILDER_STOP_GRACE).await;
        let ended = succeeded && stopped.is_ok();
        let settled = finish_service_run(self.store.as_ref(), &mut self.record, ended).await;
        keep_first(stopped, settled).map(drop)
    }
}

pub fn keep_first<T>(first: Result<T>, second: Result<()>) -> Result<T> {
    match (first, second) {
        (Err(first), Err(second)) => {
            tracing::warn!(%second, "a later step failed too; the first reason is reported");
            Err(first)
        }
        (Err(first), Ok(())) => Err(first),
        (Ok(_), Err(second)) => Err(second),
        (Ok(value), Ok(())) => Ok(value),
    }
}

pub struct BuiltUserLayerOutput {
    _lease: RepositoryLocalLeasePermit,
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
        disks: AccountDisks,
        run_name: String,
    ) -> Result<AccountSession> {
        let task_ref = format!("{ACCOUNT_TASK_REF_PREFIX}{}", account.as_str());
        let ServiceRun { root, checkout, worktree, mut record, lease: run_lease } =
            prepare_service_run(
                &self.app_data_dir,
                store.as_ref(),
                RunKind::AccountSignIn,
                task_ref,
                Some(run_name),
            )
            .await?;
        let lease = Arc::clone(&root);
        let started = async {
            let (spec, services) = self.service_session(
                &store,
                gateway,
                record.run.run_id,
                (checkout, worktree),
                |artifacts| {
                    artifacts.with_account_disks(launcher, disks).with_artifact_lease(lease)
                },
            )?;
            MicroVmSession::start(spec.with_egress_account_id(Some(account)), services).await
        }
        .await;
        let (session, events) = match started {
            Ok(started) => started,
            Err(error) => {
                let settled = finish_service_run(store.as_ref(), &mut record, false).await;
                return keep_first(Err(error), settled);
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
        let opened =
            AccountSession { session, events, store, record, _lease: run_lease, _root: root };
        match running {
            Ok(()) => Ok(opened),
            Err(error) => {
                let closed = opened.finish(false).await;
                keep_first(Err(error), closed)
            }
        }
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
        let name = request.name.clone();
        let progress: LayerBuildProgress = Arc::new(move |stage| {
            let units = match stage {
                UserLayerBuildStage::Starting => BUILDER_STARTING_UNITS,
                _ => BUILDER_BUILDING_UNITS,
            };
            crate::user_layers::publish_progress(&publish, &name, stage, units)
        });
        let build = LayerBuild {
            task_ref: format!("{BUILDER_TASK_REF_PREFIX}{}", request.name),
            arguments: builder_arguments(request, revision)?,
            builder,
            data_disk: None,
            progress,
            output: Arc::new(|_| {}),
            stopped: Arc::new(|| false),
            output_limit: crate::user_layers::MAX_USER_DISK_BYTES
                .saturating_add(BUILDER_MANIFEST_ROOM_BYTES),
        };
        self.run_layer_builder(store, gateway, build, |_| std::future::ready(Ok(()))).await
    }

    pub async fn run_layer_builder<F: Future<Output = Result<()>> + Send>(
        self,
        store: Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
        build: LayerBuild,
        prepare: impl FnOnce(PathBuf) -> F + Send,
    ) -> Result<BuiltUserLayerOutput> {
        let LayerBuild {
            task_ref,
            arguments,
            builder,
            data_disk,
            progress,
            stopped,
            output_limit,
            output,
        } = build;
        let builds = secure_directory(self.app_data_dir.join(LAYER_BUILD_DIRECTORY))?;
        let ServiceRun { root, checkout, worktree, mut record, lease: run_lease } =
            prepare_service_run(&builds, store.as_ref(), RunKind::UserLayerBuild, task_ref, None)
                .await?;
        let layer = worktree.canonical_path.join(BUILDER_LAYER_FILE);
        let manifest = worktree.canonical_path.join(BUILDER_MANIFEST_FILE);
        let max_runtime = self.limits.runtime();
        let lease = Arc::clone(&root);
        let result = async {
            prepare(worktree.canonical_path.clone()).await?;
            let folder = worktree.canonical_path.clone();
            let limit = folder_bytes(&folder)?.saturating_add(output_limit);
            let watch = BuilderWatch { folder, limit, stopped };
            watch.check()?;
            let (spec, services) = self.service_session(
                &store,
                gateway,
                record.run.run_id,
                (checkout, worktree),
                |artifacts| {
                    let artifacts = artifacts.with_layers(vec![builder]).with_artifact_lease(lease);
                    match data_disk {
                        Some(disk) => artifacts.with_data_disk(disk),
                        None => artifacts,
                    }
                },
            )?;
            Self::run_builder_session(
                spec,
                services,
                BuilderSessionRun {
                    arguments,
                    record: &mut record,
                    store: store.as_ref(),
                    max_runtime,
                    progress,
                    watch,
                    output,
                },
            )
            .await
        }
        .await;
        if let Err(error) = result {
            let failure = RunFailure::Validation { reason: error.to_string() };
            advance_builder_run(
                store.as_ref(),
                &mut record,
                RunState::Failed,
                RunStepKind::GuestExit,
                Some(failure),
            )
            .await?;
            return Err(error);
        }
        Ok(BuiltUserLayerOutput { _lease: run_lease, _root: root, layer, manifest, store, record })
    }

    async fn run_builder_session(
        spec: SessionSpec,
        services: SessionServices,
        run: BuilderSessionRun<'_>,
    ) -> Result<()> {
        let BuilderSessionRun { arguments, record, store, max_runtime, progress, watch, output } =
            run;
        let profile =
            WorkerProcessProfile::new(PathBuf::from(BUILDER_PROGRAM), arguments, Vec::new())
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
        progress(UserLayerBuildStage::Starting)?;
        let (session, mut events) = MicroVmSession::start(spec, services).await?;
        if let Err(error) =
            advance_builder_run(store, record, RunState::Running, RunStepKind::RunnerStart, None)
                .await
        {
            session.stop(BUILDER_STOP_GRACE).await?;
            return Err(error);
        }
        let result = async {
            progress(UserLayerBuildStage::Building)?;
            let run = session.run_guest_task(&task);
            tokio::pin!(run);
            let mut events_open = true;
            let mut guest = GuestOutput::default();
            let mut checks = tokio::time::interval(BUILDER_CHECK_INTERVAL);
            loop {
                tokio::select! {
                    result = &mut run => break result,
                    _ = checks.tick() => {
                        if let Err(error) = watch.check() {
                            break Err(error);
                        }
                    }
                    event = events.recv(), if events_open => match event {
                        Some(
                            SessionEvent::Stdout { bytes, .. }
                            | SessionEvent::Stderr { bytes, .. },
                        ) => {
                            output(&guest.marked(bytes.as_slice()));
                            progress(UserLayerBuildStage::Building)?;
                        }
                        Some(SessionEvent::EgressDenied { host, reason, .. }) => {
                            output(refused_connection(host.as_str(), reason).as_bytes());
                        }
                        Some(_) => {}
                        None => events_open = false,
                    },
                }
            }
        }
        .await;
        let stopped = session.stop(BUILDER_STOP_GRACE).await;
        let result = match (result, stopped) {
            (_, Err(error)) => return Err(error),
            (Err(error), Ok(_)) => return Err(error),
            (Ok(result), Ok(_)) => result,
        };
        if result.exit_code != BUILDER_SUCCESS_CODE {
            let said = if result.stderr.is_empty() { &result.stdout } else { &result.stderr };
            return Err(Error::GuestLayerBuildFailed {
                exit_code: result.exit_code,
                output: builder_output_tail(said)?,
            });
        }
        Ok(())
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
        Self::locate_layers(resource_dir, app_data_dir, limits, false)
    }

    pub fn limits(&self) -> ResourceLimits {
        self.limits
    }

    pub fn with_capacity(mut self, memory_bytes: u64, scratch_bytes: u64) -> Result<Self> {
        self.limits = self.limits.with_capacity(memory_bytes, scratch_bytes)?;
        Ok(self)
    }

    pub fn with_vcpus(mut self, vcpus: u8) -> Result<Self> {
        self.limits = self.limits.with_vcpus(vcpus)?;
        Ok(self)
    }

    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }

    pub fn locate_with_limits(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
    ) -> Result<Self> {
        Self::locate_layers(resource_dir, app_data_dir, limits, true)
    }

    fn locate_layers(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
        include_user_layer: bool,
    ) -> Result<Self> {
        if !resource_dir.is_absolute() || !app_data_dir.is_absolute() {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        let cache = store::guest_layer_cache::GuestLayerCache::new(app_data_dir)?;
        let base_view_lease = Arc::new(cache.lease_base_view()?);
        let guest_dir = app_data_dir.join(GUEST_DIRECTORY);
        let manifest_path = guest_dir.join(MANIFEST_FILE);
        let bytes = read_manifest(&manifest_path)?;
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
                let disk = GuestLayerDisk::new(
                    name.to_owned(),
                    path,
                    layer.sha256_bytes().map_err(artifact_error)?,
                    layer.shipped_bytes(),
                )
                .with_lease(Arc::new(lease));
                layers.extend(crate::guest_layers::with_host_program(app_data_dir, layer, disk)?);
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
        let artifacts = SessionArtifacts::new(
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
        )?
        .with_layers(layers)
        .with_user_layer(user_layer)
        .with_base_view_lease(base_view_lease);
        artifacts.verify(architecture, &manifest_digest)?;
        let scratch_root = open_scratch_root(app_data_dir)?;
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

pub async fn prepare_service_run(
    app_data_dir: &Path,
    store: &SqlStore,
    kind: RunKind,
    task_ref: String,
    display_name: Option<String>,
) -> Result<ServiceRun> {
    let root = Arc::new(
        tempfile::tempdir_in(app_data_dir)
            .map_err(|_| artifact_error(MicroVmRefusal::GuestLayerUnavailable))?,
    );
    let run_id = AgentRunId::generate()?;
    let worktree_id = WorktreeId::generate()?;
    let (checkout, worktree) =
        git_engine::create_private_builder_worktree(root.path(), run_id, worktree_id)?;
    let checkout_path =
        checkout.to_str().ok_or_else(|| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    let run_folder = git_engine::agent_worktree_path(checkout_path, run_id)?;
    let lease = hold_service_run_lease(&checkout, &run_folder)?;
    let mut record = builder_run_record(run_id, &checkout, &worktree, kind, task_ref)?;
    record.run.display_name = display_name;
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
    advance_builder_run(store, &mut record, RunState::Preparing, RunStepKind::WorktreeCreate, None)
        .await?;
    Ok(ServiceRun { root, checkout, worktree, record, lease })
}

fn hold_service_run_lease(
    checkout: &Path,
    run_folder: &Path,
) -> Result<RepositoryLocalLeasePermit> {
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(checkout)?;
    scope.grant_repository_identity(identity, checkout, GrantSource::HostConfiguration)?;
    let admission = Arc::new(scope.admit(checkout)?);
    let leases = LeaseService::new(SERVICE_RUN_LEASES, Arc::new(SystemLeaseClock))
        .map_err(|_| Error::RepositoryLeaseStateUnavailable)?;
    LeaseMutationAdmission::new(scope, Arc::new(leases)).acquire_run_lease(
        admission,
        SERVICE_LEASE_OWNER,
        SERVICE_LEASE_TASK,
        run_folder,
    )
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

fn read_manifest(path: &Path) -> Result<Vec<u8>> {
    let pin = crate::guest_layers::pinned_artifact(host_architecture()?, "base")?;
    let manifest_limit = pin.manifest_bytes();
    let trusted_manifest_digest = pin.manifest_sha256().to_owned();
    let bytes = read_artifact(path, MAX_MANIFEST_BYTES)?;
    if bytes.len() as u64 != manifest_limit {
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
        return Err(artifact_error(MicroVmRefusal::MissingGuestImage));
    }
    Ok(bytes)
}

pub fn check_preview_image(app_data: &Path) -> Result<()> {
    let directory = app_data.join(GUEST_DIRECTORY);
    let bytes = read_manifest(&directory.join(MANIFEST_FILE))?;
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
    let invalid = || artifact_error(MicroVmRefusal::ScratchRootInvalid);
    let environment = std::env::var_os(SCRATCH_ROOT_ENVIRONMENT).filter(|raw| !blank(raw));
    let configured = match environment {
        Some(raw) => Some(raw),
        None => {
            store::configured_microvm_scratch_root_in(app_data_dir)?.map(std::ffi::OsString::from)
        }
    };
    let parent = match configured {
        Some(raw) => chosen_folder(&raw).ok_or_else(invalid)?,
        None => app_data_dir.canonicalize().map_err(|_| invalid())?,
    };
    let path = secure_directory(parent.join(SCRATCH_DIRECTORY)).map_err(|_| invalid())?;
    #[cfg(target_os = "macos")]
    rustix::fs::setxattr(
        &path,
        BACKUP_EXCLUSION_ATTRIBUTE,
        BACKUP_EXCLUSION_VALUE,
        rustix::fs::XattrFlags::empty(),
    )
    .map_err(|_| invalid())?;
    ScratchRoot::new(path).map_err(|_| invalid())
}

fn chosen_folder(raw: &std::ffi::OsStr) -> Option<PathBuf> {
    let path = raw.to_str().filter(|text| shared_types::durable::scratch_root_shape_valid(text))?;
    let metadata = fs::symlink_metadata(path).ok()?;
    (metadata.is_dir()
        && metadata.uid() == rustix::process::geteuid().as_raw()
        && metadata.mode() & OTHERS_WRITE_BITS == 0)
        .then(|| PathBuf::from(path))
}

#[cfg(target_os = "macos")]
pub fn scratch_root_refusal(app_data_dir: &Path) -> Result<Option<MicroVmRefusal>> {
    match check_scratch_root(app_data_dir) {
        Ok(()) => Ok(None),
        Err(Error::MicroVmRefused {
            reason: reason @ MicroVmRefusal::ScratchRootInvalid, ..
        }) => Ok(Some(reason)),
        Err(error) => Err(error),
    }
}

pub fn check_scratch_root(app_data_dir: &Path) -> Result<()> {
    open_scratch_root(app_data_dir).map(drop)
}

#[cfg(target_os = "linux")]
pub fn linux_sidecars(
    resource_dir: Option<&Path>,
) -> Result<agents::microvm::linux::LinuxSidecars> {
    let directory = resource_dir.ok_or_else(|| artifact_error(MicroVmRefusal::MissingSidecar))?;
    agents::microvm::linux::LinuxSidecars::resolve(
        &directory.join(SIDECAR_DIRECTORY),
        host_architecture()?,
    )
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

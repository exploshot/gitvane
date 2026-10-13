use agents::ContainedWorkerBackend;
use agents::microvm::backend::GuestLayerDisk;
use agents::microvm::overlay::ScratchRoot;
use agents::microvm::preview::MicroVmPreviewLauncher;
#[cfg(target_os = "linux")]
use agents::microvm::session::DevicePlanRequest;
use agents::microvm::session::{
    GuestTransport, MicroVmRunner, MicroVmWorkerBackend, NativeGuestTransport,
    NativeSessionBackend, ResourceLimits, SessionArtifactFiles, SessionArtifacts, SessionGateway,
    SessionServices, SqlSessionRecords, SystemSessionClock,
};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_artifact::GuestLayerFetch;
use shared_types::guest_manifest::decode_guest_manifest;
use shared_types::microvm::GuestArchitecture;
use std::fs::{self, File};
use std::io::Read;
#[cfg(target_os = "macos")]
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use store::SqlStore;
use store::guest_layer_cache::GuestLayerStaging;

#[cfg(target_os = "linux")]
use agents::microvm::{
    backend::{BackendHandle, GuestResources, MIN_MEMORY_BYTES, MIN_VCPUS},
    linux::{LinuxBackend, LinuxSidecars},
    session::connect_worker_stream,
    task_protocol::{GuestTaskProtocol, write_request},
};
#[cfg(target_os = "linux")]
use agents::{GuestTask, WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile};
#[cfg(target_os = "linux")]
use shared_errors::MicroVmSessionId;
#[cfg(target_os = "linux")]
use shared_types::{
    agent_runtime::AgentRunId,
    microvm::{GuestExit, SessionEvent},
};
#[cfg(target_os = "linux")]
use std::{ffi::OsString, time::Instant};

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
const PLUTIL_PATH: &str = "/usr/bin/plutil";
#[cfg(target_os = "macos")]
const EXTERNAL_DISK_VALUE: &str = "false";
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
#[cfg(target_os = "macos")]
const PLUTIL_RAW_FORMAT: &str = "raw";
#[cfg(target_os = "macos")]
const PLUTIL_JSON_FORMAT: &str = "json";
const MAX_SCRATCH_ROOT_PATH_BYTES: usize = 4096;
const RUNTIME_DIRECTORY: &str = "microvm-runtime";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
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
#[cfg(target_os = "linux")]
const PROBE_SCRATCH_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(target_os = "linux")]
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(target_os = "linux")]
const PROBE_STOP_GRACE: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const PROBE_OUTPUT_UPDATES: usize = 8;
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
    ResourceLimits::new(
        resource_setting(VCPUS_ENV, DEFAULT_VCPUS)?,
        resource_setting(MEMORY_BYTES_ENV, DEFAULT_MEMORY_BYTES)?,
        resource_setting(SCRATCH_BYTES_ENV, DEFAULT_SCRATCH_BYTES)?,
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

impl MicroVmBundle {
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

    pub fn limits(&self) -> ResourceLimits {
        self.limits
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
                verify_external_scratch,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::locate_with_verifier(resource_dir, app_data_dir, limits, None, |_, _| Ok(()))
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
                verify_external_scratch,
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::locate_with_verifier(
                resource_dir,
                app_data_dir,
                limits,
                Some(trusted_manifest_digest),
                |_, _| Ok(()),
            )
        }
    }

    #[cfg(all(target_os = "macos", feature = "test-support"))]
    pub fn locate_with_diskutil_for_test(
        resource_dir: &Path,
        app_data_dir: &Path,
        app_device: u64,
        diskutil_path: &Path,
        trusted_manifest_digest: &str,
    ) -> Result<Self> {
        let limits = configured_resource_limits()?;
        Self::locate_with_verifier(
            resource_dir,
            app_data_dir,
            limits,
            Some(trusted_manifest_digest),
            |_, root| verify_external_scratch_with(root, app_device, diskutil_path),
        )
    }

    fn locate_with_verifier<F>(
        resource_dir: &Path,
        app_data_dir: &Path,
        limits: ResourceLimits,
        trusted_manifest_digest: Option<&str>,
        verify_scratch: F,
    ) -> Result<Self>
    where
        F: FnOnce(&Path, &ScratchRoot) -> Result<()>,
    {
        if !resource_dir.is_absolute() || !app_data_dir.is_absolute() {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        let guest_dir = app_data_dir.join(GUEST_DIRECTORY);
        let manifest_path = guest_dir.join(MANIFEST_FILE);
        let (manifest_limit, trusted_manifest_digest, exact_manifest_bytes) =
            match trusted_manifest_digest {
                Some(digest) => (MAX_MANIFEST_BYTES, digest.to_owned(), false),
                None => {
                    let pin = crate::guest_layers::pinned_artifact(host_architecture()?, "base")?;
                    (pin.manifest_bytes(), pin.manifest_sha256().to_owned(), true)
                }
            };
        let bytes = read_artifact(&manifest_path, manifest_limit)?;
        if exact_manifest_bytes && bytes.len() as u64 != manifest_limit {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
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
        if trusted_manifest_digest.len() != SHA256_HEX_BYTES
            || !trusted_manifest_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || manifest_digest != trusted_manifest_digest
        {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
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
        let cache = store::guest_layer_cache::GuestLayerCache::new(app_data_dir)?;
        let base_lease = match cache.verified_layer(
            "base",
            manifest.rootfs_sha256(),
            manifest.rootfs_shipped_bytes(),
        )? {
            Some(_) => Some(Arc::new(cache.lease_object(manifest.rootfs_sha256())?)
                as Arc<dyn std::any::Any + Send + Sync>),
            None => None,
        };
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
        .with_artifact_leases(base_lease.into_iter().collect());
        artifacts.verify(architecture, &manifest_digest)?;
        let scratch_directory = scratch_directory(app_data_dir)?;
        let scratch_root = ScratchRoot::new(scratch_directory)?;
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
                let job = shared_types::JobId {
                    query_key: format!("guest-layer/{name}"),
                    sequence: crate::jobs::issue_job_sequence()?,
                };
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
                crate::guest_layers::verified_layer_disk(&root, &name)
            })
        })))
    }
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
    let file = File::from(
        open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(artifact_open_error)?,
    );
    let metadata =
        file.metadata().map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() != bytes
        || metadata.nlink() != SINGLE_LINK
        || (read_only && metadata.mode() & WRITABLE_MODE_BITS != 0)
        || (metadata.uid() != 0 && metadata.uid() != rustix::process::geteuid().as_raw())
    {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut bounded = file.take(
        bytes.checked_add(1).ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestDigest))?,
    );
    let mut read = 0_u64;
    loop {
        let count = bounded
            .read(&mut buffer)
            .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
        if count == 0 {
            break;
        }
        read = read
            .checked_add(count as u64)
            .ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
        if read > bytes {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        hasher.update(&buffer[..count]);
    }
    let actual: [u8; SHA256_BYTES] = hasher.finalize().into();
    if read != bytes || actual != expected {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(bytes)
}

fn read_artifact(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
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
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if bytes.len() as u64 != metadata.len() {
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

fn scratch_directory(app_data_dir: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    let _ = app_data_dir;
    let Some(raw) = std::env::var_os(SCRATCH_ROOT_ENVIRONMENT) else {
        #[cfg(target_os = "macos")]
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
        #[cfg(not(target_os = "macos"))]
        return secure_directory(app_data_dir.join(SCRATCH_DIRECTORY));
    };
    let path = PathBuf::from(raw);
    if path.as_os_str().as_bytes().is_empty()
        || path.as_os_str().as_bytes().len() > MAX_SCRATCH_ROOT_PATH_BYTES
        || !path.is_absolute()
        || !path.components().all(|component| {
            matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
        })
    {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(path)
}

#[cfg(target_os = "macos")]
fn verify_external_scratch(app_data_dir: &Path, root: &ScratchRoot) -> Result<()> {
    let app_device = fs::metadata(app_data_dir)
        .map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?
        .dev();
    verify_external_scratch_with(root, app_device, Path::new(DISKUTIL_PATH))
}

#[cfg(target_os = "macos")]
fn run_diskutil(path: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new(path)
        .args(args)
        .output()
        .map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    if !output.status.success() {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(output.stdout)
}

#[cfg(target_os = "macos")]
fn verify_external_scratch_with(
    root: &ScratchRoot,
    app_device: u64,
    diskutil_path: &Path,
) -> Result<()> {
    let scratch_device = root.device()?;
    if scratch_device == app_device {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    let mounted_device = root.mounted_device()?;
    if !valid_disk_device(&mounted_device) {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    let info_args = [DISKUTIL_INFO_ARGS[0], DISKUTIL_INFO_ARGS[1], mounted_device.as_str()];
    let info = run_diskutil(diskutil_path, &info_args)?;
    let external = disk_property(&info, DISK_INTERNAL_KEY)?;
    let device = disk_property(&info, DISK_DEVICE_KEY)?;
    let physical = run_diskutil(diskutil_path, &DISKUTIL_EXTERNAL_PHYSICAL_ARGS)?;
    let physical_devices: Vec<String> = disk_array_property(&physical, DISK_LIST_KEY)?;
    let mounted_identifier = mounted_device
        .strip_prefix(DISK_DEVICE_DIRECTORY_PREFIX)
        .ok_or_else(|| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    let stores = if physical_devices.iter().any(|device| device == mounted_identifier) {
        Vec::new()
    } else {
        let apfs = run_diskutil(diskutil_path, &DISKUTIL_APFS_LIST_ARGS)?;
        apfs_physical_stores(&apfs, mounted_identifier)?
    };
    verify_external_scratch_device(
        app_device,
        scratch_device,
        &mounted_device,
        &device,
        &external,
        &physical_devices,
        &stores,
    )
}

#[cfg(target_os = "macos")]
fn apfs_physical_stores(plist: &[u8], mounted_identifier: &str) -> Result<Vec<String>> {
    let containers: Vec<ApfsContainer> = disk_array_property(plist, APFS_CONTAINERS_KEY)?;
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
    internal: &str,
    physical_devices: &[String],
    apfs_stores: &[String],
) -> Result<()> {
    let identifier = mounted_device.strip_prefix(DISK_DEVICE_DIRECTORY_PREFIX);
    if scratch_device == app_device
        || !valid_disk_device(mounted_device)
        || mounted_device != reported_device
        || internal != EXTERNAL_DISK_VALUE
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

#[cfg(target_os = "macos")]
fn disk_property(plist: &[u8], key: &str) -> Result<String> {
    let output = plist_extract(plist, key, PLUTIL_RAW_FORMAT)?;
    let value =
        String::from_utf8(output).map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    Ok(value.trim().to_owned())
}

#[cfg(target_os = "macos")]
fn disk_array_property<T: serde::de::DeserializeOwned>(plist: &[u8], key: &str) -> Result<T> {
    let output = plist_extract(plist, key, PLUTIL_JSON_FORMAT)?;
    serde_json::from_slice(&output).map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))
}

#[cfg(target_os = "macos")]
fn plist_extract(plist: &[u8], key: &str, format: &str) -> Result<Vec<u8>> {
    let mut child = Command::new(PLUTIL_PATH)
        .args(["-extract", key, format, "-o", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    let mut stdin =
        child.stdin.take().ok_or_else(|| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    let written = stdin.write_all(plist);
    drop(stdin);
    let output =
        child.wait_with_output().map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    written.map_err(|_| artifact_error(MicroVmRefusal::UnsafeWorktree))?;
    if !output.status.success() {
        return Err(artifact_error(MicroVmRefusal::UnsafeWorktree));
    }
    Ok(output.stdout)
}

fn host_architecture() -> Result<GuestArchitecture> {
    #[cfg(target_arch = "aarch64")]
    {
        Ok(GuestArchitecture::Aarch64)
    }
    #[cfg(target_arch = "x86_64")]
    {
        Ok(GuestArchitecture::X86_64)
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        Err(artifact_error(MicroVmRefusal::WrongArchitecture))
    }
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

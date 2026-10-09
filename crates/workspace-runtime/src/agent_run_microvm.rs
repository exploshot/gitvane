use agents::ContainedWorkerBackend;
use agents::microvm::overlay::ScratchRoot;
use agents::microvm::preview::MicroVmPreviewLauncher;
use agents::microvm::session::{
    GuestTransport, MicroVmRunner, MicroVmWorkerBackend, NativeGuestTransport,
    NativeSessionBackend, ResourceLimits, SessionArtifacts, SessionGateway, SessionServices,
    SqlSessionRecords, SystemSessionClock,
};
use flate2::read::GzDecoder;
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_manifest::decode_guest_manifest;
use shared_types::microvm::GuestArchitecture;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use store::SqlStore;

#[cfg(target_os = "linux")]
use agents::microvm::{
    backend::{
        BackendHandle, BackendSpec, DevicePlan, GuestResources, MIN_MEMORY_BYTES, MIN_VCPUS,
    },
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
const BASE_DISK_FILE: &str = "rootfs.img.gz";
const SCRATCH_DIRECTORY: &str = "microvm-scratch";
const SCRATCH_ROOT_ENVIRONMENT: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
const MAX_SCRATCH_ROOT_PATH_BYTES: usize = 4096;
const RUNTIME_DIRECTORY: &str = "microvm-runtime";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_COMPRESSED_DISK_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const READ_ONLY_DISK_MODE: u32 = 0o400;
const WRITABLE_MODE_BITS: u32 = 0o222;
const SECURE_DIRECTORY_MODE: u32 = 0o700;
const UNTRUSTED_MODE_BITS: u32 = 0o077;
const SINGLE_LINK: u64 = 1;
const SHA256_BYTES: usize = 32;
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

pub struct MicroVmBundle {
    architecture: GuestArchitecture,
    manifest_digest: String,
    artifacts: SessionArtifacts,
    scratch_root: ScratchRoot,
    limits: ResourceLimits,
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
        let spec = BackendSpec::new(
            session.clone(),
            self.architecture,
            self.artifacts.preview_artifacts(scratch),
            share,
            GuestResources {
                vcpus: MIN_VCPUS,
                memory_bytes: MIN_MEMORY_BYTES,
                scratch_bytes: PROBE_SCRATCH_BYTES,
            },
        )?;
        let plan = DevicePlan::from_spec(&spec)?;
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
        if !resource_dir.is_absolute() || !app_data_dir.is_absolute() {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        let guest_dir = resource_dir.join(GUEST_DIRECTORY);
        let manifest_path = guest_dir.join(MANIFEST_FILE);
        let bytes = read_artifact(&manifest_path, MAX_MANIFEST_BYTES)?;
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
        let raw_digest = manifest.rootfs_uncompressed_digest();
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
        let base_disk = unpack_disk(
            &guest_dir.join(BASE_DISK_FILE),
            base_digest,
            raw_digest,
            manifest.rootfs_uncompressed_sha256(),
            manifest.rootfs_uncompressed_bytes(),
            &runtime_directory,
        )?;
        let scratch_root = ScratchRoot::new(scratch_directory(app_data_dir)?)?;
        let artifacts = SessionArtifacts::new(
            manifest_path,
            guest_dir.join(KERNEL_FILE),
            kernel_digest,
            base_disk,
            raw_digest,
            sidecar,
            runtime_directory,
        )?;
        artifacts.verify(architecture, &manifest_digest)?;
        let limits = ResourceLimits::new(
            DEFAULT_VCPUS,
            DEFAULT_MEMORY_BYTES,
            DEFAULT_SCRATCH_BYTES,
            DEFAULT_OUTPUT_BYTES,
            DEFAULT_RUNTIME,
        )?;
        Ok(Self { architecture, manifest_digest, artifacts, scratch_root, limits })
    }

    pub fn runner(
        self,
        store: Arc<SqlStore>,
        gateway: Arc<dyn SessionGateway>,
    ) -> Result<Arc<MicroVmRunner>> {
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
        Ok(Arc::new(MicroVmRunner::new(
            self.architecture,
            self.manifest_digest,
            self.artifacts,
            self.scratch_root,
            self.limits,
            EGRESS_REVISION,
            services,
        )?))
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
    max_bytes: u64,
    read_only: bool,
) -> Result<u64> {
    let mut file = File::from(
        open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?,
    );
    let metadata =
        file.metadata().map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > max_bytes
        || metadata.nlink() != SINGLE_LINK
        || (read_only && metadata.mode() & WRITABLE_MODE_BITS != 0)
        || (metadata.uid() != 0 && metadata.uid() != rustix::process::geteuid().as_raw())
    {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let actual: [u8; SHA256_BYTES] = hasher.finalize().into();
    if actual != expected {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(metadata.len())
}

fn unpack_disk(
    shipped: &Path,
    shipped_digest: [u8; SHA256_BYTES],
    raw_digest: [u8; SHA256_BYTES],
    raw_hex: &str,
    raw_bytes: u64,
    runtime_directory: &Path,
) -> Result<PathBuf> {
    verify_disk(shipped, shipped_digest, MAX_COMPRESSED_DISK_BYTES, false)?;
    let destination = runtime_directory.join(format!("rootfs-{raw_hex}.img"));
    if destination.exists() {
        if verify_disk(&destination, raw_digest, raw_bytes, true)? == raw_bytes {
            return Ok(destination);
        }
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    let compressed = File::from(
        open(shipped, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?,
    );
    let mut temporary = tempfile::NamedTempFile::new_in(runtime_directory)
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    let mut decoder = GzDecoder::new(compressed).take(raw_bytes + 1);
    let written = std::io::copy(&mut decoder, temporary.as_file_mut())
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    if written != raw_bytes {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    temporary.flush().map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    temporary
        .as_file_mut()
        .set_permissions(fs::Permissions::from_mode(READ_ONLY_DISK_MODE))
        .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?;
    verify_disk(temporary.path(), raw_digest, raw_bytes, true)?;
    if temporary.persist_noclobber(&destination).is_err()
        && verify_disk(&destination, raw_digest, raw_bytes, true)? != raw_bytes
    {
        return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(destination)
}

fn read_artifact(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let file = File::from(
        open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestDigest))?,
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
    let Some(raw) = std::env::var_os(SCRATCH_ROOT_ENVIRONMENT) else {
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

fn artifact_error(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

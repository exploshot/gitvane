use std::{
    collections::VecDeque,
    fs::File,
    future::Future,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Mutex,
    time::Duration,
};

use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::{GuestArchitecture, GuestExit};

pub const MIN_VCPUS: u8 = 1;
pub const MAX_VCPUS: u8 = 8;
pub const MIN_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const GUEST_CID: u32 = 3;
pub const RELAY_PORT: u32 = 1024;
pub const EGRESS_PORT: u32 = 1026;
pub const PREVIEW_PORT: u32 = 1027;
pub use super::protocol::SHARE_TAG;
pub const MAX_SCRATCH_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub(crate) const SHA256_BYTES: usize = 32;
pub const CONSOLE_TAIL_BYTES: usize = 64 * 1024;

pub struct ConsoleTail {
    bytes: Mutex<VecDeque<u8>>,
    session_id: MicroVmSessionId,
}

impl ConsoleTail {
    pub fn new(session_id: MicroVmSessionId) -> Self {
        Self { bytes: Mutex::new(VecDeque::new()), session_id }
    }

    pub fn record(&self, chunk: &[u8]) -> Result<()> {
        let mut bytes = self.bytes.lock().map_err(|_| self.failed())?;
        for byte in chunk {
            if bytes.len() == CONSOLE_TAIL_BYTES {
                bytes.pop_front();
            }
            bytes.push_back(*byte);
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.bytes.lock().map(|bytes| bytes.iter().copied().collect()).map_err(|_| self.failed())
    }

    fn failed(&self) -> Error {
        Error::MicroVmFailed { stage: MicroVmStage::Stream, session_id: self.session_id.clone() }
    }
}

pub struct GuestArtifacts {
    pub kernel: PathBuf,
    pub kernel_sha256: [u8; SHA256_BYTES],
    pub base_disk: PathBuf,
    pub base_disk_sha256: [u8; SHA256_BYTES],
    pub scratch_disk: PathBuf,
}

pub struct GuestResources {
    pub vcpus: u8,
    pub memory_bytes: u64,
    pub scratch_bytes: u64,
}

pub struct BackendSpec {
    session_id: MicroVmSessionId,
    architecture: GuestArchitecture,
    kernel: PathBuf,
    kernel_sha256: [u8; SHA256_BYTES],
    base_disk: PathBuf,
    base_disk_sha256: [u8; SHA256_BYTES],
    scratch_disk: PathBuf,
    share: PathBuf,
    share_read_only: bool,
    vcpus: u8,
    memory_bytes: u64,
    scratch_bytes: u64,
}

impl BackendSpec {
    pub fn session_id(&self) -> &MicroVmSessionId {
        &self.session_id
    }
    pub fn new(
        session_id: MicroVmSessionId,
        architecture: GuestArchitecture,
        artifacts: GuestArtifacts,
        share: PathBuf,
        resources: GuestResources,
    ) -> Result<Self> {
        let GuestArtifacts { kernel, kernel_sha256, base_disk, base_disk_sha256, scratch_disk } =
            artifacts;
        let GuestResources { vcpus, memory_bytes, scratch_bytes } = resources;
        if !(MIN_VCPUS..=MAX_VCPUS).contains(&vcpus)
            || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&memory_bytes)
            || !(1..=MAX_SCRATCH_BYTES).contains(&scratch_bytes)
        {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        if kernel == base_disk || kernel == scratch_disk || base_disk == scratch_disk {
            return Err(refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        if !share.is_absolute()
            || !kernel.is_absolute()
            || !base_disk.is_absolute()
            || !scratch_disk.is_absolute()
        {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
        Ok(Self {
            session_id,
            architecture,
            kernel,
            kernel_sha256,
            base_disk,
            base_disk_sha256,
            scratch_disk,
            share,
            share_read_only: false,
            vcpus,
            memory_bytes,
            scratch_bytes,
        })
    }

    pub fn read_only_share(mut self) -> Self {
        self.share_read_only = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Kernel { path: PathBuf },
    BaseDisk { path: PathBuf, read_only: bool },
    ScratchDisk { path: PathBuf, read_only: bool },
    Share { host_path: PathBuf, guest_tag: &'static str, read_only: bool },
    Vsock { guest_cid: u32, relay_port: u32 },
    Console,
}

pub struct DevicePlan {
    session_id: MicroVmSessionId,
    devices: Vec<Device>,
    vcpus: u8,
    memory_bytes: u64,
    kernel_file: File,
    base_file: File,
    scratch_file: File,
    share_file: File,
    #[cfg(target_os = "macos")]
    kernel_sha256: [u8; SHA256_BYTES],
    #[cfg(target_os = "macos")]
    base_disk_sha256: [u8; SHA256_BYTES],
}

impl DevicePlan {
    pub fn from_spec(spec: &BackendSpec) -> Result<Self> {
        if spec.architecture != host_architecture()? {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        let share_path = validate_share_path(&spec.share)?;
        let share_file = open_share(&share_path)?;
        Self::from_spec_with_share(spec, &share_file)
    }

    pub fn from_spec_with_share(spec: &BackendSpec, held_share: &File) -> Result<Self> {
        if spec.architecture != host_architecture()? {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        let mut kernel_file = open_regular(
            &spec.kernel,
            false,
            MicroVmStage::Artifact,
            MicroVmRefusal::InvalidGuestDigest,
        )?;
        verify_digest(&mut kernel_file, spec.kernel_sha256)?;
        let mut base_file = open_regular(
            &spec.base_disk,
            false,
            MicroVmStage::Artifact,
            MicroVmRefusal::InvalidGuestDigest,
        )?;
        verify_digest(&mut base_file, spec.base_disk_sha256)?;
        let scratch_file =
            open_regular(&spec.scratch_disk, true, MicroVmStage::Mount, MicroVmRefusal::DiskLimit)?;
        if scratch_file
            .metadata()
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::DiskLimit))?
            .len()
            != spec.scratch_bytes
        {
            return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::DiskLimit));
        }
        let share_path = validate_share_path(&spec.share)?;
        let share_file = held_share
            .try_clone()
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        let metadata = share_file
            .metadata()
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        if !metadata.is_dir() {
            return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
        }
        let path_metadata = open_share(&share_path)?
            .metadata()
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        if metadata.dev() != path_metadata.dev() || metadata.ino() != path_metadata.ino() {
            return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch));
        }
        Ok(Self {
            session_id: spec.session_id.clone(),
            devices: vec![
                Device::Kernel { path: spec.kernel.clone() },
                Device::BaseDisk { path: spec.base_disk.clone(), read_only: true },
                Device::ScratchDisk { path: spec.scratch_disk.clone(), read_only: false },
                Device::Share {
                    host_path: share_path,
                    guest_tag: SHARE_TAG,
                    read_only: spec.share_read_only,
                },
                Device::Vsock { guest_cid: GUEST_CID, relay_port: RELAY_PORT },
                Device::Console,
            ],
            vcpus: spec.vcpus,
            memory_bytes: spec.memory_bytes,
            kernel_file,
            base_file,
            scratch_file,
            share_file,
            #[cfg(target_os = "macos")]
            kernel_sha256: spec.kernel_sha256,
            #[cfg(target_os = "macos")]
            base_disk_sha256: spec.base_disk_sha256,
        })
    }

    pub fn session_id(&self) -> &MicroVmSessionId {
        &self.session_id
    }
    pub fn devices(&self) -> &[Device] {
        &self.devices
    }
    pub fn vcpus(&self) -> u8 {
        self.vcpus
    }
    pub fn memory_bytes(&self) -> u64 {
        self.memory_bytes
    }
    pub fn artifact_files(&self) -> (&File, &File, &File) {
        (&self.kernel_file, &self.base_file, &self.scratch_file)
    }
    pub fn share_file(&self) -> &File {
        &self.share_file
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn artifact_digests(&self) -> ([u8; SHA256_BYTES], [u8; SHA256_BYTES]) {
        (self.kernel_sha256, self.base_disk_sha256)
    }
}

fn validate_share_path(path: &Path) -> Result<PathBuf> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
    }
    let canonical = std::fs::canonicalize(path)
        .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    Ok(canonical)
}

fn open_share(path: &Path) -> Result<File> {
    let fd = open(path, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW, Mode::empty())
        .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let file = File::from(fd);
    let metadata = file
        .metadata()
        .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    if !metadata.is_dir() {
        return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
    }
    Ok(file)
}

pub(crate) fn verify_digest(file: &mut File, expected: [u8; SHA256_BYTES]) -> Result<()> {
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let actual: [u8; SHA256_BYTES] = digest.finalize().into();
    if actual != expected {
        return Err(refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(())
}

fn open_regular(
    path: &Path,
    writable: bool,
    stage: MicroVmStage,
    reason: MicroVmRefusal,
) -> Result<File> {
    let flags =
        if writable { OFlags::RDWR | OFlags::NOFOLLOW } else { OFlags::RDONLY | OFlags::NOFOLLOW };
    let fd = open(path, flags, Mode::empty()).map_err(|_| refusal(stage, reason))?;
    let file = File::from(fd);
    let metadata = file.metadata().map_err(|_| refusal(stage, reason))?;
    if !metadata.is_file() {
        return Err(refusal(stage, reason));
    }
    Ok(file)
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
        Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture))
    }
}

fn refusal(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

pub trait VmStream: Read + Write + Send + std::any::Any {
    fn as_any(&self) -> &dyn std::any::Any;
    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>>;
}

impl VmStream for std::fs::File {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        self.try_clone().map(|stream| Box::new(stream) as Box<dyn VmStream>)
    }
}

impl VmStream for std::os::unix::net::UnixStream {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        self.try_clone().map(|stream| Box::new(stream) as Box<dyn VmStream>)
    }
}

impl VmStream for std::io::Cursor<Vec<u8>> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(self.clone()))
    }
}

pub type GuestExitFuture<'a> = Pin<Box<dyn Future<Output = Result<GuestExit>> + Send + 'a>>;

pub trait BackendDriver: Send + Sync {
    fn stop(&self, grace: Duration) -> Result<GuestExit>;
    fn wait(&self) -> GuestExitFuture<'_>;
    fn probe_liveness(&self) -> Result<bool>;
    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>>;
    fn share_binding(&self) -> ShareBinding {
        ShareBinding::GuestAttestation
    }
    fn recovery_identity(&self) -> Result<Option<String>> {
        Ok(None)
    }
    fn in_process_vm_active(&self) -> Result<bool> {
        Ok(false)
    }
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShareBinding {
    HeldDescriptor,
    GuestAttestation,
}

pub struct BackendHandle {
    inner: Box<dyn BackendDriver>,
}

impl BackendHandle {
    pub fn stop(&self, grace: Duration) -> Result<GuestExit> {
        self.inner.stop(grace)
    }
    pub async fn wait(&self) -> Result<GuestExit> {
        self.inner.wait().await
    }
    pub fn probe_liveness(&self) -> Result<bool> {
        self.inner.probe_liveness()
    }
    pub fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        if port != RELAY_PORT && port != EGRESS_PORT && port != PREVIEW_PORT {
            return Err(refusal(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        self.inner.connect_vsock(port)
    }
    pub fn recovery_identity(&self) -> Result<Option<String>> {
        self.inner.recovery_identity()
    }
    pub fn in_process_vm_active(&self) -> Result<bool> {
        self.inner.in_process_vm_active()
    }
    pub fn share_binding(&self) -> ShareBinding {
        self.inner.share_binding()
    }
    pub fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.inner.console_tail()
    }
    pub fn from_driver(inner: Box<dyn BackendDriver>) -> Self {
        Self { inner }
    }
}

#[cfg(target_os = "macos")]
pub fn start_macos(plan: &DevicePlan) -> Result<BackendHandle> {
    super::macos::VzActor::start(plan)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stage_macos_artifacts_for_test(
    plan: &DevicePlan,
) -> Result<(tempfile::TempDir, super::overlay::StagedScratch, Vec<Device>)> {
    super::macos::stage_artifacts(plan)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn release_macos_staged_scratch_for_test(
    directory: &super::overlay::StagedScratch,
) -> Result<()> {
    directory.release()
}

#[cfg(target_os = "linux")]
pub fn start_linux(
    plan: &DevicePlan,
    sidecars: &super::linux::LinuxSidecars,
    runtime_dir: &Path,
) -> Result<BackendHandle> {
    super::linux::LinuxBackend::start(plan, sidecars, runtime_dir)
}

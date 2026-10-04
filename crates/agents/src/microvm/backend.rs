use std::{
    fs::File,
    future::Future,
    io::{Read, Write},
    path::{Path, PathBuf},
    pin::Pin,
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
pub const SHARE_TAG: &str = "gitvane-worktree";
const SHA256_BYTES: usize = 32;

pub struct GuestArtifacts {
    pub kernel: PathBuf,
    pub kernel_sha256: [u8; SHA256_BYTES],
    pub base_disk: PathBuf,
    pub scratch_disk: PathBuf,
}

pub struct GuestResources {
    pub vcpus: u8,
    pub memory_bytes: u64,
}

pub struct BackendSpec {
    session_id: MicroVmSessionId,
    architecture: GuestArchitecture,
    kernel: PathBuf,
    kernel_sha256: [u8; SHA256_BYTES],
    base_disk: PathBuf,
    scratch_disk: PathBuf,
    share: PathBuf,
    vcpus: u8,
    memory_bytes: u64,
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
        let GuestArtifacts { kernel, kernel_sha256, base_disk, scratch_disk } = artifacts;
        let GuestResources { vcpus, memory_bytes } = resources;
        if !(MIN_VCPUS..=MAX_VCPUS).contains(&vcpus)
            || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&memory_bytes)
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
            scratch_disk,
            share,
            vcpus,
            memory_bytes,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    Kernel { path: PathBuf },
    BaseDisk { path: PathBuf, read_only: bool },
    ScratchDisk { path: PathBuf, read_only: bool },
    Share { host_path: PathBuf, guest_tag: &'static str },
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
}

impl DevicePlan {
    pub fn from_spec(spec: &BackendSpec) -> Result<Self> {
        if spec.architecture != host_architecture()? {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        let mut kernel_file = open_regular(
            &spec.kernel,
            false,
            MicroVmStage::Artifact,
            MicroVmRefusal::InvalidGuestDigest,
        )?;
        let mut digest = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = kernel_file
                .read(&mut buffer)
                .map_err(|_| refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        let actual_digest: [u8; SHA256_BYTES] = digest.finalize().into();
        if actual_digest != spec.kernel_sha256 {
            return Err(refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        let base_file = open_regular(
            &spec.base_disk,
            false,
            MicroVmStage::Artifact,
            MicroVmRefusal::InvalidGuestDigest,
        )?;
        let scratch_file =
            open_regular(&spec.scratch_disk, true, MicroVmStage::Mount, MicroVmRefusal::DiskLimit)?;
        let metadata = std::fs::symlink_metadata(&spec.share)
            .map_err(|_| refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
        }
        Ok(Self {
            session_id: spec.session_id.clone(),
            devices: vec![
                Device::Kernel { path: spec.kernel.clone() },
                Device::BaseDisk { path: spec.base_disk.clone(), read_only: true },
                Device::ScratchDisk { path: spec.scratch_disk.clone(), read_only: false },
                Device::Share { host_path: spec.share.clone(), guest_tag: SHARE_TAG },
                Device::Vsock { guest_cid: GUEST_CID, relay_port: RELAY_PORT },
                Device::Console,
            ],
            vcpus: spec.vcpus,
            memory_bytes: spec.memory_bytes,
            kernel_file,
            base_file,
            scratch_file,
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

pub trait VmStream: Read + Write + Send {}
impl<T: Read + Write + Send> VmStream for T {}

pub type GuestExitFuture<'a> = Pin<Box<dyn Future<Output = Result<GuestExit>> + Send + 'a>>;

pub trait BackendDriver: Send + Sync {
    fn stop(&self, grace: Duration) -> Result<GuestExit>;
    fn wait(&self) -> GuestExitFuture<'_>;
    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>>;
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
    pub fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        self.inner.connect_vsock(port)
    }
    pub fn from_driver(inner: Box<dyn BackendDriver>) -> Self {
        Self { inner }
    }
}

#[cfg(target_os = "macos")]
pub fn start_macos(plan: &DevicePlan) -> Result<BackendHandle> {
    super::macos::VzActor::start(plan)
}

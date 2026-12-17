use std::{
    collections::VecDeque,
    fs::File,
    future::Future,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, MetadataExt},
    },
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

#[cfg(target_os = "macos")]
use std::{collections::HashSet, sync::OnceLock, time::Instant};

use rustix::fs::{Mode, OFlags, open};
use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::{GuestArchitecture, GuestExit, read_bounded_sha256};

use super::overlay::{ScratchAllocation, ScratchLayer, allocate_scratch};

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
pub const MAX_GUEST_DISK_BYTES: u64 = 128 * 1024 * 1024 * 1024;
pub(crate) const SHA256_BYTES: usize = 32;
const SNAPSHOT_KEY_DOMAIN: &[u8] = b"gitvane-microvm-configuration-v6\0";
const SPARSE_DIGEST_DOMAIN: &[u8] = b"gitvane-microvm-sparse-digest-v1\0";
pub const KERNEL_COMMAND_LINE: &str = "console=hvc0 root=/dev/vda rootfstype=squashfs ro";
const AARCH64_ARCHITECTURE_TAG: u8 = 1;
const X86_64_ARCHITECTURE_TAG: u8 = 2;
const KERNEL_DEVICE_TAG: u8 = 1;
const BASE_DEVICE_TAG: u8 = 2;
const SCRATCH_DEVICE_TAG: u8 = 3;
const LAYER_DEVICE_TAG: u8 = 4;
const SHARE_DEVICE_TAG: u8 = 5;
const VSOCK_DEVICE_TAG: u8 = 6;
const CONSOLE_DEVICE_TAG: u8 = 7;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
#[cfg(target_os = "macos")]
const VERIFIED_ARTIFACT_CACHE_LIMIT: usize = 64;
pub const CONSOLE_TAIL_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootPhase {
    Template,
    Session,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeBootStage {
    ScratchRestore,
    ScratchFormat,
    ScratchMount,
    ScratchPermissions,
    StoreOverlay,
    OptionalLayers,
    UserLayer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateCaptureIssue {
    Operation,
    Directory,
    State,
    Scratch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreFailureReason {
    InvalidStateFile,
    StateFileIo,
    ShareBindingFailed,
    ResumeFailed,
    ConfigurationValidation {
        domain: shared_errors::VzErrorDomain,
        code: i64,
    },
    Framework {
        domain: shared_errors::VzErrorDomain,
        code: i64,
    },
    DispatchTimeout,
    DispatchDisconnected,
    CallbackTimeout,
    CallbackDisconnected,
    LinuxVmExited {
        exit: GuestExit,
    },
    LinuxLaunchFailed {
        stage: MicroVmStage,
    },
    LinuxApiRejected {
        operation: LinuxRestoreOperation,
        status: String,
        response: String,
    },
    LinuxApiStatusIncomplete {
        operation: LinuxRestoreOperation,
        status: String,
        cause: LinuxApiStatusFailure,
    },
    LinuxApiTransportFailed {
        operation: LinuxRestoreOperation,
        stage: LinuxApiTransportStage,
        cause: LinuxApiTransportCause,
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxRestoreOperation {
    AttachShare,
    Resume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxApiStatusFailure {
    Eof,
    Timeout,
    TooLong,
    ReadFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxApiTransportStage {
    Connect,
    SetWriteTimeout,
    SetReadTimeout,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxApiTransportCause {
    NotFound,
    PermissionDenied,
    ConnectionRefused,
    ConnectionReset,
    ConnectionAborted,
    BrokenPipe,
    NotConnected,
    Timeout,
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootTraceKind {
    DevicePlanStarted,
    DeviceKernelVerified,
    DeviceBaseVerified,
    DeviceLayersVerified,
    DeviceScratchPinned { pristine: bool },
    DevicePlanReady,
    TemplateStorageStarted,
    TemplateStoragePrepared,
    TemplateScratchVerifyStarted,
    TemplateScratchVerified,
    TemplateArtifactsStarted,
    TemplateArtifactsStaged,
    TemplateVmBuilt,
    TemplateGuestReady,
    TemplatePaused,
    TemplateSaveCalled,
    TemplateSaveCompleted { domain: Option<shared_errors::VzErrorDomain>, code: Option<i64> },
    TemplateStopped,
    TemplateActorReleased,
    TemplateCaptureValidated { valid: bool },
    TemplateCaptureRejected { issue: TemplateCaptureIssue },
    SessionArtifactsStarted,
    SessionArtifactsStaged,
    SessionVmBuilt,
    KernelFirstConsoleByte { phase: BootPhase },
    Guest { phase: BootPhase, event: shared_errors::GuestBootEvent },
    Runtime { phase: BootPhase, stage: RuntimeBootStage },
    VzStartCalled { phase: BootPhase },
    VzStartCompleted { phase: BootPhase },
    VzRestoreCalled,
    VzRestoreCompleted { failure: Option<RestoreFailureReason> },
    TemplateReady { built_now: bool },
    TemplateFallback { reason: SnapshotFallbackReason },
    FirstVsockConnectAttempt,
    VsockConnectRetry,
    VsockConnectAdditional,
    VsockConnectFailed,
    HandshakeAccepted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BootTraceEvent {
    pub elapsed_ns: u64,
    pub kind: BootTraceKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BootTraceSnapshot {
    pub events: Vec<BootTraceEvent>,
    pub truncated: bool,
}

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
        Error::MicroVmFailed {
            stage: MicroVmStage::Stream,
            session_id: self.session_id.clone(),
            cause: None,
        }
    }
}

pub struct GuestArtifacts {
    pub kernel: PathBuf,
    pub kernel_sha256: [u8; SHA256_BYTES],
    pub kernel_bytes: u64,
    pub base_disk: PathBuf,
    pub base_disk_sha256: [u8; SHA256_BYTES],
    pub base_disk_bytes: u64,
    pub scratch_disk: PathBuf,
}

#[derive(Clone)]
pub struct GuestLayerDisk {
    pub name: String,
    pub path: PathBuf,
    pub sha256: [u8; SHA256_BYTES],
    pub bytes: u64,
    _lease: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

impl GuestLayerDisk {
    pub fn new(name: String, path: PathBuf, sha256: [u8; SHA256_BYTES], bytes: u64) -> Self {
        Self { name, path, sha256, bytes, _lease: None }
    }

    pub fn with_lease(mut self, lease: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self._lease = Some(lease);
        self
    }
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
    kernel_bytes: u64,
    base_disk: PathBuf,
    base_disk_sha256: [u8; SHA256_BYTES],
    base_disk_bytes: u64,
    scratch_disk: PathBuf,
    share: PathBuf,
    share_read_only: bool,
    vcpus: u8,
    memory_bytes: u64,
    scratch_bytes: u64,
    layers: Vec<GuestLayerDisk>,
}

const LAYER_SLOTS: [&str; 5] = ["codex", "claude-code", "rust-toolchain", "nix-builder", "user"];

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
        let GuestArtifacts {
            kernel,
            kernel_sha256,
            kernel_bytes,
            base_disk,
            base_disk_sha256,
            base_disk_bytes,
            scratch_disk,
        } = artifacts;
        let GuestResources { vcpus, memory_bytes, scratch_bytes } = resources;
        if !(MIN_VCPUS..=MAX_VCPUS).contains(&vcpus)
            || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&memory_bytes)
            || !(1..=MAX_GUEST_DISK_BYTES).contains(&scratch_bytes)
        {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        if kernel_bytes == 0
            || base_disk_bytes == 0
            || kernel == base_disk
            || kernel == scratch_disk
            || base_disk == scratch_disk
        {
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
            kernel_bytes,
            base_disk,
            base_disk_sha256,
            base_disk_bytes,
            scratch_disk,
            share,
            share_read_only: false,
            vcpus,
            memory_bytes,
            scratch_bytes,
            layers: Vec::new(),
        })
    }

    pub fn with_layers(mut self, layers: Vec<GuestLayerDisk>) -> Result<Self> {
        if layers.len() > LAYER_SLOTS.len()
            || layers.iter().any(|layer| {
                !layer.path.is_absolute() || !LAYER_SLOTS.contains(&layer.name.as_str())
            })
        {
            return Err(refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        let mut layers = layers;
        layers
            .sort_by_key(|layer| LAYER_SLOTS.iter().position(|name| *name == layer.name.as_str()));
        if layers.windows(2).any(|pair| pair[0].name == pair[1].name) {
            return Err(refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        let slot = |name: &str| LAYER_SLOTS.iter().position(|entry| *entry == name);
        let highest = match layers.last() {
            Some(layer) => {
                slot(&layer.name).ok_or_else(|| {
                    refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest)
                })? + 1
            }
            None => 0,
        };
        let mut ordered = Vec::new();
        for name in LAYER_SLOTS.into_iter().take(highest) {
            match layers.iter().find(|layer| layer.name == name) {
                Some(layer) => ordered.push(layer.clone()),
                None => ordered.push(GuestLayerDisk::new(
                    name.to_owned(),
                    self.base_disk.clone(),
                    self.base_disk_sha256,
                    self.base_disk_bytes,
                )),
            }
        }
        self.layers = ordered;
        Ok(self)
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
    LayerDisk { path: PathBuf, read_only: bool },
    Share { host_path: PathBuf, guest_tag: &'static str, read_only: bool },
    Vsock { guest_cid: u32, relay_port: u32 },
    Console,
}

pub struct DevicePlan {
    session_id: MicroVmSessionId,
    architecture: GuestArchitecture,
    devices: Vec<Device>,
    vcpus: u8,
    memory_bytes: u64,
    scratch_bytes: u64,
    restored_setup: bool,
    scratch_digest: [u8; SHA256_BYTES],
    scratch_source: File,
    kernel_file: File,
    base_file: File,
    scratch_file: File,
    scratch_allocation: Mutex<ScratchAllocation>,
    share_file: File,
    layer_files: Vec<File>,
    layer_digests: Vec<[u8; SHA256_BYTES]>,
    layer_sizes: Vec<u64>,
    kernel_bytes: u64,
    base_disk_bytes: u64,
    kernel_sha256: [u8; SHA256_BYTES],
    base_disk_sha256: [u8; SHA256_BYTES],
    #[cfg(target_os = "macos")]
    plan_events: Vec<(BootTraceKind, Instant)>,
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
        Self::from_spec_with_share_source(spec, held_share, None, None)
    }

    pub fn from_spec_with_fresh_scratch(
        spec: &BackendSpec,
        held_share: &File,
        scratch: &ScratchLayer,
    ) -> Result<Self> {
        if spec.session_id() != scratch.session_id() || spec.scratch_disk != scratch.scratch_path()
        {
            return Err(refusal(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
        }
        Self::from_spec_with_share_source(spec, held_share, None, Some(scratch))
    }

    pub fn from_spec_with_restored_source(
        spec: &BackendSpec,
        held_share: &File,
        source: &File,
    ) -> Result<Self> {
        Self::from_spec_with_share_source(spec, held_share, Some(source), None)
    }

    fn from_spec_with_share_source(
        spec: &BackendSpec,
        held_share: &File,
        restored_source: Option<&File>,
        fresh_scratch: Option<&ScratchLayer>,
    ) -> Result<Self> {
        #[cfg(target_os = "macos")]
        let mut plan_events = Vec::new();
        if spec.architecture != host_architecture()? {
            return Err(refusal(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        let mut kernel_file = open_regular(
            &spec.kernel,
            false,
            MicroVmStage::Artifact,
            MicroVmRefusal::InvalidGuestDigest,
        )?;
        verify_plan_digest(&mut kernel_file, &spec.kernel, spec.kernel_sha256, spec.kernel_bytes)?;
        #[cfg(target_os = "macos")]
        plan_events.push((BootTraceKind::DeviceKernelVerified, Instant::now()));
        let mut base_file = open_regular(
            &spec.base_disk,
            false,
            MicroVmStage::Artifact,
            MicroVmRefusal::InvalidGuestDigest,
        )?;
        verify_plan_digest(
            &mut base_file,
            &spec.base_disk,
            spec.base_disk_sha256,
            spec.base_disk_bytes,
        )?;
        #[cfg(target_os = "macos")]
        plan_events.push((BootTraceKind::DeviceBaseVerified, Instant::now()));
        let mut layer_files = Vec::new();
        for layer in &spec.layers {
            let mut file = open_regular(
                &layer.path,
                false,
                MicroVmStage::Artifact,
                MicroVmRefusal::GuestLayerUnavailable,
            )?;
            verify_plan_digest(&mut file, &layer.path, layer.sha256, layer.bytes)?;
            layer_files.push(file);
        }
        #[cfg(target_os = "macos")]
        plan_events.push((BootTraceKind::DeviceLayersVerified, Instant::now()));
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
        let mut devices = vec![
            Device::Kernel { path: spec.kernel.clone() },
            Device::BaseDisk { path: spec.base_disk.clone(), read_only: true },
            Device::ScratchDisk { path: spec.scratch_disk.clone(), read_only: false },
        ];
        for layer in &spec.layers {
            devices.push(Device::LayerDisk { path: layer.path.clone(), read_only: true });
        }
        devices.extend([
            Device::Share {
                host_path: share_path,
                guest_tag: SHARE_TAG,
                read_only: spec.share_read_only,
            },
            Device::Vsock { guest_cid: GUEST_CID, relay_port: RELAY_PORT },
            Device::Console,
        ]);
        let (scratch_source, scratch_digest, pristine) = if let Some(source) = restored_source {
            let restore_unavailable =
                || Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable };
            let source_length = source.metadata().map_err(|_| restore_unavailable())?.len();
            if source_length != spec.scratch_bytes {
                return Err(restore_unavailable());
            }
            let source_digest =
                disk_digest(source, &spec.session_id).map_err(|_| restore_unavailable())?;
            if disk_digest(&scratch_file, &spec.session_id)? != source_digest {
                return Err(restore_unavailable());
            }
            let source = source.try_clone().map_err(|_| Error::MicroVmFailed {
                stage: MicroVmStage::Boot,
                session_id: spec.session_id.clone(),
                cause: None,
            })?;
            (source, source_digest, false)
        } else {
            pin_scratch_source_with_observer(
                &scratch_file,
                &spec.scratch_disk,
                &spec.session_id,
                || Ok(()),
                fresh_scratch,
            )?
        };
        #[cfg(target_os = "macos")]
        plan_events.push((BootTraceKind::DeviceScratchPinned { pristine }, Instant::now()));
        #[cfg(not(target_os = "macos"))]
        let _ = pristine;
        Ok(Self {
            session_id: spec.session_id.clone(),
            architecture: spec.architecture,
            devices,
            vcpus: spec.vcpus,
            memory_bytes: spec.memory_bytes,
            scratch_bytes: spec.scratch_bytes,
            restored_setup: restored_source.is_some(),
            scratch_digest,
            scratch_source,
            kernel_file,
            base_file,
            scratch_file,
            scratch_allocation: Mutex::new(ScratchAllocation::reserved()),
            share_file,
            layer_files,
            layer_digests: spec.layers.iter().map(|layer| layer.sha256).collect(),
            layer_sizes: spec.layers.iter().map(|layer| layer.bytes).collect(),
            kernel_bytes: spec.kernel_bytes,
            base_disk_bytes: spec.base_disk_bytes,
            kernel_sha256: spec.kernel_sha256,
            base_disk_sha256: spec.base_disk_sha256,
            #[cfg(target_os = "macos")]
            plan_events,
        })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn plan_events(&self) -> &[(BootTraceKind, Instant)] {
        &self.plan_events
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
    pub fn scratch_bytes(&self) -> u64 {
        self.scratch_bytes
    }
    pub fn scratch_digest(&self) -> [u8; SHA256_BYTES] {
        self.scratch_digest
    }
    pub fn scratch_mismatch_reason(&self) -> SnapshotFallbackReason {
        if self.restored_setup {
            SnapshotFallbackReason::SetupDiskMismatch
        } else {
            SnapshotFallbackReason::BlankScratchDigestMismatch
        }
    }
    pub(crate) fn hold_scratch_allocation(&self, allocation: ScratchAllocation) -> Result<()> {
        *self.scratch_allocation.lock().map_err(|_| Error::MicroVmFailed {
            stage: MicroVmStage::Boot,
            session_id: self.session_id.clone(),
            cause: None,
        })? = allocation;
        Ok(())
    }

    pub fn artifact_files(&self) -> (&File, &File, &File) {
        (&self.kernel_file, &self.base_file, &self.scratch_file)
    }
    pub fn scratch_source(&self) -> &File {
        &self.scratch_source
    }
    pub(crate) fn restored_setup(&self) -> bool {
        self.restored_setup
    }
    pub fn layer_digests(&self) -> &[[u8; SHA256_BYTES]] {
        &self.layer_digests
    }
    pub fn layer_sizes(&self) -> &[u64] {
        &self.layer_sizes
    }
    pub fn artifact_sizes(&self) -> (u64, u64) {
        (self.kernel_bytes, self.base_disk_bytes)
    }
    pub fn layer_files(&self) -> &[File] {
        &self.layer_files
    }
    pub fn share_file(&self) -> &File {
        &self.share_file
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn artifact_digests(&self) -> ([u8; SHA256_BYTES], [u8; SHA256_BYTES]) {
        (self.kernel_sha256, self.base_disk_sha256)
    }

    pub fn snapshot_key(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(SNAPSHOT_KEY_DOMAIN);
        digest.update(KERNEL_COMMAND_LINE.as_bytes());
        digest.update([match self.architecture {
            GuestArchitecture::Aarch64 => AARCH64_ARCHITECTURE_TAG,
            GuestArchitecture::X86_64 => X86_64_ARCHITECTURE_TAG,
        }]);
        digest.update([self.vcpus]);
        digest.update(self.memory_bytes.to_be_bytes());
        digest.update(self.scratch_bytes.to_be_bytes());
        digest.update(self.scratch_digest);
        digest.update([u8::from(self.restored_setup)]);
        digest.update(self.kernel_sha256);
        digest.update(self.kernel_bytes.to_be_bytes());
        digest.update(self.base_disk_sha256);
        digest.update(self.base_disk_bytes.to_be_bytes());
        digest.update((self.layer_digests.len() as u64).to_be_bytes());
        for (layer, bytes) in self.layer_digests.iter().zip(&self.layer_sizes) {
            digest.update(layer);
            digest.update(bytes.to_be_bytes());
        }
        digest.update((self.devices.len() as u64).to_be_bytes());
        for device in &self.devices {
            match device {
                Device::Kernel { .. } => digest.update([KERNEL_DEVICE_TAG]),
                Device::BaseDisk { read_only, .. } => {
                    digest.update([BASE_DEVICE_TAG, u8::from(*read_only)]);
                }
                Device::ScratchDisk { read_only, .. } => {
                    digest.update([SCRATCH_DEVICE_TAG, u8::from(*read_only)]);
                }
                Device::LayerDisk { read_only, .. } => {
                    digest.update([LAYER_DEVICE_TAG, u8::from(*read_only)]);
                }
                Device::Share { guest_tag, read_only, .. } => {
                    digest.update([SHARE_DEVICE_TAG, u8::from(*read_only)]);
                    digest.update(guest_tag.as_bytes());
                }
                Device::Vsock { guest_cid, relay_port } => {
                    digest.update([VSOCK_DEVICE_TAG]);
                    digest.update(guest_cid.to_be_bytes());
                    digest.update(relay_port.to_be_bytes());
                }
                Device::Console => digest.update([CONSOLE_DEVICE_TAG]),
            }
        }
        format!("{:x}", digest.finalize())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VmStartKind {
    ColdBoot,
    ColdBootFallback(SnapshotFallbackReason),
    Restore,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotFallbackReason {
    Unsupported,
    RestoredSetup,
    Invalid,
    IdentityBusy,
    CaptureFailed,
    TaskMaterial,
    RestoreFailed(RestoreFailureReason),
    SetupDiskMismatch,
    BlankScratchDigestMismatch,
}

pub(crate) fn disk_digest(
    file: &File,
    session_id: &MicroVmSessionId,
) -> Result<[u8; SHA256_BYTES]> {
    sparse_digest_with_reads(file, session_id).map(|(digest, _)| digest)
}

fn sparse_digest_with_reads(
    file: &File,
    session_id: &MicroVmSessionId,
) -> Result<([u8; SHA256_BYTES], u64)> {
    let failed = || Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: session_id.clone(),
        cause: None,
    };
    let before = file.metadata().map_err(|_| failed())?;
    let length = before.len();
    let mut digest = Sha256::new();
    digest.update(SPARSE_DIGEST_DOMAIN);
    digest.update(length.to_be_bytes());
    let mut offset = 0_u64;
    let mut reads = 0_u64;
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    while offset < length {
        let start =
            unsafe { libc::lseek(file.as_raw_fd(), offset as libc::off_t, libc::SEEK_DATA) };
        if start < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENXIO) {
                break;
            }
            return Err(failed());
        }
        let end = unsafe { libc::lseek(file.as_raw_fd(), start, libc::SEEK_HOLE) };
        if end <= start {
            return Err(failed());
        }
        let boundary = (end as u64).min(length);
        let mut position = (start as u64 / HASH_BUFFER_BYTES as u64) * HASH_BUFFER_BYTES as u64;
        while position < boundary {
            let limit = (length - position).min(buffer.len() as u64) as usize;
            file.read_exact_at(&mut buffer[..limit], position).map_err(|_| failed())?;
            reads += 1;
            if buffer[..limit].iter().any(|byte| *byte != 0) {
                digest.update(position.to_be_bytes());
                digest.update((limit as u64).to_be_bytes());
                digest.update(&buffer[..limit]);
            }
            position += limit as u64;
        }
        offset = position;
    }
    let after = file.metadata().map_err(|_| failed())?;
    if before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.len() != after.len()
        || before.mtime() != after.mtime()
        || before.mtime_nsec() != after.mtime_nsec()
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
    {
        return Err(failed());
    }
    Ok((digest.finalize().into(), reads))
}

#[cfg(feature = "test-support")]
pub fn sparse_digest_for_test(
    file: &File,
    session_id: &MicroVmSessionId,
) -> Result<([u8; SHA256_BYTES], u64)> {
    sparse_digest_with_reads(file, session_id)
}

pub(crate) fn restore_scratch_source(plan: &DevicePlan) -> Result<()> {
    let (_, _, scratch) = plan.artifact_files();
    let invalid_pin = || Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: plan.session_id().clone(),
        cause: None,
    };
    let scratch_matches = disk_digest(scratch, plan.session_id())? == plan.scratch_digest();
    if plan.restored_setup() && scratch_matches {
        return Ok(());
    }
    if disk_digest(plan.scratch_source(), plan.session_id())? != plan.scratch_digest() {
        return Err(invalid_pin());
    }
    if scratch_matches {
        return Ok(());
    }
    let allocation = copy_sparse_preallocated(plan.scratch_source(), scratch, plan.session_id())?;
    plan.hold_scratch_allocation(allocation)?;
    if disk_digest(plan.scratch_source(), plan.session_id())? != plan.scratch_digest()
        || disk_digest(scratch, plan.session_id())? != plan.scratch_digest()
    {
        return Err(invalid_pin());
    }
    Ok(())
}

#[cfg(feature = "test-support")]
fn pin_scratch_source(
    source: &File,
    path: &Path,
    session_id: &MicroVmSessionId,
) -> Result<(File, [u8; SHA256_BYTES], bool)> {
    pin_scratch_source_with_observer(source, path, session_id, || Ok(()), None)
}

#[cfg(feature = "test-support")]
thread_local! {
    static SCRATCH_PIN_DIGEST_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-support")]
pub fn take_scratch_pin_digest_calls_for_test() -> u64 {
    SCRATCH_PIN_DIGEST_CALLS.with(|calls| calls.replace(0))
}

fn pin_scratch_source_with_observer<F>(
    source: &File,
    path: &Path,
    session_id: &MicroVmSessionId,
    observed: F,
    fresh_scratch: Option<&ScratchLayer>,
) -> Result<(File, [u8; SHA256_BYTES], bool)>
where
    F: FnOnce() -> Result<()>,
{
    let failed = || Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: session_id.clone(),
        cause: None,
    };
    let parent = path.parent().ok_or_else(failed)?;
    if let Some(scratch) = fresh_scratch
        && scratch.is_fresh_blank(source)?
    {
        let length = source.metadata().map_err(|_| failed())?.len();
        let zero_digest = blank_scratch_digest(length);
        observed()?;
        let pinned = tempfile::tempfile_in(parent).map_err(|_| failed())?;
        pinned.set_len(length).map_err(|_| failed())?;
        if !scratch.is_fresh_blank(source)? {
            return Err(failed());
        }
        return Ok((pinned, zero_digest, true));
    }
    #[cfg(feature = "test-support")]
    SCRATCH_PIN_DIGEST_CALLS.with(|calls| calls.set(calls.get() + 1));
    let original = disk_digest(source, session_id)?;
    observed()?;
    let length = source.metadata().map_err(|_| failed())?.len();
    let zero_digest = blank_scratch_digest(length);
    if original == zero_digest {
        let pinned = tempfile::tempfile_in(parent).map_err(|_| failed())?;
        pinned.set_len(length).map_err(|_| failed())?;
        if disk_digest(source, session_id)? != original {
            return Err(failed());
        }
        return Ok((pinned, original, true));
    }
    let pinned = tempfile::tempfile_in(parent).map_err(|_| failed())?;
    copy_sparse(source, &pinned, session_id)?;
    let digest = disk_digest(&pinned, session_id)?;
    if digest != original || disk_digest(source, session_id)? != original {
        return Err(failed());
    }
    Ok((pinned, digest, false))
}

fn blank_scratch_digest(length: u64) -> [u8; SHA256_BYTES] {
    let mut digest = Sha256::new();
    digest.update(SPARSE_DIGEST_DOMAIN);
    digest.update(length.to_be_bytes());
    digest.finalize().into()
}

#[cfg(feature = "test-support")]
pub fn pin_scratch_source_for_test(
    source: &File,
    path: &Path,
    session_id: &MicroVmSessionId,
) -> Result<(File, [u8; SHA256_BYTES], bool)> {
    pin_scratch_source(source, path, session_id)
}

#[cfg(feature = "test-support")]
pub fn pin_scratch_source_after_digest_for_test<F>(
    source: &File,
    path: &Path,
    session_id: &MicroVmSessionId,
    observed: F,
) -> Result<(File, [u8; SHA256_BYTES], bool)>
where
    F: FnOnce() -> Result<()>,
{
    pin_scratch_source_with_observer(source, path, session_id, observed, None)
}

#[cfg(feature = "test-support")]
pub fn pin_fresh_scratch_source_for_test<F>(
    source: &File,
    path: &Path,
    session_id: &MicroVmSessionId,
    scratch: &ScratchLayer,
    observed: F,
) -> Result<(File, [u8; SHA256_BYTES], bool)>
where
    F: FnOnce() -> Result<()>,
{
    pin_scratch_source_with_observer(source, path, session_id, observed, Some(scratch))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmStartTiming {
    pub kind: VmStartKind,
    pub elapsed: Duration,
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

pub(crate) fn verify_digest(
    file: &mut File,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    let invalid = || refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    if bytes == 0 {
        return Err(invalid());
    }
    let before = ArtifactIdentity::new(file, expected, bytes)?;
    let actual = read_bounded_sha256(file, bytes, bytes).map_err(|_| invalid())?;
    if actual.digest != expected || ArtifactIdentity::new(file, expected, bytes)? != before {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_plan_digest(
    file: &mut File,
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    verify_digest_cached(file, path, expected, bytes)
}

#[cfg(not(target_os = "macos"))]
fn verify_plan_digest(
    file: &mut File,
    _path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    verify_digest(file, expected, bytes)
}

#[cfg(target_os = "macos")]
#[derive(Eq, Hash, PartialEq)]
struct VerifiedArtifact {
    path: PathBuf,
    identity: ArtifactIdentity,
}

#[cfg(target_os = "macos")]
static VERIFIED_ARTIFACTS: OnceLock<Mutex<HashSet<VerifiedArtifact>>> = OnceLock::new();

#[cfg(target_os = "macos")]
pub(crate) fn verify_digest_cached(
    file: &mut File,
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<()> {
    let cache = VERIFIED_ARTIFACTS.get_or_init(|| Mutex::new(HashSet::new()));
    verify_digest_with_cache(cache, file, path, expected, bytes).map(|_| ())
}

#[cfg(target_os = "macos")]
fn verify_digest_with_cache(
    cache: &Mutex<HashSet<VerifiedArtifact>>,
    file: &mut File,
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<bool> {
    let invalid = || refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
    let identity = ArtifactIdentity::new(file, expected, bytes)?;
    let key = VerifiedArtifact { path: path.to_path_buf(), identity: identity.clone() };
    let hit = cache.lock().map_err(|_| invalid())?.contains(&key);
    if hit {
        if ArtifactIdentity::new(file, expected, bytes)? != identity {
            return Err(invalid());
        }
        return Ok(true);
    }
    verify_digest(file, expected, bytes)?;
    if ArtifactIdentity::new(file, expected, bytes)? != identity {
        return Err(invalid());
    }
    let mut entries = cache.lock().map_err(|_| invalid())?;
    if entries.len() >= VERIFIED_ARTIFACT_CACHE_LIMIT {
        entries.clear();
    }
    entries.insert(key);
    Ok(false)
}

#[cfg(all(target_os = "macos", feature = "test-support"))]
pub fn verify_digest_cache_for_test(
    file: &mut File,
    path: &Path,
    expected: [u8; SHA256_BYTES],
    bytes: u64,
) -> Result<bool> {
    let cache = VERIFIED_ARTIFACTS.get_or_init(|| Mutex::new(HashSet::new()));
    verify_digest_with_cache(cache, file, path, expected, bytes)
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ArtifactIdentity {
    dev: u64,
    ino: u64,
    bytes: u64,
    mode: u32,
    uid: u32,
    nlink: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
    digest: [u8; SHA256_BYTES],
}

impl ArtifactIdentity {
    pub(crate) fn new(file: &File, digest: [u8; SHA256_BYTES], bytes: u64) -> Result<Self> {
        let invalid = || refusal(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest);
        let metadata = file.metadata().map_err(|_| invalid())?;
        if !metadata.is_file() || metadata.len() != bytes {
            return Err(invalid());
        }
        Ok(Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            bytes,
            mode: metadata.mode(),
            uid: metadata.uid(),
            nlink: metadata.nlink(),
            mtime: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
            ctime: metadata.ctime(),
            ctime_nsec: metadata.ctime_nsec(),
            digest,
        })
    }
}

pub(crate) fn copy_sparse(
    source: &File,
    destination: &File,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    copy_sparse_inner(source, destination, session_id, false).map(drop)
}

fn copy_sparse_inner(
    source: &File,
    destination: &File,
    session_id: &MicroVmSessionId,
    preallocate: bool,
) -> Result<ScratchAllocation> {
    let failed = || Error::MicroVmFailed {
        stage: MicroVmStage::Boot,
        session_id: session_id.clone(),
        cause: None,
    };
    let length = source.metadata().map_err(|_| failed())?.len();
    destination.set_len(0).map_err(|_| failed())?;
    let allocation = if preallocate {
        allocate_scratch(destination, length, MicroVmStage::Boot)?
    } else {
        destination.set_len(length).map_err(|_| failed())?;
        ScratchAllocation::reserved()
    };
    let mut offset = 0_u64;
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    while offset < length {
        let start =
            unsafe { libc::lseek(source.as_raw_fd(), offset as libc::off_t, libc::SEEK_DATA) };
        if start < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENXIO) {
                break;
            }
            return Err(failed());
        }
        let end = unsafe { libc::lseek(source.as_raw_fd(), start, libc::SEEK_HOLE) };
        if end <= start {
            return Err(failed());
        }
        let mut position = start as u64;
        let boundary = (end as u64).min(length);
        while position < boundary {
            let limit = (boundary - position).min(HASH_BUFFER_BYTES as u64) as usize;
            let count = source.read_at(&mut buffer[..limit], position).map_err(|_| failed())?;
            if count == 0 {
                return Err(failed());
            }
            if buffer[..count].iter().any(|byte| *byte != 0) {
                let mut written = 0;
                while written < count {
                    let count_written = destination
                        .write_at(&buffer[written..count], position + written as u64)
                        .map_err(|_| failed())?;
                    if count_written == 0 {
                        return Err(failed());
                    }
                    written += count_written;
                }
            }
            position += count as u64;
        }
        offset = boundary;
    }
    destination.sync_all().map_err(|_| failed())?;
    Ok(allocation)
}

pub(crate) fn copy_sparse_preallocated(
    source: &File,
    destination: &File,
    session_id: &MicroVmSessionId,
) -> Result<ScratchAllocation> {
    copy_sparse_inner(source, destination, session_id, true)
}

#[cfg(feature = "test-support")]
pub fn copy_sparse_preallocated_for_test(
    source: &File,
    destination: &File,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    copy_sparse_preallocated(source, destination, session_id).map(drop)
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
    shared_types::microvm::host_guest_architecture()
        .ok_or_else(|| refusal(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture))
}

fn refusal(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

pub trait VmStream: Read + Write + Send + std::any::Any {
    fn as_any(&self) -> &dyn std::any::Any;
    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>>;
    fn shutdown_stream(&self) -> std::io::Result<()>;
}

fn shutdown_socket(descriptor: std::os::fd::RawFd) -> std::io::Result<()> {
    if unsafe { libc::shutdown(descriptor, libc::SHUT_RDWR) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::NotConnected { Ok(()) } else { Err(error) }
}

impl VmStream for std::fs::File {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        self.try_clone().map(|stream| Box::new(stream) as Box<dyn VmStream>)
    }

    fn shutdown_stream(&self) -> std::io::Result<()> {
        shutdown_socket(self.as_raw_fd())
    }
}

impl VmStream for std::os::unix::net::UnixStream {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        self.try_clone().map(|stream| Box::new(stream) as Box<dyn VmStream>)
    }

    fn shutdown_stream(&self) -> std::io::Result<()> {
        shutdown_socket(self.as_raw_fd())
    }
}

impl VmStream for std::io::Cursor<Vec<u8>> {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn try_clone_stream(&self) -> std::io::Result<Box<dyn VmStream>> {
        Ok(Box::new(self.clone()))
    }

    fn shutdown_stream(&self) -> std::io::Result<()> {
        Ok(())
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
    fn boot_trace(&self) -> Result<Option<BootTraceSnapshot>> {
        Ok(None)
    }
    fn record_boot_event(&self, _kind: BootTraceKind) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShareBinding {
    HeldDescriptor,
    GuestAttestation,
}

pub struct BackendHandle {
    inner: Box<dyn BackendDriver>,
    start_timing: Option<VmStartTiming>,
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
    pub fn boot_trace(&self) -> Result<Option<BootTraceSnapshot>> {
        self.inner.boot_trace()
    }
    pub fn record_boot_event(&self, kind: BootTraceKind) -> Result<()> {
        self.inner.record_boot_event(kind)
    }
    pub fn start_timing(&self) -> Option<VmStartTiming> {
        self.start_timing.clone()
    }
    pub fn from_driver(inner: Box<dyn BackendDriver>) -> Self {
        Self { inner, start_timing: None }
    }
    pub fn from_timed_driver(inner: Box<dyn BackendDriver>, timing: VmStartTiming) -> Self {
        Self { inner, start_timing: Some(timing) }
    }
}

#[cfg(target_os = "macos")]
pub fn check_macos_virtualization_entitlement() -> Result<()> {
    super::macos::check_virtualization_entitlement()
}

#[cfg(target_os = "macos")]
pub fn start_macos(plan: &DevicePlan, started: Instant) -> Result<BackendHandle> {
    super::macos::VzActor::start(plan, started)
}

#[cfg(target_os = "macos")]
pub fn stop_failed_macos_boot(session_id: &MicroVmSessionId) -> Result<bool> {
    super::macos::stop_failed_boot(session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn fail_macos_session_start_for_test(
    plan: &DevicePlan,
    started: Instant,
) -> Result<BackendHandle> {
    super::macos::VzActor::fail_after_session_start_for_test(plan, started)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn failed_macos_actor_active_for_test(session_id: &MicroVmSessionId) -> Result<bool> {
    super::macos::failed_boot_actor_active_for_test(session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_error_state_lifecycle_for_test(
    plan: &DevicePlan,
) -> Result<(GuestExit, bool, bool, bool)> {
    super::macos::VzActor::error_state_lifecycle_for_test(plan)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stage_macos_artifacts_for_test(
    plan: &DevicePlan,
) -> Result<(Arc<tempfile::TempDir>, super::overlay::StagedScratch, Vec<Device>)> {
    super::macos::stage_artifacts(plan)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn release_macos_staged_scratch_for_test(
    directory: &super::overlay::StagedScratch,
) -> Result<()> {
    directory.release()
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn release_macos_staged_scratch_for_restage_for_test(
    staged: &mut Option<super::overlay::StagedScratch>,
    session_id: &MicroVmSessionId,
) -> Result<()> {
    super::macos::release_staged_scratch_for_restage_for_test(staged, session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn restage_macos_after_failed_restore_for_test(
    plan: &DevicePlan,
    staged: &mut Option<super::overlay::StagedScratch>,
) -> Result<(Arc<tempfile::TempDir>, super::overlay::StagedScratch, Vec<Device>)> {
    super::macos::restage_after_failed_restore_for_test(plan, staged)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn prepare_macos_template_storage_for_test(
    plan: &DevicePlan,
    root: &Path,
    snapshot: &Path,
) -> Result<(tempfile::TempDir, File)> {
    super::macos::prepare_template_storage_for_test(plan, root, snapshot)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_machine_identifier_for_test(
    path: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Vec<u8>> {
    super::macos::machine_identifier_for_test(path, session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_session_identity_for_test(
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<(VmStartKind, Option<Vec<u8>>, Option<File>)> {
    super::macos::session_identity_for_test(snapshot, session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_save_restore_validation_failure_for_test(
    session_id: &MicroVmSessionId,
) -> Result<(bool, BootTraceSnapshot)> {
    super::macos::save_restore_validation_failure_for_test(session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_configured_machine_identifier_for_test(
    plan: &DevicePlan,
    path: &Path,
) -> Result<Vec<u8>> {
    super::macos::configured_machine_identifier_for_test(plan, path)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_configured_pinned_machine_identifier_for_test(
    plan: &DevicePlan,
    bytes: &[u8],
) -> Result<Vec<u8>> {
    super::macos::configured_pinned_machine_identifier_for_test(plan, bytes)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_cached_template_start_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<VmStartKind> {
    super::macos::cached_template_start_for_test(plan, snapshot)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_restore_devices_for_test(
    devices: Vec<Device>,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Vec<Device>> {
    super::macos::template_restore_devices_for_test(devices, snapshot, session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_snapshot_for_plan_for_test(plan: &DevicePlan) -> Result<Option<PathBuf>> {
    super::macos::snapshot_for_plan_for_test(plan)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_guest_boot_events_for_test(tail: &[u8]) -> Vec<shared_errors::GuestBootEvent> {
    super::macos::guest_boot_events_for_test(tail)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_boot_trace_for_test(
    session_id: &MicroVmSessionId,
    chunks: &[&[u8]],
) -> Result<BootTraceSnapshot> {
    super::macos::boot_trace_for_test(session_id, chunks)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_take_failed_boot_trace_for_test() -> std::io::Result<Option<BootTraceSnapshot>> {
    super::macos::take_failed_boot_trace_for_test()
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_fail_before_actor_for_test(plan: &DevicePlan, started: Instant) -> Result<()> {
    super::macos::VzActor::fail_before_actor_for_test(plan, started)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_configured_session_identity_for_test(plan: &DevicePlan) -> Result<Vec<u8>> {
    super::macos::VzActor::configured_session_identity_for_test(plan)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_failed_boot_trace_round_trip_for_test(
    session_id: &MicroVmSessionId,
    reason: RestoreFailureReason,
) -> Result<BootTraceSnapshot> {
    super::macos::failed_boot_trace_round_trip_for_test(session_id, reason)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_publication_lock_for_test(session_id: &MicroVmSessionId) -> Result<bool> {
    super::macos::template_publication_lock_for_test(session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_unpublished_share_cleanup_for_test(
    snapshot: &Path,
    capture_failed: bool,
) -> Result<VmStartKind> {
    super::macos::unpublished_share_cleanup_for_test(snapshot, capture_failed)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_failure_cache_for_test(
    session_id: &MicroVmSessionId,
    failed_key: &str,
    other_key: &str,
) -> Result<(usize, VmStartKind, VmStartKind, VmStartKind)> {
    super::macos::template_failure_cache_for_test(session_id, failed_key, other_key)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_published_after_failure_for_test(
    session_id: &MicroVmSessionId,
) -> Result<(usize, VmStartKind, VmStartKind)> {
    super::macos::template_published_after_failure_for_test(session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_cleanup_failure_for_test(
    session_id: &MicroVmSessionId,
    error: Error,
    expected_stage: MicroVmStage,
) -> Result<VmStartKind> {
    super::macos::template_cleanup_failure_for_test(session_id, error, expected_stage)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_restore_completion_for_test(
    session_id: &MicroVmSessionId,
    scenario: Option<RestoreFailureReason>,
) -> Result<(Result<Option<RestoreFailureReason>>, BootTraceSnapshot)> {
    super::macos::restore_completion_for_test(session_id, scenario)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_vm_terminal_for_test(state: objc2_virtualization::VZVirtualMachineState) -> bool {
    super::macos::vm_terminal_for_test(state)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_stop_virtual_machine_for_test(
    session_id: &MicroVmSessionId,
    grace: Duration,
    exit_timeout: Duration,
    state: impl FnMut() -> Result<objc2_virtualization::VZVirtualMachineState>,
    request_stop: impl FnOnce() -> Result<bool>,
    force_stop: impl FnOnce(Instant) -> Result<()>,
) -> Result<GuestExit> {
    super::macos::stop_virtual_machine(
        session_id,
        grace,
        exit_timeout,
        state,
        request_stop,
        force_stop,
    )
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_saved_state_cache_for_test(
    session_id: &MicroVmSessionId,
    failed_key: &str,
    other_key: &str,
    invalid_file: bool,
) -> Result<(usize, VmStartKind, VmStartKind, VmStartKind, bool)> {
    super::macos::template_saved_state_cache_for_test(
        session_id,
        failed_key,
        other_key,
        invalid_file,
    )
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_capture_concurrency_for_test(session_id: &MicroVmSessionId) -> Result<usize> {
    super::macos::template_capture_concurrency_for_test(session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_capture_issue_for_test(path: &Path) -> Result<Option<TemplateCaptureIssue>> {
    super::macos::template_capture_issue_for_test(path)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn finalize_macos_template_capture_for_test(
    scratch: super::overlay::StagedScratch,
    pending: &Path,
    session_id: &MicroVmSessionId,
) -> Result<Option<TemplateCaptureIssue>> {
    super::macos::finalize_template_capture_for_test(scratch, pending, session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_virtualization_entitlement_enabled_for_test(document: &[u8]) -> bool {
    super::macos::virtualization_entitlement_enabled(document)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_signed_virtualization_entitlement_enabled_for_test(
    verified: bool,
    displayed: bool,
    document: &[u8],
) -> bool {
    super::macos::signed_virtualization_entitlement_enabled(verified, displayed, document)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_vz_error_detail_for_test(value: &str) -> Option<String> {
    super::macos::vz_error_detail_for_test(value)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_guest_ready_failure_for_test(
    tail: &[u8],
    stopped: bool,
    state_error: bool,
    timed_out: bool,
) -> Option<shared_errors::MicroVmFailureCause> {
    super::macos::guest_ready_failure_for_test(tail, stopped, state_error, timed_out)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stage_macos_template_artifacts_for_test(
    plan: &DevicePlan,
    pending: &Path,
    snapshot: &Path,
    scratch: &File,
) -> Result<(Arc<tempfile::TempDir>, super::overlay::StagedScratch, Vec<Device>)> {
    super::macos::stage_template_artifacts_for_test(plan, pending, snapshot, scratch)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn publish_macos_template_for_test(
    pending: &Path,
    snapshot: &Path,
    session_id: &MicroVmSessionId,
) -> Result<VmStartKind> {
    super::macos::publish_template_for_test(pending, snapshot, session_id)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn prepare_macos_session_artifacts_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<(VmStartKind, Vec<Device>)> {
    super::macos::prepare_session_artifacts_for_test(plan, snapshot)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn prepare_macos_launch_scratch_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<VmStartKind> {
    super::macos::prepare_launch_scratch_for_test(plan, snapshot)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn macos_template_setup_kind_for_test(
    plan: &DevicePlan,
    snapshot: &Path,
) -> Result<VmStartKind> {
    super::macos::template_setup_kind_for_test(plan, snapshot)
}

#[cfg(target_os = "linux")]
pub fn start_linux(
    plan: &DevicePlan,
    sidecars: &super::linux::LinuxSidecars,
    runtime_dir: &Path,
) -> Result<BackendHandle> {
    super::linux::LinuxBackend::start(plan, sidecars, runtime_dir)
}

use std::{
    fs::File,
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags, RenameFlags, open, openat, renameat_with};
use rustix::io::Errno;
use rustix::process::{
    Pid, PidfdFlags, Signal, WaitId, WaitIdOptions, pidfd_open, pidfd_send_signal, waitid,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::microvm::ResidueKind;
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
};
use shared_types::resource_trust::unwritable_by_others_directory;
use shared_types::{
    microvm::{GuestArchitecture, GuestExit},
    sidecar_manifest::{
        MAX_SIDECAR_MANIFEST_BYTES, SidecarArchitecture, SidecarBinary, SidecarName,
        decode_sidecar_manifest,
    },
};
use url::Url;

use super::backend::{
    BackendDriver, BackendHandle, ConsoleTail, Device, DevicePlan, GuestExitFuture,
    KERNEL_COMMAND_LINE, LinuxApiStatusFailure, LinuxApiTransportCause, LinuxApiTransportStage,
    LinuxRestoreOperation, RestoreFailureReason, ShareBinding, SnapshotFallbackReason, VmStartKind,
    VmStartTiming, VmStream, copy_sparse, disk_digest, restore_scratch_source,
};

const MANIFEST: &str = "manifest.json";
const CLOUD_HYPERVISOR: &str = "cloud-hypervisor";
const VIRTIOFSD: &str = "virtiofsd";
const VIRTIO_DIRECT_IO_FLAG: &str = "--allow-direct-io";
const VIRTIO_SOCKET: &str = "virtiofs.sock";
const VIRTIO_PID_LOCK_SUFFIX: &str = ".pid";
const VSOCK_SOCKET: &str = "vsock.sock";
const API_SOCKET: &str = "api.sock";
const CONSOLE_EVENT_CAPACITY: usize = 1;
const SNAPSHOT_ROOT: &str = "snapshots";
const SNAPSHOT_DATA: &str = "snapshot";
const SNAPSHOT_SCRATCH: &str = "scratch.raw";
const SNAPSHOT_SHARE: &str = "empty-share";
const SNAPSHOT_CONFIG: &str = "config.json";
const SNAPSHOT_STATE: &str = "state.json";
const SNAPSHOT_MEMORY: &str = "memory-ranges";
const RESTORE_DIRECTORY: &str = "restore";
const SNAPSHOT_PAUSE_REQUEST: &[u8] =
    b"PUT /api/v1/vm.pause HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n";
const SNAPSHOT_RESUME_REQUEST: &[u8] =
    b"PUT /api/v1/vm.resume HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
const SNAPSHOT_SUCCESS: &[u8] = b"HTTP/1.1 204 ";
const FS_HOTPLUG_SUCCESS: &[u8] = b"HTTP/1.1 200 ";
const SNAPSHOT_REQUEST_PATH: &str = "/api/v1/vm.snapshot";
const FS_HOTPLUG_REQUEST_PATH: &str = "/api/v1/vm.add-fs";
const SNAPSHOT_CONTENT_TYPE: &str = "application/json";
const SNAPSHOT_LINUX_CONFIG_DOMAIN: &[u8] = b"gitvane-cloud-hypervisor-layout-v5\0";
const RAW_DISK_OPTIONS: &str = "image_type=raw,sparse=off";
const RAW_DISK_CONFIG_TYPE: &str = "Raw";
const SCRATCH_DISK_IO_OPTIONS: &str = "readonly=off,_disable_io_uring=on,_disable_aio=on";
const SCRATCH_DISK_INDEX: usize = 1;
const SNAPSHOT_DIRECTORY_MODE: u32 = 0o700;
const SNAPSHOT_FILE_MODE: u32 = 0o600;
const TEMPLATE_READY_MARKER: &[u8] = b"gitvane-init: awaiting worktree virtiofs";
const KVM_DEVICE: &str = "/dev/kvm";
const RUNTIME_MODE: u32 = 0o700;
const UNTRUSTED_MODE_BITS: u32 = 0o077;
const NON_ROOT_WRITE_BITS: u32 = 0o022;
const ROOT_UID: u32 = 0;
const SINGLE_LINK: u64 = 1;
const FIRST_NON_STD_FD: u32 = 3;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const BOOT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_STOP_GRACE: Duration = Duration::from_secs(60);
const FORCED_STOP_TIMEOUT: Duration = Duration::from_secs(5);
const EXIT_STATUS_SHIFT: u32 = 8;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const VSOCK_REPLY_BYTES: usize = 64;
const MAX_API_STATUS_BYTES: usize = 128;
const MAX_API_FAILURE_BYTES: u64 = 4096;
const API_FAILURE_READ_TIMEOUT: Duration = Duration::from_millis(500);
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 107;
pub const SESSION_DIRECTORY_ID_BYTES: usize = 24;
const MIN_SIGNALABLE_PID: i32 = 2;
const RNG_SOURCE: &str = "src=/dev/urandom";
const CHILD_PATH: &str = "/usr/bin:/bin";
const PROC_FD_PATH_PREFIX: &str = "/proc/self/fd/";
const PROC_UID_MAP: &str = "/proc/self/uid_map";
const INITIAL_UID_MAP: [&str; 3] = ["0", "0", "4294967295"];
const APPARMOR_ENABLED: &str = "/sys/module/apparmor/parameters/enabled";
const APPARMOR_ENABLED_VALUE: &str = "Y";
const APPARMOR_LABEL_BYTES: usize = 128;
const APPARMOR_CURRENT: &str = "/proc/self/attr/current";
const APPARMOR_PARENT_PROFILE: &str = "gitvane (enforce)";
const APPARMOR_CHANGE_PROFILE: &[u8] = b"/proc/self/attr/current\0";
const APPARMOR_CLOUD: &[u8] = b"changeprofile gitvane-cloud-hypervisor";
const APPARMOR_VIRTIO: &[u8] = b"changeprofile gitvane-virtiofsd";
const APPARMOR_CLOUD_CURRENT: &str = "gitvane-cloud-hypervisor (enforce)";
const APPARMOR_VIRTIO_CURRENT: &str = "gitvane-virtiofsd (enforce)";
pub const CHILD_APPARMOR_FAILURE_ERRNO: i32 = 0x4756_0001;
pub const CHILD_USER_NAMESPACE_FAILURE_ERRNO: i32 = 0x4756_0002;
pub const CHILD_SIDECAR_FAILURE_ERRNO: i32 = 0x4756_0003;
const CHILD_ISOLATION_FAILURE_ERRNO: i32 = 0x4756_0004;
const HELD_SHARE_PATH: &str = ".";
const VSOCK_OK_PREFIX: &[u8] = b"OK ";
const POWER_BUTTON_SUCCESS: &[u8] = b"HTTP/1.1 204 ";
const POWER_BUTTON_REQUEST: &[u8] =
    b"PUT /api/v1/vm.power-button HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n";

pub struct LinuxSidecars {
    architecture: SidecarArchitecture,
    directory: File,
    directory_path: PathBuf,
    cloud: File,
    virtiofsd: File,
    cloud_binary: SidecarBinary,
    virtiofsd_binary: SidecarBinary,
    owner_policy: SidecarOwnerPolicy,
}

#[derive(Clone, Copy)]
pub struct SidecarOwnerPolicy {
    file_owner: u32,
    manifest_owner: u32,
    trusted_fixture_directories: bool,
}

impl SidecarOwnerPolicy {
    const ROOT: Self =
        Self { file_owner: ROOT_UID, manifest_owner: ROOT_UID, trusted_fixture_directories: false };

    pub(crate) const fn root() -> Self {
        Self::ROOT
    }

    #[cfg(feature = "test-support")]
    pub fn trusted_fixture_owner(owner: u32) -> Self {
        Self { file_owner: owner, manifest_owner: owner, trusted_fixture_directories: true }
    }

    #[cfg(feature = "test-support")]
    pub fn trusted_fixture_directories(owner: u32) -> Self {
        Self { file_owner: ROOT_UID, manifest_owner: owner, trusted_fixture_directories: true }
    }

    fn root_owner_is_unwritable(caller_euid: u32, uid_map: &str) -> bool {
        caller_euid != ROOT_UID && uid_map.split_ascii_whitespace().eq(INITIAL_UID_MAP)
    }

    fn validate_root_caller(self, caller_euid: u32, uid_map: &str) -> Result<()> {
        if self.trusted_fixture_directories {
            return Ok(());
        }
        if !Self::root_owner_is_unwritable(caller_euid, uid_map) {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn validate_root_caller_for_test(caller_euid: u32, uid_map: &str) -> Result<()> {
        Self::ROOT.validate_root_caller(caller_euid, uid_map)
    }

    fn validate_caller(self) -> Result<()> {
        if self.trusted_fixture_directories {
            return Ok(());
        }
        let uid_map = std::fs::read_to_string(PROC_UID_MAP)
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
        self.validate_root_caller(unsafe { libc::geteuid() }, &uid_map)
    }

    fn accepts_directory(self, metadata: &std::fs::Metadata) -> bool {
        metadata.is_dir()
            && (metadata.uid() == ROOT_UID
                || (self.trusted_fixture_directories && metadata.uid() == self.manifest_owner))
            && (self.trusted_fixture_directories || unwritable_by_others_directory(metadata))
    }

    fn accepts_file(self, metadata: &std::fs::Metadata, name: &str) -> bool {
        let owner = if name == MANIFEST { self.manifest_owner } else { self.file_owner };
        metadata.uid() == owner && metadata.mode() & NON_ROOT_WRITE_BITS == 0
    }
}

impl LinuxSidecars {
    pub fn resolve(dir: &Path, arch: GuestArchitecture) -> Result<Self> {
        Self::resolve_with_owner_policy(dir, arch, SidecarOwnerPolicy::ROOT)
    }

    #[cfg(feature = "test-support")]
    pub fn resolve_with_trusted_owner(
        dir: &Path,
        arch: GuestArchitecture,
        owner_policy: SidecarOwnerPolicy,
    ) -> Result<Self> {
        Self::resolve_with_owner_policy(dir, arch, owner_policy)
    }

    pub(crate) fn resolve_with_owner_policy(
        dir: &Path,
        arch: GuestArchitecture,
        owner_policy: SidecarOwnerPolicy,
    ) -> Result<Self> {
        if !dir.is_absolute() {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar));
        }
        owner_policy.validate_caller()?;
        let expected = match arch {
            GuestArchitecture::Aarch64 => SidecarArchitecture::Aarch64Linux,
            GuestArchitecture::X86_64 => SidecarArchitecture::X86_64Linux,
        };
        let directory = open_sidecar_directory(dir, owner_policy)?;
        let directory_path = dir.to_path_buf();
        let opened = directory
            .metadata()
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        let visible = std::fs::metadata(&directory_path)
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        if !same_file(&opened, &visible) {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar));
        }
        let manifest = open_sidecar(&directory, MANIFEST, owner_policy)?;
        let mut bytes = Vec::new();
        manifest
            .take((MAX_SIDECAR_MANIFEST_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
        let decoded = decode_sidecar_manifest(&bytes, expected)
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
        let (cloud, _) =
            verify_sidecar(&directory, CLOUD_HYPERVISOR, &decoded.binaries()[0], owner_policy)?;
        let (virtiofsd, _) =
            verify_sidecar(&directory, VIRTIOFSD, &decoded.binaries()[1], owner_policy)?;
        Ok(Self {
            architecture: expected,
            directory,
            directory_path,
            cloud,
            virtiofsd,
            cloud_binary: decoded.binaries()[0].clone(),
            virtiofsd_binary: decoded.binaries()[1].clone(),
            owner_policy,
        })
    }

    pub fn command(&self, name: SidecarName) -> Result<(Command, File)> {
        self.owner_policy.validate_caller()?;
        let (basename, pinned, expected) = match name {
            SidecarName::CloudHypervisor => (CLOUD_HYPERVISOR, &self.cloud, &self.cloud_binary),
            SidecarName::Virtiofsd => (VIRTIOFSD, &self.virtiofsd, &self.virtiofsd_binary),
        };
        let path = self.directory_path.join(basename);
        let (current, expected_stamp) =
            verify_sidecar(&self.directory, basename, expected, self.owner_policy)?;
        let metadata = |result: io::Result<std::fs::Metadata>| {
            result
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))
        };
        let directory = metadata(self.directory.metadata())?;
        let visible_directory = metadata(std::fs::metadata(&self.directory_path))?;
        let pinned = metadata(pinned.metadata())?;
        let current_metadata = metadata(current.metadata())?;
        let visible = metadata(std::fs::symlink_metadata(&path))?;
        if !same_file(&directory, &visible_directory)
            || !same_file(&pinned, &current_metadata)
            || !same_file(&current_metadata, &visible)
            || SidecarStamp::from_metadata(&current_metadata)? != expected_stamp
        {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
        }
        let descriptor = current.as_raw_fd();
        let owner_policy = self.owner_policy;
        let mut command = Command::new(format!("{PROC_FD_PATH_PREFIX}{descriptor}"));
        unsafe {
            command.pre_exec(move || {
                let mut actual: libc::stat = std::mem::zeroed();
                if libc::fstat(descriptor, &mut actual) != 0
                    || !expected_stamp.matches(&actual, owner_policy)
                {
                    return Err(io::Error::from_raw_os_error(CHILD_SIDECAR_FAILURE_ERRNO));
                }
                Ok(())
            });
        }
        Ok((command, current))
    }

    pub fn snapshot_key(&self, plan: &DevicePlan) -> String {
        let mut digest = Sha256::new();
        digest.update(SNAPSHOT_LINUX_CONFIG_DOMAIN);
        digest.update(plan.snapshot_key().as_bytes());
        digest.update(self.cloud_binary.sha256().as_bytes());
        digest.update(self.virtiofsd_binary.sha256().as_bytes());
        format!("{:x}", digest.finalize())
    }
}

fn same_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[derive(PartialEq, Eq)]
struct SidecarStamp {
    device: u64,
    inode: u64,
    size: i64,
    mode: u32,
    owner: u32,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    changed_seconds: i64,
    changed_nanoseconds: i64,
}

impl SidecarStamp {
    fn from_metadata(metadata: &std::fs::Metadata) -> Result<Self> {
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: i64::try_from(metadata.len()).map_err(|_| {
                refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch)
            })?,
            mode: metadata.mode(),
            owner: metadata.uid(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        })
    }

    fn matches(&self, actual: &libc::stat, owner_policy: SidecarOwnerPolicy) -> bool {
        self.device == actual.st_dev
            && self.inode == actual.st_ino
            && self.size == actual.st_size
            && self.mode == actual.st_mode
            && self.owner == actual.st_uid
            && self.modified_seconds == actual.st_mtime
            && self.modified_nanoseconds == actual.st_mtime_nsec
            && self.changed_seconds == actual.st_ctime
            && self.changed_nanoseconds == actual.st_ctime_nsec
            && actual.st_mode & NON_ROOT_WRITE_BITS == 0
            && actual.st_uid == owner_policy.file_owner
    }
}

fn open_sidecar_directory(path: &Path, owner_policy: SidecarOwnerPolicy) -> Result<File> {
    let mut directory = File::from(
        open(Path::new("/"), OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW, Mode::empty())
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?,
    );
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                let metadata = directory.metadata().map_err(|_| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch)
                })?;
                if !owner_policy.accepts_directory(&metadata) {
                    return Err(refused(
                        MicroVmStage::Artifact,
                        MicroVmRefusal::SidecarDigestMismatch,
                    ));
                }
                directory = File::from(
                    openat(
                        &directory,
                        name,
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                        Mode::empty(),
                    )
                    .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?,
                );
            }
            _ => return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar)),
        }
    }
    let metadata = directory
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
    if !owner_policy.accepts_directory(&metadata) {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
    }
    Ok(directory)
}

fn open_sidecar(directory: &File, name: &str, owner_policy: SidecarOwnerPolicy) -> Result<File> {
    let fd =
        openat(directory, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
    let file = File::from(fd);
    let metadata = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
    if !metadata.is_file()
        || (metadata.nlink() != SINGLE_LINK && metadata.uid() != ROOT_UID)
        || !owner_policy.accepts_file(&metadata, name)
    {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
    }
    Ok(file)
}

fn verify_sidecar(
    directory: &File,
    name: &str,
    expected: &shared_types::sidecar_manifest::SidecarBinary,
    owner_policy: SidecarOwnerPolicy,
) -> Result<(File, SidecarStamp)> {
    let mut file = open_sidecar(directory, name, owner_policy)?;
    let length = expected.byte_length();
    let metadata = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
    if metadata.len() != length || !owner_policy.accepts_file(&metadata, name) {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
    }
    let stamp = SidecarStamp::from_metadata(&metadata)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut copied = 0_u64;
    while copied < length {
        let remaining = (length - copied).min(HASH_BUFFER_BYTES as u64) as usize;
        let count = file
            .read(&mut buffer[..remaining])
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
        if count == 0 {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
        }
        hasher.update(&buffer[..count]);
        copied += count as u64;
    }
    let mut extra = [0_u8; 1];
    if file
        .read(&mut extra)
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?
        != 0
        || format!("{:x}", hasher.finalize()) != expected.sha256()
    {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
    }
    let after = file
        .metadata()
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
    if SidecarStamp::from_metadata(&after)? != stamp {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch));
    }
    Ok((file, stamp))
}

pub trait LinuxHost: Send + Sync {
    fn check_architecture(&self, plan: &DevicePlan) -> Result<()>;
    fn check_kvm(&self) -> Result<()>;
    fn check_user_namespace(&self) -> Result<()>;
    fn apparmor_enabled(&self) -> Result<bool>;
    fn current_apparmor_label(&self) -> Result<String>;
    fn enter_user_namespace(&self) -> bool;
    fn require_apparmor_profile(&self, profile: &'static [u8]) -> Result<bool>;
    fn child_close_range(&self) -> ChildCloseRange {
        ChildCloseRange::System
    }
    fn child_profile(&self, profile: &'static [u8]) -> &'static [u8] {
        profile
    }
    fn runtime_child_lock(&self) -> Option<&File> {
        None
    }
}

pub fn check_pidfd_support() -> Result<()> {
    let denied = || refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation);
    let fd = pidfd_open(rustix::process::getpid(), PidfdFlags::empty()).map_err(|_| denied())?;
    match waitid(WaitId::PidFd(fd.as_fd()), WaitIdOptions::EXITED | WaitIdOptions::NOHANG) {
        Err(Errno::CHILD) => Ok(()),
        _ => Err(denied()),
    }
}

pub struct RealLinuxHost;

impl LinuxHost for RealLinuxHost {
    fn check_architecture(&self, _plan: &DevicePlan) -> Result<()> {
        Ok(())
    }

    fn check_kvm(&self) -> Result<()> {
        open(Path::new(KVM_DEVICE), OFlags::RDWR | OFlags::NOFOLLOW, Mode::empty())
            .map(|_| ())
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::MissingKvm))
    }

    fn check_user_namespace(&self) -> Result<()> {
        check_host_child(
            libc::CLONE_NEWUSER | libc::CLONE_FILES,
            MicroVmRefusal::UserNamespaceDenied,
            || true,
        )
    }

    fn enter_user_namespace(&self) -> bool {
        true
    }

    fn apparmor_enabled(&self) -> Result<bool> {
        match std::fs::read_to_string(APPARMOR_ENABLED) {
            Ok(enabled) if enabled.trim_end() == APPARMOR_ENABLED_VALUE => Ok(true),
            Ok(_) | Err(_) => {
                Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))
            }
        }
    }

    fn current_apparmor_label(&self) -> Result<String> {
        std::fs::read_to_string(APPARMOR_CURRENT)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))
    }

    fn require_apparmor_profile(&self, profile: &'static [u8]) -> Result<bool> {
        let expected = match profile {
            APPARMOR_VIRTIO => APPARMOR_VIRTIO_CURRENT,
            APPARMOR_CLOUD => APPARMOR_CLOUD_CURRENT,
            _ => {
                return Err(refused(
                    MicroVmStage::Preflight,
                    MicroVmRefusal::InsufficientIsolation,
                ));
            }
        };
        check_host_child(0, MicroVmRefusal::InsufficientIsolation, || {
            if write_proc(APPARMOR_CHANGE_PROFILE, profile).is_err() {
                return false;
            }
            let descriptor = unsafe {
                libc::open(
                    APPARMOR_CHANGE_PROFILE.as_ptr().cast(),
                    libc::O_RDONLY | libc::O_CLOEXEC,
                )
            };
            if descriptor < 0 {
                return false;
            }
            let mut label = [0_u8; APPARMOR_LABEL_BYTES];
            let count = unsafe { libc::read(descriptor, label.as_mut_ptr().cast(), label.len()) };
            let closed = unsafe { libc::close(descriptor) };
            count > 0
                && closed == 0
                && label[..count as usize].trim_ascii_end() == expected.as_bytes()
        })?;
        Ok(true)
    }

    fn runtime_child_lock(&self) -> Option<&File> {
        super::inherited_lock::runtime_child_lock()
    }
}

fn check_host_child(
    flags: i32,
    reason: MicroVmRefusal,
    child: impl FnOnce() -> bool,
) -> Result<()> {
    let denied = || refused(MicroVmStage::Preflight, reason);
    let unused = std::ptr::null_mut::<libc::c_void>();
    // see NGG-2650
    let pid = libc::pid_t::try_from(unsafe {
        libc::syscall(
            libc::SYS_clone,
            libc::c_long::from(flags | libc::SIGCHLD),
            unused,
            unused,
            unused,
            unused,
        )
    })
    .map_err(|_| denied())?;
    if pid < 0 {
        return Err(denied());
    }
    if pid == 0 {
        unsafe { libc::_exit(i32::from(!child())) };
    }
    let mut status = 0;
    if unsafe { libc::waitpid(pid, &mut status, 0) } != pid
        || !libc::WIFEXITED(status)
        || libc::WEXITSTATUS(status) != 0
    {
        return Err(denied());
    }
    Ok(())
}

fn require_parent_profile(label: &str) -> Result<()> {
    if label.trim_end() != APPARMOR_PARENT_PROFILE {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    Ok(())
}

pub fn check_apparmor(host: &dyn LinuxHost) -> Result<(bool, bool)> {
    if !host.apparmor_enabled()? {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    require_parent_profile(&host.current_apparmor_label()?)?;
    Ok((
        host.require_apparmor_profile(APPARMOR_VIRTIO)?,
        host.require_apparmor_profile(APPARMOR_CLOUD)?,
    ))
}

pub struct LinuxBackend;

impl LinuxBackend {
    pub fn start(
        plan: &DevicePlan,
        sidecars: &LinuxSidecars,
        runtime_dir: &Path,
    ) -> Result<BackendHandle> {
        Self::start_with_host(plan, sidecars, runtime_dir, &RealLinuxHost)
    }

    pub fn start_with_host(
        plan: &DevicePlan,
        sidecars: &LinuxSidecars,
        runtime_dir: &Path,
        host: &dyn LinuxHost,
    ) -> Result<BackendHandle> {
        let started = Instant::now();
        if sidecars.architecture != host_sidecar_architecture()? {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        host.check_architecture(plan)?;
        let (virtio_profile_required, vm_profile_required) = check_apparmor(host)?;
        check_pidfd_support()?;
        host.check_kvm()?;
        host.check_user_namespace()?;
        let session_id = plan.session_id().clone();
        let directory_name = session_id
            .as_str()
            .get(..SESSION_DIRECTORY_ID_BYTES)
            .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidSessionId))?;
        let snapshot = if let Some(reason) = plan.snapshot_bar() {
            restore_scratch_source(plan)?;
            SnapshotDecision::Fallback(reason)
        } else if cfg!(target_arch = "aarch64") {
            SnapshotDecision::Fallback(SnapshotFallbackReason::Unsupported)
        } else {
            prepare_snapshot(
                plan,
                sidecars,
                runtime_dir,
                host,
                virtio_profile_required,
                vm_profile_required,
            )?
        };
        let snapshot = match snapshot {
            SnapshotDecision::Ready { path, .. } if !snapshot_setup_matches(plan, &path)? => {
                SnapshotDecision::Fallback(plan.scratch_mismatch_reason())
            }
            decision => decision,
        };
        let directory = private_runtime_dir(runtime_dir, directory_name, &session_id)?;
        let mut driver = LinuxDriver {
            session_id: session_id.clone(),
            console_tail: Arc::new(ConsoleTail::new(session_id.clone())),
            restore_failure: None,
            output_readers: Mutex::new(Vec::new()),
            console_events: console_events(),
            paths: SocketPaths::new(&directory),
            directory,
            state: Mutex::new(Children { vm: None, virtiofsd: None, exit: None, stopped: None }),
        };
        let environment =
            LaunchEnvironment { sidecars, host, virtio_profile_required, vm_profile_required };
        let result =
            driver.launch(plan, plan.share_file(), snapshot.path(), None, false, &environment);
        let kind = match result {
            Ok(()) => snapshot.start_kind(),
            Err(error) => {
                if snapshot.path().is_none() || matches!(error, Error::MicroVmRefused { .. }) {
                    driver.cleanup(Duration::ZERO, false)?;
                    return Err(error);
                }
                let restore_failure = driver.restore_failure(&error);
                driver.cleanup(Duration::ZERO, false)?;
                let restore_failure = restore_failure?;
                let previous_console = driver.console_after_cleanup()?;
                super::backend::restore_scratch_source(plan)?;
                let directory = private_runtime_dir(runtime_dir, directory_name, &session_id)?;
                let console_tail = Arc::new(ConsoleTail::new(session_id.clone()));
                console_tail.record(&previous_console)?;
                driver = LinuxDriver {
                    session_id,
                    console_tail,
                    restore_failure: None,
                    output_readers: Mutex::new(Vec::new()),
                    console_events: console_events(),
                    paths: SocketPaths::new(&directory),
                    directory,
                    state: Mutex::new(Children {
                        vm: None,
                        virtiofsd: None,
                        exit: None,
                        stopped: None,
                    }),
                };
                let cold = driver.launch(plan, plan.share_file(), None, None, false, &environment);
                if let Err(cold_error) = cold {
                    driver.cleanup(Duration::ZERO, false)?;
                    return Err(cold_error);
                }
                VmStartKind::ColdBootFallback(SnapshotFallbackReason::RestoreFailed(
                    restore_failure,
                ))
            }
        };
        Ok(BackendHandle::from_timed_driver(
            Box::new(driver),
            VmStartTiming { kind, elapsed: started.elapsed() },
        ))
    }
}

fn host_sidecar_architecture() -> Result<SidecarArchitecture> {
    #[cfg(target_arch = "aarch64")]
    {
        Ok(SidecarArchitecture::Aarch64Linux)
    }
    #[cfg(target_arch = "x86_64")]
    {
        Ok(SidecarArchitecture::X86_64Linux)
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        Err(refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture))
    }
}

fn private_runtime_dir(root: &Path, name: &str, session: &MicroVmSessionId) -> Result<PathBuf> {
    let path = root.join(name);
    if !root.is_absolute() {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    if [VIRTIO_SOCKET, VSOCK_SOCKET, API_SOCKET].iter().any(|name| {
        path.join(name).as_os_str().as_encoded_bytes().len() > MAX_UNIX_SOCKET_PATH_BYTES
    }) {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::SocketPathTooLong));
    }
    let parent = open(root, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW, Mode::empty())
        .map(File::from)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))?;
    let metadata = parent.metadata().map_err(|_| failed(MicroVmStage::Preflight, session))?;
    if metadata.mode() & UNTRUSTED_MODE_BITS != 0 || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    rustix::fs::mkdirat(&parent, name, Mode::from_raw_mode(RUNTIME_MODE))
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))?;
    let directory =
        open(&path, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW, Mode::empty())
            .map(File::from)
            .map_err(|_| failed(MicroVmStage::Preflight, session))?;
    let created = directory.metadata().map_err(|_| failed(MicroVmStage::Preflight, session))?;
    if created.mode() & 0o777 != RUNTIME_MODE || created.uid() != unsafe { libc::geteuid() } {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    Ok(path)
}

enum SnapshotDecision {
    Ready { path: PathBuf },
    Fallback(SnapshotFallbackReason),
}

impl SnapshotDecision {
    fn path(&self) -> Option<&Path> {
        match self {
            Self::Ready { path, .. } => Some(path),
            Self::Fallback(_) => None,
        }
    }

    fn start_kind(&self) -> VmStartKind {
        match self {
            Self::Ready { .. } => VmStartKind::Restore,
            Self::Fallback(reason) => VmStartKind::ColdBootFallback(reason.clone()),
        }
    }
}

#[derive(Clone, Copy)]
struct LaunchEnvironment<'a> {
    sidecars: &'a LinuxSidecars,
    host: &'a dyn LinuxHost,
    virtio_profile_required: bool,
    vm_profile_required: bool,
}

fn prepare_snapshot(
    plan: &DevicePlan,
    sidecars: &LinuxSidecars,
    runtime_dir: &Path,
    host: &dyn LinuxHost,
    virtio_profile_required: bool,
    vm_profile_required: bool,
) -> Result<SnapshotDecision> {
    let runtime =
        open(runtime_dir, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW, Mode::empty())
            .map(File::from)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))?;
    let runtime_metadata =
        runtime.metadata().map_err(|_| failed(MicroVmStage::Preflight, plan.session_id()))?;
    if runtime_metadata.mode() & UNTRUSTED_MODE_BITS != 0
        || runtime_metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    let root = runtime_dir.join(SNAPSHOT_ROOT);
    match std::fs::DirBuilder::new().mode(SNAPSHOT_DIRECTORY_MODE).create(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
        }
    }
    let metadata = std::fs::symlink_metadata(&root)
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
    {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    let key = sidecars.snapshot_key(plan);
    let cache = root.join(&key);
    let cache_present = match std::fs::symlink_metadata(&cache) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => return Err(failed(MicroVmStage::Boot, plan.session_id())),
    };
    if cache_present {
        return if snapshot_files_valid(&cache, plan.session_id())? {
            Ok(SnapshotDecision::Ready { path: cache.join(SNAPSHOT_DATA) })
        } else {
            Ok(SnapshotDecision::Fallback(SnapshotFallbackReason::Invalid))
        };
    }
    let template_dir = tempfile::Builder::new()
        .prefix("template-")
        .permissions(std::fs::Permissions::from_mode(SNAPSHOT_DIRECTORY_MODE))
        .tempdir_in(runtime_dir)
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    if [VIRTIO_SOCKET, VSOCK_SOCKET, API_SOCKET].iter().any(|name| {
        template_dir.path().join(name).as_os_str().as_encoded_bytes().len()
            > MAX_UNIX_SOCKET_PATH_BYTES
    }) {
        return Ok(SnapshotDecision::Fallback(SnapshotFallbackReason::Unsupported));
    }
    let share_path = template_dir.path().join(SNAPSHOT_SHARE);
    std::fs::DirBuilder::new()
        .mode(SNAPSHOT_DIRECTORY_MODE)
        .create(&share_path)
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    let share =
        File::open(&share_path).map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    let pending = tempfile::Builder::new()
        .prefix("snapshot-")
        .permissions(std::fs::Permissions::from_mode(SNAPSHOT_DIRECTORY_MODE))
        .tempdir_in(&root)
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    let pristine_scratch = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(SNAPSHOT_FILE_MODE)
        .open(pending.path().join(SNAPSHOT_SCRATCH))
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    pristine_scratch
        .set_len(plan.scratch_bytes())
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    copy_sparse(plan.scratch_source(), &pristine_scratch, plan.session_id())?;
    if disk_digest(&pristine_scratch, plan.session_id())? != plan.scratch_digest() {
        return Ok(SnapshotDecision::Fallback(plan.scratch_mismatch_reason()));
    }
    let mut template = LinuxDriver {
        session_id: plan.session_id().clone(),
        console_tail: Arc::new(ConsoleTail::new(plan.session_id().clone())),
        restore_failure: None,
        output_readers: Mutex::new(Vec::new()),
        console_events: console_events(),
        paths: SocketPaths::new(template_dir.path()),
        directory: template_dir.path().to_path_buf(),
        state: Mutex::new(Children { vm: None, virtiofsd: None, exit: None, stopped: None }),
    };
    let environment =
        LaunchEnvironment { sidecars, host, virtio_profile_required, vm_profile_required };
    if let Err(error) =
        template.launch(plan, &share, None, Some(&pristine_scratch), true, &environment)
    {
        if template.cleanup(Duration::ZERO, false).is_err() {
            let _residue_dir = template_dir.keep();
        }
        return Err(error);
    }
    let captured = (|| -> Result<Option<SnapshotFallbackReason>> {
        template.await_template_ready()?;
        match send_api_request(
            &template.paths.api,
            SNAPSHOT_PAUSE_REQUEST,
            plan.session_id(),
            SNAPSHOT_SUCCESS,
            None,
            None,
        ) {
            Ok(()) => {}
            Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. }) => {
                return Ok(Some(SnapshotFallbackReason::CaptureFailed));
            }
            Err(error) => return Err(error),
        }
        let destination = pending.path().join(SNAPSHOT_DATA);
        std::fs::DirBuilder::new()
            .mode(SNAPSHOT_DIRECTORY_MODE)
            .create(&destination)
            .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
        let body = serde_json::to_vec(&serde_json::json!({
            "destination_url": snapshot_url(&destination, plan.session_id())?
        }))
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
        match send_snapshot_request(&template.paths.api, &body, plan.session_id()) {
            Ok(()) => {}
            Err(Error::MicroVmFailed { stage: MicroVmStage::Boot, .. }) => {
                return Ok(Some(SnapshotFallbackReason::CaptureFailed));
            }
            Err(error) => return Err(error),
        }
        std::fs::set_permissions(
            &destination,
            std::fs::Permissions::from_mode(SNAPSHOT_DIRECTORY_MODE),
        )
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
        for name in [SNAPSHOT_CONFIG, SNAPSHOT_STATE, SNAPSHOT_MEMORY] {
            std::fs::set_permissions(
                destination.join(name),
                std::fs::Permissions::from_mode(SNAPSHOT_FILE_MODE),
            )
            .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
        }
        if !snapshot_files_valid(pending.path(), plan.session_id())? {
            return Ok(Some(SnapshotFallbackReason::Invalid));
        }
        for path in [
            pending.path().join(SNAPSHOT_SCRATCH),
            pending.path().join(SNAPSHOT_DATA).join(SNAPSHOT_CONFIG),
            pending.path().join(SNAPSHOT_DATA).join(SNAPSHOT_STATE),
            pending.path().join(SNAPSHOT_DATA).join(SNAPSHOT_MEMORY),
        ] {
            if file_contains(&path, plan.session_id().as_str().as_bytes())? {
                return Ok(Some(SnapshotFallbackReason::TaskMaterial));
            }
        }
        Ok(None)
    })();
    template.cleanup(Duration::ZERO, false)?;
    match captured {
        Ok(None) => {}
        Ok(Some(reason)) => return Ok(SnapshotDecision::Fallback(reason)),
        Err(error) => return Err(error),
    }
    let pending_name =
        pending.path().file_name().ok_or_else(|| failed(MicroVmStage::Boot, plan.session_id()))?;
    let root_file = File::open(&root).map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    match renameat_with(&root_file, pending_name, &root_file, key.as_str(), RenameFlags::NOREPLACE)
    {
        Ok(()) => Ok(SnapshotDecision::Ready { path: cache.join(SNAPSHOT_DATA) }),
        Err(_) if snapshot_files_valid(&cache, plan.session_id())? => {
            Ok(SnapshotDecision::Ready { path: cache.join(SNAPSHOT_DATA) })
        }
        Err(_) => Err(failed(MicroVmStage::Boot, plan.session_id())),
    }
}

fn snapshot_files_valid(root: &Path, session: &MicroVmSessionId) -> Result<bool> {
    let data = root.join(SNAPSHOT_DATA);
    for directory in [root, data.as_path()] {
        let metadata = match std::fs::symlink_metadata(directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(failed(MicroVmStage::Boot, session)),
        };
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
        {
            return Ok(false);
        }
    }
    let files = [
        root.join(SNAPSHOT_SCRATCH),
        root.join(SNAPSHOT_DATA).join(SNAPSHOT_CONFIG),
        root.join(SNAPSHOT_DATA).join(SNAPSHOT_STATE),
        root.join(SNAPSHOT_DATA).join(SNAPSHOT_MEMORY),
    ];
    let expected = files.len();
    let mut checked = 0;
    for path in files {
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(failed(MicroVmStage::Boot, session)),
        };
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o777 != SNAPSHOT_FILE_MODE
            || metadata.nlink() != SINGLE_LINK
            || metadata.len() == 0
        {
            return Ok(false);
        }
        checked += 1;
    }
    Ok(checked == expected)
}

fn snapshot_setup_matches(plan: &DevicePlan, snapshot: &Path) -> Result<bool> {
    let cache = snapshot.parent().ok_or_else(|| failed(MicroVmStage::Boot, plan.session_id()))?;
    let image = File::open(cache.join(SNAPSHOT_SCRATCH))
        .map_err(|_| failed(MicroVmStage::Boot, plan.session_id()))?;
    Ok(disk_digest(&image, plan.session_id())? == plan.scratch_digest())
}

enum ApiFailure {
    Rejected { status: String, response: String },
    IncompleteStatus { status: String, cause: LinuxApiStatusFailure },
    Transport { stage: LinuxApiTransportStage, cause: LinuxApiTransportCause, detail: String },
}

impl ApiFailure {
    fn into_restore_reason(self, operation: LinuxRestoreOperation) -> RestoreFailureReason {
        match self {
            Self::Rejected { status, response } => {
                RestoreFailureReason::LinuxApiRejected { operation, status, response }
            }
            Self::IncompleteStatus { status, cause } => {
                RestoreFailureReason::LinuxApiStatusIncomplete { operation, status, cause }
            }
            Self::Transport { stage, cause, detail } => {
                RestoreFailureReason::LinuxApiTransportFailed { operation, stage, cause, detail }
            }
        }
    }
}

fn api_transport_cause(error: &io::Error) -> LinuxApiTransportCause {
    match error.kind() {
        io::ErrorKind::NotFound => LinuxApiTransportCause::NotFound,
        io::ErrorKind::PermissionDenied => LinuxApiTransportCause::PermissionDenied,
        io::ErrorKind::ConnectionRefused => LinuxApiTransportCause::ConnectionRefused,
        io::ErrorKind::ConnectionReset => LinuxApiTransportCause::ConnectionReset,
        io::ErrorKind::ConnectionAborted => LinuxApiTransportCause::ConnectionAborted,
        io::ErrorKind::BrokenPipe => LinuxApiTransportCause::BrokenPipe,
        io::ErrorKind::NotConnected => LinuxApiTransportCause::NotConnected,
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => LinuxApiTransportCause::Timeout,
        kind => LinuxApiTransportCause::Other(format!("{kind:?}")),
    }
}

fn capture_api_transport_failure(
    error: &io::Error,
    stage: LinuxApiTransportStage,
    tail: Option<&ConsoleTail>,
    capture: Option<&mut Option<ApiFailure>>,
) -> Result<()> {
    capture_api_failure(
        ApiFailure::Transport {
            stage,
            cause: api_transport_cause(error),
            detail: escaped_api_text(error.to_string().as_bytes()),
        },
        tail,
        capture,
    )
}

fn escaped_api_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().flat_map(char::escape_default).collect()
}

fn capture_api_failure(
    failure: ApiFailure,
    tail: Option<&ConsoleTail>,
    capture: Option<&mut Option<ApiFailure>>,
) -> Result<()> {
    let diagnostic = tail.map(|_| match &failure {
        ApiFailure::Rejected { status, response } => {
            format!("cloud-hypervisor API response: {status} {response}\n")
        }
        ApiFailure::IncompleteStatus { status, cause } => {
            format!("cloud-hypervisor API status incomplete: {cause:?} {status}\n")
        }
        ApiFailure::Transport { stage, cause, detail } => {
            format!("cloud-hypervisor API transport failure: {stage:?} {cause:?} {detail}\n")
        }
    });
    if let Some(capture) = capture {
        *capture = Some(failure);
    }
    if let Some((tail, diagnostic)) = tail.zip(diagnostic) {
        tail.record(diagnostic.as_bytes())?;
    }
    Ok(())
}

fn send_api_request(
    path: &Path,
    request: &[u8],
    session: &MicroVmSessionId,
    success: &[u8],
    failure_tail: Option<&ConsoleTail>,
    mut failure_capture: Option<&mut Option<ApiFailure>>,
) -> Result<()> {
    let mut api = match UnixStream::connect(path) {
        Ok(api) => api,
        Err(error) => {
            capture_api_transport_failure(
                &error,
                LinuxApiTransportStage::Connect,
                failure_tail,
                failure_capture.as_deref_mut(),
            )?;
            return Err(failed(MicroVmStage::Boot, session));
        }
    };
    if let Err(error) = api.set_write_timeout(Some(SOCKET_TIMEOUT)) {
        capture_api_transport_failure(
            &error,
            LinuxApiTransportStage::SetWriteTimeout,
            failure_tail,
            failure_capture.as_deref_mut(),
        )?;
        return Err(failed(MicroVmStage::Boot, session));
    }
    if let Err(error) = api.set_read_timeout(Some(SOCKET_TIMEOUT)) {
        capture_api_transport_failure(
            &error,
            LinuxApiTransportStage::SetReadTimeout,
            failure_tail,
            failure_capture.as_deref_mut(),
        )?;
        return Err(failed(MicroVmStage::Boot, session));
    }
    if let Err(error) = api.write_all(request) {
        capture_api_transport_failure(
            &error,
            LinuxApiTransportStage::Write,
            failure_tail,
            failure_capture.as_deref_mut(),
        )?;
        return Err(failed(MicroVmStage::Boot, session));
    }
    let mut status = [0_u8; MAX_API_STATUS_BYTES];
    let mut count = 0;
    loop {
        if count == status.len() {
            capture_api_failure(
                ApiFailure::IncompleteStatus {
                    status: escaped_api_text(&status),
                    cause: LinuxApiStatusFailure::TooLong,
                },
                failure_tail,
                failure_capture.as_deref_mut(),
            )?;
            return Err(failed(MicroVmStage::Boot, session));
        }
        if let Err(error) = api.read_exact(&mut status[count..count + 1]) {
            let cause = match error.kind() {
                io::ErrorKind::UnexpectedEof => LinuxApiStatusFailure::Eof,
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                    LinuxApiStatusFailure::Timeout
                }
                _ => LinuxApiStatusFailure::ReadFailed,
            };
            capture_api_failure(
                ApiFailure::IncompleteStatus { status: escaped_api_text(&status[..count]), cause },
                failure_tail,
                failure_capture.as_deref_mut(),
            )?;
            return Err(failed(MicroVmStage::Boot, session));
        }
        if status[count] == b'\n' {
            break;
        }
        count += 1;
    }
    if !status[..count].starts_with(success) || !status[..count].ends_with(b"\r") {
        if let Some(tail) = failure_tail {
            let mut response = Vec::new();
            let read = match api.set_read_timeout(Some(API_FAILURE_READ_TIMEOUT)) {
                Ok(()) => api.take(MAX_API_FAILURE_BYTES).read_to_end(&mut response),
                Err(error) => Err(error),
            };
            let status: String = String::from_utf8_lossy(&status[..count])
                .trim_end_matches('\r')
                .chars()
                .flat_map(char::escape_default)
                .collect();
            let mut response = escaped_api_text(&response);
            if let Err(error) = read {
                response.push_str(&format!(" [response read: {:?}]", error.kind()));
            }
            capture_api_failure(
                ApiFailure::Rejected { status, response },
                Some(tail),
                failure_capture,
            )?;
        }
        return Err(failed(MicroVmStage::Boot, session));
    }
    Ok(())
}

fn send_snapshot_request(path: &Path, body: &[u8], session: &MicroVmSessionId) -> Result<()> {
    let mut request = format!(
        "PUT {SNAPSHOT_REQUEST_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {SNAPSHOT_CONTENT_TYPE}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(body);
    send_api_request(path, &request, session, SNAPSHOT_SUCCESS, None, None)
}

fn snapshot_url(path: &Path, session: &MicroVmSessionId) -> Result<String> {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .map_err(|_| failed(MicroVmStage::Boot, session))
}

fn remap_snapshot_config(
    config: &mut serde_json::Value,
    plan: &DevicePlan,
    paths: &SocketPaths,
) -> Result<()> {
    let invalid = || failed(MicroVmStage::Boot, plan.session_id());
    let object = config.as_object_mut().ok_or_else(invalid)?;
    let (kernel, base, scratch) = plan.artifact_files();
    let payload =
        object.get_mut("payload").and_then(serde_json::Value::as_object_mut).ok_or_else(invalid)?;
    let kernel_path = payload.get_mut("kernel").ok_or_else(invalid)?;
    if !kernel_path.is_string() {
        return Err(invalid());
    }
    *kernel_path =
        serde_json::Value::String(format!("{PROC_FD_PATH_PREFIX}{}", kernel.as_raw_fd()));
    let disks =
        object.get_mut("disks").and_then(serde_json::Value::as_array_mut).ok_or_else(invalid)?;
    if disks.len() != plan.layer_files().len() + 2 {
        return Err(invalid());
    }
    let files = [base, scratch].into_iter().chain(plan.layer_files().iter());
    for (index, (disk, file)) in disks.iter_mut().zip(files).enumerate() {
        let disk = disk.as_object_mut().ok_or_else(invalid)?;
        let path = disk.get_mut("path").ok_or_else(invalid)?;
        if !path.is_string() {
            return Err(invalid());
        }
        *path = serde_json::Value::String(format!("{PROC_FD_PATH_PREFIX}{}", file.as_raw_fd()));
        disk.insert(
            "image_type".to_owned(),
            serde_json::Value::String(RAW_DISK_CONFIG_TYPE.to_owned()),
        );
        disk.insert("sparse".to_owned(), serde_json::Value::Bool(false));
        if index == SCRATCH_DISK_INDEX {
            disk.insert("disable_io_uring".to_owned(), serde_json::Value::Bool(true));
            disk.insert("disable_aio".to_owned(), serde_json::Value::Bool(true));
        }
    }
    let fs = object.get("fs").ok_or_else(invalid)?;
    if !fs.is_null() {
        return Err(invalid());
    }
    let vsock =
        object.get_mut("vsock").and_then(serde_json::Value::as_object_mut).ok_or_else(invalid)?;
    let socket = vsock.get_mut("socket").ok_or_else(invalid)?;
    if !socket.is_string() {
        return Err(invalid());
    }
    *socket = serde_json::Value::String(paths.vsock.to_string_lossy().into_owned());
    Ok(())
}

fn file_contains(path: &Path, needle: &[u8]) -> Result<bool> {
    let mut file = File::open(path)
        .map_err(|_| refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut carry = Vec::new();
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))?;
        if count == 0 {
            return Ok(false);
        }
        carry.extend_from_slice(&buffer[..count]);
        if carry.windows(needle.len()).any(|window| window == needle) {
            return Ok(true);
        }
        let keep = needle.len().saturating_sub(1).min(carry.len());
        carry.drain(..carry.len() - keep);
    }
}

struct SocketPaths {
    virtiofs: PathBuf,
    vsock: PathBuf,
    api: PathBuf,
}

impl SocketPaths {
    fn new(root: &Path) -> Self {
        Self {
            virtiofs: root.join(VIRTIO_SOCKET),
            vsock: root.join(VSOCK_SOCKET),
            api: root.join(API_SOCKET),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessProof {
    pid: u32,
    start_ticks: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    boot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    executable: Option<crate::process::ExecutableIdentity>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryProof {
    boot_id: String,
    vm: ProcessProof,
    virtiofsd: ProcessProof,
    runtime_directory: PathBuf,
    api_socket: PathBuf,
    vsock_socket: PathBuf,
    virtiofs_socket: PathBuf,
}

struct Children {
    vm: Option<Child>,
    virtiofsd: Option<Child>,
    exit: Option<GuestExit>,
    stopped: Option<Result<GuestExit>>,
}

struct LinuxDriver {
    session_id: MicroVmSessionId,
    console_tail: Arc<ConsoleTail>,
    restore_failure: Option<RestoreFailureReason>,
    output_readers: Mutex<Vec<std::thread::JoinHandle<Result<()>>>>,
    console_events: (mpsc::SyncSender<()>, Mutex<mpsc::Receiver<()>>),
    directory: PathBuf,
    paths: SocketPaths,
    state: Mutex<Children>,
}

fn console_events() -> (mpsc::SyncSender<()>, Mutex<mpsc::Receiver<()>>) {
    let (sender, receiver) = mpsc::sync_channel(CONSOLE_EVENT_CAPACITY);
    (sender, Mutex::new(receiver))
}

impl LinuxDriver {
    fn console_after_cleanup(&self) -> Result<Vec<u8>> {
        let mut readers = self
            .output_readers
            .lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?;
        let mut reader_error = None;
        for reader in readers.drain(..) {
            let result = reader
                .join()
                .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))
                .and_then(|result| result);
            if let Err(error) = result {
                reader_error.get_or_insert(error);
            }
        }
        if let Some(error) = reader_error {
            return Err(error);
        }
        self.console_tail.snapshot()
    }

    fn restore_failure(&self, error: &Error) -> Result<RestoreFailureReason> {
        if let Some(reason) = &self.restore_failure {
            return Ok(reason.clone());
        }
        let mut state = self.lock()?;
        if let Some(vm) = state.vm.as_mut()
            && let Some(status) =
                try_wait_child(vm).map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?
        {
            return Ok(RestoreFailureReason::LinuxVmExited { exit: map_exit(status) });
        }
        match error {
            Error::MicroVmFailed { stage, .. } => {
                Ok(RestoreFailureReason::LinuxLaunchFailed { stage: *stage })
            }
            _ => Err(error.clone()),
        }
    }

    fn await_template_ready(&self) -> Result<()> {
        let deadline = Instant::now() + BOOT_TIMEOUT;
        let events = self
            .console_events
            .1
            .lock()
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        super::backend::wait_until(
            &events,
            deadline,
            POLL_INTERVAL,
            || {
                let tail = self.console_tail.snapshot()?;
                if tail
                    .windows(TEMPLATE_READY_MARKER.len())
                    .any(|part| part == TEMPLATE_READY_MARKER)
                {
                    return Ok(Some(()));
                }
                if Instant::now() >= deadline || !self.probe_liveness()? {
                    return Err(failed(MicroVmStage::Boot, &self.session_id));
                }
                Ok(None)
            },
            || failed(MicroVmStage::Boot, &self.session_id),
        )
    }

    fn stage_restore(&self, plan: &DevicePlan, snapshot: &Path) -> Result<PathBuf> {
        let cache =
            snapshot.parent().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        if !snapshot_files_valid(cache, &self.session_id)? {
            return Err(failed(MicroVmStage::Boot, &self.session_id));
        }
        let target = self.directory.join(RESTORE_DIRECTORY);
        std::fs::DirBuilder::new()
            .mode(SNAPSHOT_DIRECTORY_MODE)
            .create(&target)
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        for name in [SNAPSHOT_CONFIG, SNAPSHOT_STATE] {
            std::fs::copy(snapshot.join(name), target.join(name))
                .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        }
        let memory = File::open(snapshot.join(SNAPSHOT_MEMORY))
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        let memory_target = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(SNAPSHOT_FILE_MODE)
            .open(target.join(SNAPSHOT_MEMORY))
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        copy_sparse(&memory, &memory_target, &self.session_id)?;
        let config_path = target.join(SNAPSHOT_CONFIG);
        let bytes = std::fs::read(&config_path)
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        let mut config: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        remap_snapshot_config(&mut config, plan, &self.paths)?;
        let bytes = serde_json::to_vec(&config)
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        std::fs::write(&config_path, bytes)
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        let source = File::open(cache.join(SNAPSHOT_SCRATCH))
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        let (_, _, scratch) = plan.artifact_files();
        if source.metadata().map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?.len()
            != scratch.metadata().map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?.len()
        {
            return Err(failed(MicroVmStage::Boot, &self.session_id));
        }
        copy_sparse(&source, scratch, &self.session_id)?;
        if disk_digest(scratch, &self.session_id)? != plan.scratch_digest() {
            return Err(failed(MicroVmStage::Boot, &self.session_id));
        }
        Ok(target)
    }

    fn launch(
        &mut self,
        plan: &DevicePlan,
        share: &File,
        restore: Option<&Path>,
        scratch_override: Option<&File>,
        template: bool,
        environment: &LaunchEnvironment<'_>,
    ) -> Result<()> {
        let LaunchEnvironment { sidecars, host, virtio_profile_required, vm_profile_required } =
            *environment;
        let (mut virtio, virtio_executable) = sidecars.command(SidecarName::Virtiofsd)?;
        virtio
            .arg("--shared-dir")
            .arg(HELD_SHARE_PATH)
            .arg("--socket-path")
            .arg(&self.paths.virtiofs)
            .arg("--sandbox")
            .arg("namespace")
            .arg(VIRTIO_DIRECT_IO_FLAG);
        if plan
            .devices()
            .iter()
            .any(|device| matches!(device, Device::Share { read_only: true, .. }))
        {
            virtio.arg("--readonly");
        }
        prepare_child(
            &mut virtio,
            &[&virtio_executable],
            host.enter_user_namespace(),
            Some(share),
            virtio_profile_required.then(|| host.child_profile(APPARMOR_VIRTIO)),
            host.child_close_range(),
        );
        let child = virtio
            .spawn()
            .map_err(|error| child_spawn_error(&error, MicroVmStage::Mount, &self.session_id))?;
        let virtio_pid = child.id();
        self.lock()?.virtiofsd = Some(child);
        if virtio_profile_required {
            verify_child_profile(virtio_pid, APPARMOR_VIRTIO_CURRENT)?;
        }
        self.await_socket(&self.paths.virtiofs, false)?;

        let (mut vm, vm_executable) = sidecars.command(SidecarName::CloudHypervisor)?;
        let (kernel, base, task_scratch) = plan.artifact_files();
        let scratch = match scratch_override {
            Some(file) => file,
            None => task_scratch,
        };
        let staged_restore = restore.map(|path| self.stage_restore(plan, path)).transpose()?;
        match staged_restore.as_deref() {
            Some(path) => {
                vm.arg("--api-socket")
                    .arg(&self.paths.api)
                    .arg("--restore")
                    .arg(format!("source_url={}", snapshot_url(path, &self.session_id)?));
            }
            None => build_vm_args(
                &mut vm,
                plan,
                &self.paths,
                [kernel, base, scratch],
                &self.session_id,
                !template,
            )?,
        }
        vm.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut inherited = vec![&vm_executable, kernel, base, scratch];
        inherited.extend(plan.layer_files().iter());
        inherited.extend(plan.account_file());
        inherited.extend(host.runtime_child_lock());
        prepare_child(
            &mut vm,
            &inherited,
            false,
            None,
            vm_profile_required.then(|| host.child_profile(APPARMOR_CLOUD)),
            host.child_close_range(),
        );
        let child = vm
            .spawn()
            .map_err(|error| child_spawn_error(&error, MicroVmStage::Boot, &self.session_id))?;
        let vm_pid = child.id();
        self.lock()?.vm = Some(child);
        if vm_profile_required {
            verify_child_profile(vm_pid, APPARMOR_CLOUD_CURRENT)?;
        }
        let mut state = self.lock()?;
        let child =
            state.vm.as_mut().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        if let Some(output) = child.stdout.take() {
            self.spawn_console_reader(output)?;
        }
        if let Some(output) = child.stderr.take() {
            self.spawn_console_reader(output)?;
        }
        drop(state);
        self.await_socket(&self.paths.api, true)?;
        self.await_socket(&self.paths.vsock, true)?;
        if restore.is_some() {
            self.attach_share(plan)?;
            let mut failure = None;
            if let Err(error) = send_api_request(
                &self.paths.api,
                SNAPSHOT_RESUME_REQUEST,
                &self.session_id,
                SNAPSHOT_SUCCESS,
                Some(self.console_tail.as_ref()),
                Some(&mut failure),
            ) {
                self.restore_failure = failure
                    .map(|failure| failure.into_restore_reason(LinuxRestoreOperation::Resume));
                return Err(error);
            }
        }
        Ok(())
    }

    fn attach_share(&mut self, plan: &DevicePlan) -> Result<()> {
        let mut shares = plan.devices().iter().filter_map(|device| match device {
            Device::Share { guest_tag, .. } => Some(*guest_tag),
            _ => None,
        });
        let tag = shares.next().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        if shares.next().is_some() {
            return Err(failed(MicroVmStage::Boot, &self.session_id));
        }
        let socket = self
            .paths
            .virtiofs
            .to_str()
            .ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        let body = serde_json::to_vec(&serde_json::json!({
            "tag": tag,
            "socket": socket,
        }))
        .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?;
        let mut request = format!(
            "PUT {FS_HOTPLUG_REQUEST_PATH} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: {SNAPSHOT_CONTENT_TYPE}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(&body);
        let mut failure = None;
        if let Err(error) = send_api_request(
            &self.paths.api,
            &request,
            &self.session_id,
            FS_HOTPLUG_SUCCESS,
            Some(self.console_tail.as_ref()),
            Some(&mut failure),
        ) {
            if let Some(failure) = failure {
                self.restore_failure =
                    Some(failure.into_restore_reason(LinuxRestoreOperation::AttachShare));
            }
            return Err(error);
        }
        Ok(())
    }

    fn spawn_console_reader<R: std::io::Read + Send + 'static>(&self, mut output: R) -> Result<()> {
        let tail = Arc::clone(&self.console_tail);
        let session_id = self.session_id.clone();
        let wake = self.console_events.0.clone();
        let reader = std::thread::spawn(move || -> Result<()> {
            let mut buffer = [0_u8; HASH_BUFFER_BYTES];
            loop {
                let count = output
                    .read(&mut buffer)
                    .map_err(|_| failed(MicroVmStage::Stream, &session_id))?;
                tail.record(&buffer[..count])?;
                match wake.try_send(()) {
                    Ok(()) | Err(mpsc::TrySendError::Full(())) => {}
                    Err(mpsc::TrySendError::Disconnected(())) => {
                        return Err(failed(MicroVmStage::Stream, &session_id));
                    }
                }
                if count == 0 {
                    return Ok(());
                }
            }
        });
        self.output_readers
            .lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?
            .push(reader);
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Children>> {
        self.state.lock().map_err(|_| failed(MicroVmStage::Stop, &self.session_id))
    }

    fn await_socket(&self, path: &Path, vm: bool) -> Result<()> {
        let deadline = Instant::now() + BOOT_TIMEOUT;
        loop {
            let ready = match std::fs::symlink_metadata(path) {
                Ok(metadata) if metadata.file_type().is_socket() => true,
                Ok(_) => return Err(failed(MicroVmStage::Boot, &self.session_id)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(_) => return Err(failed(MicroVmStage::Boot, &self.session_id)),
            };
            let mut state = self.lock()?;
            let child = if vm { &mut state.vm } else { &mut state.virtiofsd };
            let child =
                child.as_mut().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
            if try_wait_child(child)
                .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))?
                .is_some()
            {
                return Err(failed(MicroVmStage::Boot, &self.session_id));
            }
            drop(state);
            if ready {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(failed(MicroVmStage::Boot, &self.session_id));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn pid_lock_path(&self) -> PathBuf {
        virtio_pid_lock_path(&self.directory)
    }

    fn cleanup(&self, grace: Duration, request_guest_stop: bool) -> Result<GuestExit> {
        let mut state = self.lock()?;
        let mut residue = match &state.stopped {
            Some(Err(Error::MicroVmTeardown { residue, .. }))
                if state.vm.is_none() && state.virtiofsd.is_none() =>
            {
                let pid_lock = self.pid_lock_path();
                residue
                    .iter()
                    .filter(|item| {
                        matches!(item.kind, ResidueKind::VmProcess | ResidueKind::VirtioFsProcess)
                            && item.identifier != pid_lock.display().to_string()
                    })
                    .cloned()
                    .collect()
            }
            Some(Err(Error::MicroVmTeardown { .. })) | None => Vec::new(),
            Some(result) => return result.clone(),
        };
        if state.exit.is_none()
            && let Some(vm) = &mut state.vm
        {
            match try_wait_child(vm) {
                Ok(Some(status)) => state.exit = Some(map_exit(status)),
                Ok(None) => {}
                Err(_) => residue.push(TeardownResidue {
                    kind: ResidueKind::VmProcess,
                    identifier: vm.id().to_string(),
                }),
            }
        }
        let power_error = if state.vm.is_some() && state.exit.is_none() && request_guest_stop {
            request_power_button(&self.paths.api, &self.session_id).err()
        } else {
            None
        };
        let deadline = if power_error.is_none() {
            Instant::now() + grace.min(MAX_STOP_GRACE)
        } else {
            Instant::now()
        };
        if let Some(vm) = &mut state.vm {
            match wait_child(vm, deadline) {
                Ok(Some(status)) => state.exit = Some(map_exit(status)),
                Ok(None) => {}
                Err(_) => residue.push(TeardownResidue {
                    kind: ResidueKind::VmProcess,
                    identifier: vm.id().to_string(),
                }),
            }
        }
        let Children { vm, virtiofsd, exit, .. } = &mut *state;
        reap(vm, ResidueKind::VmProcess, exit, &mut residue);
        let mut ignored_exit = None;
        reap(virtiofsd, ResidueKind::VirtioFsProcess, &mut ignored_exit, &mut residue);
        if state.vm.is_none() && state.virtiofsd.is_none() {
            remove_runtime_sockets(
                &self.pid_lock_path(),
                [&self.paths.api, &self.paths.vsock, &self.paths.virtiofs],
                &mut residue,
            );
            let _ = std::fs::remove_dir(self.directory.join(SNAPSHOT_SHARE));
            let _ = std::fs::remove_dir_all(self.directory.join(RESTORE_DIRECTORY));
            if std::fs::remove_dir(&self.directory).is_err() {
                residue.push(socket_residue(&self.directory));
            }
        }
        let reader_error =
            if state.vm.is_none() { self.console_after_cleanup().err() } else { None };
        let result = if !residue.is_empty() {
            Err(Error::MicroVmTeardown { session_id: self.session_id.clone(), residue })
        } else if let Some(error) = power_error {
            Err(error)
        } else if let Some(error) = reader_error {
            Err(error)
        } else {
            Ok(match state.exit.clone() {
                Some(exit) => exit,
                None => GuestExit::Lost,
            })
        };
        state.stopped = Some(result.clone());
        result
    }
}

fn virtio_pid_lock_path(directory: &Path) -> PathBuf {
    directory.join(format!("{VIRTIO_SOCKET}{VIRTIO_PID_LOCK_SUFFIX}"))
}

fn remove_virtio_pid_lock(path: &Path) -> io::Result<()> {
    let lock = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let opened = lock.metadata()?;
    let current = std::fs::symlink_metadata(path)?;
    if !opened.is_file()
        || opened.nlink() != SINGLE_LINK
        || opened.dev() != current.dev()
        || opened.ino() != current.ino()
    {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let deadline = Instant::now() + FORCED_STOP_TIMEOUT;
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EWOULDBLOCK) || Instant::now() >= deadline {
            return Err(error);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    std::fs::remove_file(path)
}

fn request_power_button(path: &Path, session: &MicroVmSessionId) -> Result<()> {
    let mut api = UnixStream::connect(path).map_err(|_| failed(MicroVmStage::Stop, session))?;
    api.set_write_timeout(Some(SOCKET_TIMEOUT)).map_err(|_| failed(MicroVmStage::Stop, session))?;
    api.set_read_timeout(Some(SOCKET_TIMEOUT)).map_err(|_| failed(MicroVmStage::Stop, session))?;
    api.write_all(POWER_BUTTON_REQUEST).map_err(|_| failed(MicroVmStage::Stop, session))?;
    let mut status = [0_u8; MAX_API_STATUS_BYTES];
    let mut count = 0;
    loop {
        if count == status.len() {
            return Err(failed(MicroVmStage::Stop, session));
        }
        api.read_exact(&mut status[count..count + 1])
            .map_err(|_| failed(MicroVmStage::Stop, session))?;
        if status[count] == b'\n' {
            break;
        }
        count += 1;
    }
    if !status[..count].starts_with(POWER_BUTTON_SUCCESS) || !status[..count].ends_with(b"\r") {
        return Err(failed(MicroVmStage::Stop, session));
    }
    Ok(())
}

impl BackendDriver for LinuxDriver {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.console_tail.snapshot().map(Some)
    }

    fn share_binding(&self) -> ShareBinding {
        ShareBinding::HeldDescriptor
    }

    fn recovery_identity(&self) -> Result<Option<String>> {
        let state = self.lock()?;
        let vm = state.vm.as_ref().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        let virtiofsd =
            state.virtiofsd.as_ref().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        let proof = RecoveryProof {
            boot_id: read_boot_id(&self.session_id)?,
            vm: process_proof(vm.id(), &self.session_id)?,
            virtiofsd: process_proof(virtiofsd.id(), &self.session_id)?,
            runtime_directory: self.directory.clone(),
            api_socket: self.paths.api.clone(),
            vsock_socket: self.paths.vsock.clone(),
            virtiofs_socket: self.paths.virtiofs.clone(),
        };
        serde_json::to_string(&proof)
            .map(Some)
            .map_err(|_| failed(MicroVmStage::Boot, &self.session_id))
    }
    fn stop(&self, grace: Duration) -> Result<GuestExit> {
        self.cleanup(grace, true)
    }

    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(async move {
            let failure = || failed(MicroVmStage::Boot, &self.session_id);
            loop {
                let descriptor = {
                    let mut state = self.lock()?;
                    if let Some(exit) = state.exit.clone() {
                        return Ok(exit);
                    }
                    let vm = state.vm.as_mut().ok_or_else(failure)?;
                    let descriptor = pidfd_open(Pid::from_child(vm), PidfdFlags::empty());
                    if let Some(status) = try_wait_child(vm).map_err(|_| failure())? {
                        let exit = map_exit(status);
                        state.exit = Some(exit.clone());
                        return Ok(exit);
                    }
                    descriptor.map_err(|_| failure())?
                };
                let descriptor =
                    tokio::io::unix::AsyncFd::new(descriptor).map_err(|_| failure())?;
                let _ready = descriptor.readable().await.map_err(|_| failure())?;
            }
        })
    }

    fn probe_liveness(&self) -> Result<bool> {
        let mut state = self.lock()?;
        if state.exit.is_some() {
            return Ok(false);
        }
        let vm = state.vm.as_mut().ok_or_else(|| failed(MicroVmStage::Boot, &self.session_id))?;
        match try_wait_child(vm).map_err(|_| failed(MicroVmStage::Boot, &self.session_id))? {
            Some(status) => {
                state.exit = Some(map_exit(status));
                Ok(false)
            }
            None => Ok(true),
        }
    }

    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        let mut stream = UnixStream::connect(&self.paths.vsock)
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?;
        stream
            .set_read_timeout(Some(SOCKET_TIMEOUT))
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?;
        stream
            .write_all(format!("CONNECT {port}\n").as_bytes())
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?;
        let mut reply = [0_u8; VSOCK_REPLY_BYTES];
        let mut count = 0;
        loop {
            if count == reply.len() {
                return Err(failed(MicroVmStage::Stream, &self.session_id));
            }
            stream
                .read_exact(&mut reply[count..count + 1])
                .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?;
            if reply[count] == b'\n' {
                break;
            }
            count += 1;
        }
        if !reply[..count].starts_with(VSOCK_OK_PREFIX)
            || !reply[VSOCK_OK_PREFIX.len()..count].iter().all(u8::is_ascii_digit)
            || count == VSOCK_OK_PREFIX.len()
        {
            return Err(failed(MicroVmStage::Stream, &self.session_id));
        }
        let assigned = std::str::from_utf8(&reply[VSOCK_OK_PREFIX.len()..count])
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?
            .parse::<u32>()
            .map_err(|_| failed(MicroVmStage::Stream, &self.session_id))?;
        if assigned == 0 {
            return Err(failed(MicroVmStage::Stream, &self.session_id));
        }
        Ok(Box::new(stream))
    }
}

impl Drop for LinuxDriver {
    fn drop(&mut self) {
        let _ = self.cleanup(Duration::ZERO, false);
        let state = match self.state.get_mut() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Children { vm, virtiofsd, exit, .. } = state;
        let mut residue = Vec::new();
        reap(vm, ResidueKind::VmProcess, exit, &mut residue);
        reap(virtiofsd, ResidueKind::VirtioFsProcess, &mut None, &mut residue);
    }
}

fn build_vm_args(
    vm: &mut Command,
    plan: &DevicePlan,
    paths: &SocketPaths,
    files: [&File; 3],
    session: &MicroVmSessionId,
    attach_share: bool,
) -> Result<()> {
    for path in [&paths.virtiofs, &paths.vsock, &paths.api] {
        if path.as_os_str().as_encoded_bytes().contains(&b',') {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
        }
    }
    let mut kernel = 0;
    let mut base = 0;
    let mut scratch = 0;
    let mut layers = 0;
    let mut share = 0;
    let mut vsock = 0;
    let mut console = 0;
    for device in plan.devices() {
        match device {
            Device::Kernel { .. } => {
                kernel += 1;
                vm.arg("--kernel").arg(format!("{PROC_FD_PATH_PREFIX}{}", files[0].as_raw_fd()));
            }
            Device::BaseDisk { read_only: true, .. } => {
                base += 1;
                vm.arg("--disk").arg(format!(
                    "path={PROC_FD_PATH_PREFIX}{},{RAW_DISK_OPTIONS},readonly=on",
                    files[1].as_raw_fd()
                ));
            }
            Device::ScratchDisk { read_only: false, .. } => {
                scratch += 1;
                vm.arg("--disk").arg(format!(
                    "path={PROC_FD_PATH_PREFIX}{},{RAW_DISK_OPTIONS},{SCRATCH_DISK_IO_OPTIONS}",
                    files[2].as_raw_fd(),
                ));
            }
            Device::LayerDisk { read_only: true, .. } => {
                let file = plan
                    .layer_files()
                    .get(layers)
                    .ok_or_else(|| failed(MicroVmStage::Preflight, session))?;
                layers += 1;
                vm.arg("--disk").arg(format!(
                    "path={PROC_FD_PATH_PREFIX}{},{RAW_DISK_OPTIONS},readonly=on",
                    file.as_raw_fd()
                ));
            }
            Device::AccountDisk { .. } => {
                let file =
                    plan.account_file().ok_or_else(|| failed(MicroVmStage::Preflight, session))?;
                vm.arg("--disk").arg(format!(
                    "path={PROC_FD_PATH_PREFIX}{},{RAW_DISK_OPTIONS},{SCRATCH_DISK_IO_OPTIONS}",
                    file.as_raw_fd(),
                ));
            }
            Device::Share { guest_tag, .. } => {
                share += 1;
                if attach_share {
                    vm.arg("--fs")
                        .arg(format!("tag={guest_tag},socket={}", paths.virtiofs.display()));
                }
            }
            Device::Vsock { guest_cid, .. } => {
                vsock += 1;
                vm.arg("--vsock").arg(format!("cid={guest_cid},socket={}", paths.vsock.display()));
            }
            Device::Console => {
                console += 1;
                vm.arg("--serial").arg("off").arg("--console").arg("tty");
            }
            Device::BaseDisk { read_only: false, .. }
            | Device::ScratchDisk { read_only: true, .. }
            | Device::LayerDisk { read_only: false, .. } => {
                return Err(failed(MicroVmStage::Preflight, session));
            }
        }
    }
    if [kernel, base, scratch, share, vsock, console] != [1; 6]
        || layers != plan.layer_files().len()
    {
        return Err(failed(MicroVmStage::Preflight, session));
    }
    vm.arg("--cmdline")
        .arg(KERNEL_COMMAND_LINE)
        .arg("--memory")
        .arg(format!("size={},shared=on", plan.memory_bytes()))
        .arg("--cpus")
        .arg(format!("boot={}", plan.vcpus()))
        .arg("--api-socket")
        .arg(&paths.api)
        .arg("--rng")
        .arg(RNG_SOURCE)
        .arg("--seccomp")
        .arg("true");
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum ChildSetupStep {
    ChangeProfile(&'static [u8]),
    UserNamespace,
}

#[derive(Clone, Copy)]
pub enum ChildCloseRange {
    System,
    Fail(i32),
}

pub fn child_setup_steps(
    user_namespace: bool,
    apparmor_profile: Option<&'static [u8]>,
) -> Vec<ChildSetupStep> {
    let mut steps = Vec::new();
    if let Some(profile) = apparmor_profile {
        steps.push(ChildSetupStep::ChangeProfile(profile));
    }
    if user_namespace {
        steps.push(ChildSetupStep::UserNamespace);
    }
    steps
}

fn prepare_child(
    command: &mut Command,
    files: &[&File],
    user_namespace: bool,
    working_directory: Option<&File>,
    apparmor_profile: Option<&'static [u8]>,
    close_range: ChildCloseRange,
) {
    command.env_clear().env("PATH", CHILD_PATH);
    let descriptors: Vec<i32> = files.iter().map(|file| file.as_raw_fd()).collect();
    let directory_descriptor = working_directory.map(|file| file.as_raw_fd());
    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    let parent_pid = unsafe { libc::getpid() };
    let uid_map = format!("0 {uid} 1\n").into_bytes();
    let gid_map = format!("0 {gid} 1\n").into_bytes();
    let setup_steps = child_setup_steps(user_namespace, apparmor_profile);
    unsafe {
        command.pre_exec(move || {
            let setup = || -> io::Result<()> {
                if libc::setpgid(0, 0) != 0
                    || libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent_pid {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
                match close_range {
                    ChildCloseRange::System => {
                        if libc::syscall(
                            libc::SYS_close_range,
                            FIRST_NON_STD_FD,
                            u32::MAX,
                            libc::CLOSE_RANGE_CLOEXEC,
                        ) != 0
                        {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    ChildCloseRange::Fail(errno) => {
                        return Err(io::Error::from_raw_os_error(errno));
                    }
                }
                for descriptor in &descriptors {
                    if libc::fcntl(*descriptor, libc::F_SETFD, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                if let Some(descriptor) = directory_descriptor
                    && libc::fchdir(descriptor) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                for step in &setup_steps {
                    match step {
                        ChildSetupStep::ChangeProfile(profile) => {
                            write_proc(APPARMOR_CHANGE_PROFILE, profile)?;
                        }
                        ChildSetupStep::UserNamespace => {
                            let setup_namespace = || -> io::Result<()> {
                                if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                                    return Err(io::Error::last_os_error());
                                }
                                write_proc(b"/proc/self/setgroups\0", b"deny\n")?;
                                write_proc(b"/proc/self/uid_map\0", &uid_map)?;
                                write_proc(b"/proc/self/gid_map\0", &gid_map)?;
                                Ok(())
                            };
                            setup_namespace().map_err(|_| {
                                io::Error::from_raw_os_error(CHILD_USER_NAMESPACE_FAILURE_ERRNO)
                            })?;
                        }
                    }
                }
                Ok(())
            };
            setup().map_err(child_isolation_error)
        });
    }
}

fn verify_child_profile(pid: u32, expected: &str) -> Result<()> {
    let current = std::fs::read_to_string(format!("/proc/{pid}/attr/current"))
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation))?;
    if current.trim_end() != expected {
        return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
    }
    Ok(())
}

fn write_proc(path: &[u8], bytes: &[u8]) -> io::Result<()> {
    let fd = unsafe { libc::open(path.as_ptr().cast(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    let closed = unsafe { libc::close(fd) };
    if written != bytes.len() as isize || closed != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wait_readable(descriptor: &impl std::os::fd::AsFd, deadline: Instant) -> io::Result<bool> {
    loop {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        let timeout = Timespec::try_from(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let mut descriptors = [PollFd::new(descriptor, PollFlags::IN)];
        match poll(&mut descriptors, Some(&timeout)) {
            Ok(0) => return Ok(false),
            Ok(_) if descriptors[0].revents().intersects(PollFlags::ERR | PollFlags::NVAL) => {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(_) => return Ok(true),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn try_wait_child(child: &Child) -> io::Result<Option<ExitStatus>> {
    waitid(
        WaitId::Pid(Pid::from_child(child)),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )?
    .map(|status| {
        if unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) } != 0
            && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        {
            return Err(io::Error::last_os_error());
        }
        status
            .exit_status()
            .map(|code| code << EXIT_STATUS_SHIFT)
            .or_else(|| status.terminating_signal())
            .map(ExitStatus::from_raw)
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    })
    .transpose()
}

fn wait_child(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    let descriptor = pidfd_open(Pid::from_child(child), PidfdFlags::empty());
    if let Some(status) = try_wait_child(child)? {
        return Ok(Some(status));
    }
    wait_readable(&descriptor?, deadline)?;
    try_wait_child(child)
}

#[cfg(feature = "test-support")]
pub fn wait_child_for_test(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    wait_child(child, deadline)
}

fn reap(
    child: &mut Option<Child>,
    kind: ResidueKind,
    exit: &mut Option<GuestExit>,
    residue: &mut Vec<TeardownResidue>,
) {
    if let Some(process) = child.as_mut() {
        let pid = process.id() as i32;
        match process
            .kill()
            .and_then(|()| wait_child(process, Instant::now() + FORCED_STOP_TIMEOUT))
            .and_then(|status| status.map(|_| process.wait()).transpose())
        {
            Ok(Some(status)) => {
                exit.get_or_insert_with(|| map_exit(status));
                *child = None;
            }
            Ok(None) | Err(_) => {
                residue.push(TeardownResidue { kind, identifier: pid.to_string() });
            }
        }
    }
}

#[cfg(feature = "test-support")]
pub fn reap_child_for_test(child: Child) -> bool {
    let mut child = Some(child);
    let mut residue = Vec::new();
    reap(&mut child, ResidueKind::VmProcess, &mut None, &mut residue);
    child.is_none() && residue.is_empty()
}

fn process_proof(pid: u32, session: &MicroVmSessionId) -> Result<ProcessProof> {
    let identity = crate::process::process_identity_with_executable(pid)
        .map_err(|_| failed(MicroVmStage::Boot, session))?;
    Ok(ProcessProof {
        pid: identity.pid,
        start_ticks: identity.start_time,
        boot_id: Some(identity.boot_id),
        executable: identity.executable,
    })
}

const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

fn read_boot_id(session: &MicroVmSessionId) -> Result<String> {
    let boot_id = std::fs::read_to_string(BOOT_ID_PATH)
        .map_err(|_| failed(MicroVmStage::Reconcile, session))?;
    let boot_id = boot_id.trim();
    if boot_id.is_empty() {
        return Err(failed(MicroVmStage::Reconcile, session));
    }
    Ok(boot_id.to_owned())
}

fn read_start_ticks(pid: u32, session: &MicroVmSessionId) -> Result<Option<u64>> {
    crate::process::process_start_time(pid).map_err(|_| failed(MicroVmStage::Reconcile, session))
}

fn process_proof_exited(proof: &ProcessProof, session: &MicroVmSessionId) -> Result<bool> {
    if let Some(executable) = &proof.executable {
        executable.validate().map_err(|_| failed(MicroVmStage::Reconcile, session))?;
    }
    if let Some(boot) = &proof.boot_id
        && read_boot_id(session)? != *boot
    {
        return Ok(true);
    }
    if read_start_ticks(proof.pid, session)? != Some(proof.start_ticks) {
        return Ok(true);
    }
    if let Some(executable) = &proof.executable
        && crate::process::process_executable_identity(proof.pid)
            .map_err(|_| failed(MicroVmStage::Reconcile, session))?
            .as_ref()
            != Some(executable)
    {
        return Ok(true);
    }
    Ok(read_start_ticks(proof.pid, session)? != Some(proof.start_ticks))
}

#[cfg(feature = "test-support")]
pub fn linux_process_exited_for_test(identity: &str, session: &MicroVmSessionId) -> Result<bool> {
    let proof: ProcessProof =
        serde_json::from_str(identity).map_err(|_| failed(MicroVmStage::Reconcile, session))?;
    process_proof_exited(&proof, session)
}

fn recover_process(proof: &ProcessProof, session: &MicroVmSessionId) -> Result<()> {
    let deadline = Instant::now() + FORCED_STOP_TIMEOUT;
    let failure = || failed(MicroVmStage::Reconcile, session);
    let pid = i32::try_from(proof.pid).map_err(|_| failure())?;
    if pid < MIN_SIGNALABLE_PID || proof.start_ticks == 0 {
        return Err(failure());
    }
    if process_proof_exited(proof, session)? {
        return Ok(());
    }
    if proof.executable.is_none() {
        return Err(failure());
    }
    let fd = match pidfd_open(Pid::from_raw(pid).ok_or_else(failure)?, PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(Errno::SRCH) if read_start_ticks(proof.pid, session)?.is_none() => {
            return Ok(());
        }
        Err(_) => return Err(failure()),
    };
    if process_proof_exited(proof, session)? {
        return Ok(());
    }
    match pidfd_send_signal(&fd, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => {}
        Err(_) => return Err(failure()),
    }
    if !wait_readable(&fd, deadline).map_err(|_| failure())? {
        return Err(failure());
    }
    match waitid(WaitId::PidFd(fd.as_fd()), WaitIdOptions::EXITED | WaitIdOptions::NOHANG) {
        Ok(Some(_)) | Err(Errno::CHILD) => Ok(()),
        Ok(None) | Err(_) => Err(failure()),
    }
}

pub fn recover_session(session: &MicroVmSessionId, identity: &str) -> Result<Vec<TeardownResidue>> {
    let proof: RecoveryProof =
        serde_json::from_str(identity).map_err(|_| failed(MicroVmStage::Reconcile, session))?;
    let path = &proof.runtime_directory;
    let directory_name = session
        .as_str()
        .get(..SESSION_DIRECTORY_ID_BYTES)
        .ok_or_else(|| failed(MicroVmStage::Reconcile, session))?;
    let actual_directory_name = path.file_name().and_then(|name| name.to_str());
    if !path.is_absolute()
        || proof.vm.pid == proof.virtiofsd.pid
        || (actual_directory_name != Some(directory_name)
            && actual_directory_name != Some(session.as_str()))
        || proof.api_socket != path.join(API_SOCKET)
        || proof.vsock_socket != path.join(VSOCK_SOCKET)
        || proof.virtiofs_socket != path.join(VIRTIO_SOCKET)
    {
        return Err(failed(MicroVmStage::Reconcile, session));
    }
    let same_boot = proof.boot_id == read_boot_id(session)?;
    let mut residue = Vec::new();
    if same_boot {
        for (process, kind) in
            [(&proof.vm, ResidueKind::VmProcess), (&proof.virtiofsd, ResidueKind::VirtioFsProcess)]
        {
            if recover_process(process, session).is_err() {
                residue.push(TeardownResidue { kind, identifier: process.pid.to_string() });
            }
        }
    }
    if !residue.is_empty() {
        return Ok(residue);
    }
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(residue),
        Err(_) => return Ok(vec![socket_residue(path)]),
    };
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != RUNTIME_MODE
    {
        return Ok(vec![socket_residue(path)]);
    }
    remove_runtime_sockets(
        &virtio_pid_lock_path(path),
        [&proof.api_socket, &proof.vsock_socket, &proof.virtiofs_socket],
        &mut residue,
    );
    if residue.is_empty() && std::fs::remove_dir(path).is_err() {
        residue.push(socket_residue(path));
    }
    Ok(residue)
}

fn map_exit(status: ExitStatus) -> GuestExit {
    use std::os::unix::process::ExitStatusExt;
    if let Some(code) = status.code() {
        GuestExit::Code { code }
    } else if let Some(signal) = status.signal() {
        GuestExit::Signal { signal }
    } else {
        GuestExit::Lost
    }
}

fn remove_runtime_sockets(
    pid_lock: &Path,
    sockets: [&PathBuf; 3],
    residue: &mut Vec<TeardownResidue>,
) {
    if remove_virtio_pid_lock(pid_lock).is_err() {
        residue.push(TeardownResidue {
            kind: ResidueKind::VirtioFsProcess,
            identifier: pid_lock.display().to_string(),
        });
    }
    for socket in sockets {
        match std::fs::symlink_metadata(socket) {
            Ok(metadata) if metadata.file_type().is_socket() => {
                if std::fs::remove_file(socket).is_err() {
                    residue.push(socket_residue(socket));
                }
            }
            Ok(_) => residue.push(socket_residue(socket)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => residue.push(socket_residue(socket)),
        }
    }
}

fn socket_residue(path: &Path) -> TeardownResidue {
    TeardownResidue { kind: ResidueKind::Socket, identifier: path.display().to_string() }
}

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}
fn child_isolation_error(error: io::Error) -> io::Error {
    if error.raw_os_error() == Some(CHILD_USER_NAMESPACE_FAILURE_ERRNO) {
        error
    } else {
        io::Error::from_raw_os_error(CHILD_ISOLATION_FAILURE_ERRNO)
    }
}
pub fn child_spawn_error(
    error: &io::Error,
    stage: MicroVmStage,
    session_id: &MicroVmSessionId,
) -> Error {
    match error.raw_os_error() {
        Some(CHILD_SIDECAR_FAILURE_ERRNO) => {
            refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch)
        }
        Some(CHILD_APPARMOR_FAILURE_ERRNO) => {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation)
        }
        Some(CHILD_ISOLATION_FAILURE_ERRNO) => {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation)
        }
        Some(CHILD_USER_NAMESPACE_FAILURE_ERRNO) => {
            refused(MicroVmStage::Preflight, MicroVmRefusal::UserNamespaceDenied)
        }
        Some(libc::EACCES | libc::EPERM) => {
            refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation)
        }
        _ => failed(stage, session_id),
    }
}
fn failed(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone(), cause: None }
}

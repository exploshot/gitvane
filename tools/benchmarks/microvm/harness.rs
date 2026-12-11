use std::ffi::OsString;
#[cfg(target_os = "macos")]
use std::ffi::{CStr, CString};
use std::fmt;
#[cfg(target_os = "linux")]
use std::fs::File;
use std::future::Future;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
#[cfg(target_os = "macos")]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agents::microvm::backend::{
    BackendDriver, BackendHandle, BootTraceKind, BootTraceSnapshot, GuestExitFuture,
    RestoreFailureReason, ShareBinding, VmStartKind, VmStream,
};
use agents::microvm::overlay::ScratchLayer;
use agents::microvm::protocol::{GuestFrame, GuestHandshake, HOST_NONCE_BYTES, MountIdentity};
use agents::microvm::session::{
    GuestTransport, MicroVmSession, SessionBackend, SessionClock, SessionGateway, SessionRecords,
    SessionServices, SessionSpec,
};
use agents::microvm::share::WorktreeShare;
use agents::microvm::task_protocol;
use agents::{
    GuestTask, MAX_WORKER_OUTPUT_UPDATES, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerProcessProfile,
};
use serde::{Deserialize, Serialize};
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
};
use shared_types::agent_runtime::RunAttempt;
use shared_types::microvm::{GuestExit, SessionDescription, SessionEvent, TeardownReport};
use store::MicroVmRecord;

const SHA256_HEX_LENGTH: usize = 64;
const PERCENTILE_DENOMINATOR: usize = 100;
const P50: usize = 50;
const P95: usize = 95;
const MAX_HOST_FIELD_LENGTH: usize = 128;
const GUEST_TASK_DEADLINE: Duration = Duration::from_secs(30);
const FIRST_OUTPUT_HOST_GRACE: Duration = Duration::from_secs(10);
const FIRST_OUTPUT_DEADLINE: Duration = GUEST_TASK_DEADLINE
    .saturating_add(task_protocol::FRAME_DRAIN)
    .saturating_add(FIRST_OUTPUT_HOST_GRACE);
const GUEST_IO_BYTES: usize = 1024 * 1024;
const GUEST_IO_MODE: u32 = 0o644;
const GUEST_IO_CONTENT_BYTE: u8 = b'Z';
const GUEST_TRUE_PROGRAM: &str = "/bin/true";
const GUEST_PYTHON_PROGRAM: &str = "/bin/python3";
const GUEST_SHELL_PROGRAM: &str = "/bin/sh";
const GUEST_FIRST_OUTPUT_SCRIPT: &str = "printf x";
const GUEST_FIRST_OUTPUT_BYTES: &[u8] = b"x";
const GUEST_WORKTREE_PATH: &str = "/worktree";
const GUEST_IO_DIRECTORY_PREFIX: &str = "ngg-microvm-bench-";
const GUEST_IO_FILE: &str = "ngg-microvm-bench-payload";
const HOST_CLOCK_START_FILE: &str = "ngg-microvm-bench-clock-start";
const HOST_CLOCK_END_FILE: &str = "ngg-microvm-bench-clock-end";
const GUEST_IO_SCRIPT: &str = include_str!("guest_io.py");
const GUEST_PHASE_FAILED: &str = "guest command phase failed";
const GUEST_IO_INVALID: &str = "guest VirtioFS sample is incomplete or invalid";
const HOST_IO_INVALID: &str = "host worktree file differs from guest sample";
const STOP_GRACE: Duration = Duration::from_secs(5);
const OUTPUT_INVALID: &str = "first guest task output invalid";
const OUTPUT_EVENT_UNEXPECTED: &str = "unexpected first guest task session event";
const INVALID_CLOCK: &str = "measurement clock went backwards or overflowed";
const INVALID_DIGEST: &str = "invalid artifact digest";
const INVALID_HOST_FACTS: &str = "invalid host facts";
const SCRATCH_ROOT_ENV: &str = "GITVANE_MICROVM_SCRATCH_ROOT";
#[cfg(target_os = "linux")]
const FILESYSTEM_TYPE_PROGRAM: &str = "findmnt";
#[cfg(target_os = "linux")]
const FILESYSTEM_TYPE_ARGUMENTS: &[&str] = &["--noheadings", "--output", "FSTYPE", "--target"];
const MISSING_MILESTONE: &str = "session service did not reach measurement milestone";
const INVALID_RESOURCES: &str = "host resource observation failed";
const RESOURCE_RESIDUE: &str = "host resources remain after teardown";
const COLD_AND_WARM_START_REQUIRED: &str =
    "one cold boot or cold fallback and subsequent warm restore cycles required";
const FAILED_RECORD_STATUS: &str = "failed";
const NANOS_PER_SECOND: u64 = 1_000_000_000;
#[cfg(target_os = "linux")]
const BYTES_PER_KIB: u64 = 1024;
#[cfg(target_os = "linux")]
const LINUX_RUSAGE_KIB: u64 = 1024;
const FIRST_CYCLE_LABEL: &str = "first in-process cycle";
pub const DEFAULT_LIVE_CYCLES: usize = 20;
const COLD_DEFINITION: &str = "cold boot or cold fallback; preflight through guest handshake";
const WARM_DEFINITION: &str = "successful VM restore; preflight through guest handshake";
const RUNTIME_DIRECTORY: &str = "runtime";
const SCRATCH_DIRECTORY: &str = "scratch";
#[cfg(target_os = "macos")]
const SNAPSHOT_KEY_LENGTH: usize = 64;
#[cfg(target_os = "macos")]
const SNAPSHOT_LOCK_SUFFIX: &str = ".lock";
#[cfg(target_os = "macos")]
const SNAPSHOT_SHARE_SUFFIX: &str = ".share";
#[cfg(target_os = "macos")]
const SNAPSHOT_SHARE: &str = "empty-share";
#[cfg(target_os = "macos")]
const SNAPSHOT_SCRATCH: &str = "scratch.raw";
#[cfg(target_os = "macos")]
const SNAPSHOT_STATE: &str = "state.vzvmsave";
#[cfg(target_os = "macos")]
const SNAPSHOT_MACHINE_ID: &str = "machine-id";
#[cfg(target_os = "macos")]
const SNAPSHOT_MACHINE_ID_MAX_BYTES: u64 = 4096;
#[cfg(target_os = "macos")]
const SNAPSHOT_DIRECTORY_MODE: u32 = 0o700;
#[cfg(target_os = "macos")]
const SNAPSHOT_FILE_MODE: u32 = 0o600;
#[cfg(target_os = "macos")]
const SNAPSHOT_FILE_LINKS: u64 = 1;
#[cfg(target_os = "linux")]
const PS_WIDE_OPTION: &str = "-ww";
#[cfg(target_os = "linux")]
const PROC_FD_PATH_PREFIX: &str = "/proc/self/fd/";
#[cfg(target_os = "linux")]
const VMM_SOCKET_FLAG: &str = "--api-socket";
#[cfg(target_os = "linux")]
const SIDECAR_SOCKET_FLAG: &str = "--socket-path";

#[derive(Debug)]
pub enum MeasurementError {
    Refused(MicroVmRefusal),
    Session(Error),
    GuestExit {
        command: &'static str,
        code: i32,
    },
    FirstOutput {
        cause: FirstOutputFailure,
        console_tail: Option<Vec<u8>>,
    },
    Invalid(&'static str),
    Residue(Vec<TeardownResidue>),
    WithSecondary {
        primary: Box<Self>,
        secondary: Box<Self>,
    },
    FailedCycle {
        primary: Box<Self>,
        boot_trace: BootTraceSnapshot,
        restore_failure: Option<RestoreFailureReason>,
    },
}

#[derive(Debug)]
pub enum FirstOutputFailure {
    Deadline,
    Stream(Box<Error>),
}

impl MeasurementError {
    fn with_console_tail(self, console_tail: Option<Vec<u8>>) -> Self {
        match self {
            Self::FirstOutput { cause, .. } => Self::FirstOutput { cause, console_tail },
            Self::WithSecondary { primary, secondary } => Self::WithSecondary {
                primary: Box::new((*primary).with_console_tail(console_tail)),
                secondary,
            },
            Self::FailedCycle { primary, boot_trace, restore_failure } => Self::FailedCycle {
                primary: Box::new((*primary).with_console_tail(console_tail)),
                boot_trace,
                restore_failure,
            },
            other => other,
        }
    }

    fn with_secondary(self, secondary: Self) -> Self {
        Self::WithSecondary { primary: Box::new(self), secondary: Box::new(secondary) }
    }

    pub(crate) fn with_boot_trace(self, boot_trace: BootTraceSnapshot) -> Self {
        let restore_failure = restore_failure_from_trace(&boot_trace);
        Self::FailedCycle { primary: Box::new(self), boot_trace, restore_failure }
    }

    pub fn failed_cycle_trace(&self) -> Option<(&BootTraceSnapshot, Option<RestoreFailureReason>)> {
        match self {
            Self::FailedCycle { boot_trace, restore_failure, .. } => {
                Some((boot_trace, restore_failure.clone()))
            }
            Self::WithSecondary { primary, .. } => primary.failed_cycle_trace(),
            _ => None,
        }
    }
}

impl fmt::Display for MeasurementError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => write!(formatter, "microVM measurement refused: {reason}"),
            Self::Session(error) => {
                write!(formatter, "microVM measurement session failed: {error}")
            }
            Self::GuestExit { command, code } => {
                write!(formatter, "microVM guest command {command} exited with code {code}")
            }
            Self::FirstOutput { cause, console_tail } => {
                match cause {
                    FirstOutputFailure::Deadline => {
                        formatter.write_str("first guest task output deadline expired")?
                    }
                    FirstOutputFailure::Stream(error) => {
                        write!(formatter, "first guest task stream failed: {error}")?
                    }
                }
                if let Some(bytes) = console_tail {
                    write!(formatter, "; guest console tail bytes: {}", bytes.len())?;
                }
                Ok(())
            }
            Self::Invalid(reason) => write!(formatter, "invalid microVM measurement: {reason}"),
            Self::Residue(items) => write!(formatter, "microVM teardown left residue: {items:?}"),
            Self::WithSecondary { primary, secondary } => {
                write!(formatter, "{primary}; secondary failure: {secondary}")
            }
            Self::FailedCycle { primary, restore_failure, .. } => {
                write!(formatter, "{primary}; restore failure: {restore_failure:?}")
            }
        }
    }
}

impl From<Error> for MeasurementError {
    fn from(error: Error) -> Self {
        match error {
            Error::MicroVmRefused { reason: MicroVmRefusal::MissingKvm, .. } => {
                Self::Refused(MicroVmRefusal::MissingKvm)
            }
            Error::MicroVmRefused { reason: MicroVmRefusal::MissingEntitlement, .. } => {
                Self::Refused(MicroVmRefusal::MissingEntitlement)
            }
            Error::MicroVmTeardown { residue, .. } => Self::Residue(residue),
            other => Self::Session(other),
        }
    }
}

pub type MeasurementResult<T> = std::result::Result<T, MeasurementError>;
pub type MeasurementFuture<'a, T> = Pin<Box<dyn Future<Output = MeasurementResult<T>> + Send + 'a>>;

pub trait MeasurementClock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct MonotonicClock;

impl MeasurementClock for MonotonicClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct HostFacts {
    pub os: String,
    pub architecture: String,
    pub cpu_model: String,
    pub kernel_version: String,
    pub ram_bytes: u64,
    pub signing_mode: String,
    pub scratch_filesystem: String,
}

pub trait HostProbe: Send + Sync {
    fn inspect(&self) -> MeasurementResult<HostFacts>;
}

pub struct NativeHostProbe;

impl HostProbe for NativeHostProbe {
    fn inspect(&self) -> MeasurementResult<HostFacts> {
        #[cfg(target_os = "linux")]
        {
            File::open("/dev/kvm")
                .map_err(|_| MeasurementError::Refused(MicroVmRefusal::MissingKvm))?;
            let cpu_model = std::fs::read_to_string("/proc/cpuinfo")
                .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?
                .lines()
                .find_map(|line| line.strip_prefix("model name\t: "))
                .ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))?
                .to_owned();
            let facts = HostFacts {
                os: "Linux".to_owned(),
                architecture: command_output("uname", &["-m"])?,
                cpu_model,
                kernel_version: command_output("uname", &["-r"])?,
                ram_bytes: host_ram_bytes()?,
                signing_mode: "not_applicable".to_owned(),
                scratch_filesystem: scratch_filesystem()?,
            };
            facts.validate()?;
            Ok(facts)
        }
        #[cfg(target_os = "macos")]
        {
            agents::microvm::session::native_virtualization_available()
                .map_err(MeasurementError::from)?;
            let facts = HostFacts {
                os: command_output("sw_vers", &["-productVersion"])?,
                architecture: command_output("uname", &["-m"])?,
                cpu_model: mac_cpu_model()?,
                kernel_version: command_output("uname", &["-r"])?,
                ram_bytes: host_ram_bytes()?,
                signing_mode: signing_mode()?,
                scratch_filesystem: scratch_filesystem()?,
            };
            facts.validate()?;
            Ok(facts)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(MeasurementError::Refused(MicroVmRefusal::InsufficientIsolation))
        }
    }
}

#[cfg(target_os = "macos")]
fn mac_cpu_model() -> MeasurementResult<String> {
    let report = command_output("system_profiler", &["SPHardwareDataType"])?;
    report
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("Chip:")
                .or_else(|| line.trim().strip_prefix("Processor Name:"))
        })
        .map(|value| value.trim().to_owned())
        .ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))
}

fn command_output(program: &str, args: &[&str]) -> MeasurementResult<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    if !output.status.success() {
        return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))
}

#[cfg(target_os = "linux")]
fn host_ram_bytes() -> MeasurementResult<u64> {
    let memory = std::fs::read_to_string("/proc/meminfo")
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    let kib = memory
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|line| line.split_whitespace().next())
        .ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))?
        .parse::<u64>()
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    kib.checked_mul(BYTES_PER_KIB).ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))
}

#[cfg(target_os = "macos")]
fn host_ram_bytes() -> MeasurementResult<u64> {
    command_output("sysctl", &["-n", "hw.memsize"])?
        .parse()
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))
}

fn scratch_root() -> MeasurementResult<PathBuf> {
    let path = std::env::var_os(SCRATCH_ROOT_ENV)
        .map(PathBuf::from)
        .ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    if !path.is_absolute() {
        return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
    }
    Ok(path)
}

#[cfg(target_os = "linux")]
fn scratch_filesystem() -> MeasurementResult<String> {
    let path = scratch_root()?;
    command_output(
        FILESYSTEM_TYPE_PROGRAM,
        &[
            FILESYSTEM_TYPE_ARGUMENTS,
            &[path.to_str().ok_or(MeasurementError::Invalid(INVALID_HOST_FACTS))?],
        ]
        .concat(),
    )
}

#[cfg(target_os = "macos")]
fn scratch_filesystem() -> MeasurementResult<String> {
    let path = CString::new(scratch_root()?.as_os_str().as_bytes())
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    let mut facts = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(path.as_ptr(), facts.as_mut_ptr()) } != 0 {
        return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
    }
    let facts = unsafe { facts.assume_init() };
    unsafe { CStr::from_ptr(facts.f_fstypename.as_ptr()) }
        .to_str()
        .map(str::to_owned)
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))
}

#[cfg(target_os = "macos")]
fn signing_mode() -> MeasurementResult<String> {
    let executable =
        std::env::current_exe().map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    let output = Command::new("codesign")
        .args(["-dv", "--verbose=2"])
        .arg(executable)
        .output()
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    if !output.status.success() {
        return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
    }
    let details = std::str::from_utf8(&output.stderr)
        .map_err(|_| MeasurementError::Invalid(INVALID_HOST_FACTS))?;
    if details.lines().any(|line| line == "Signature=adhoc") {
        Ok("ad_hoc".to_owned())
    } else if details.lines().any(|line| line.starts_with("Authority=")) {
        Ok("certificate".to_owned())
    } else {
        Err(MeasurementError::Invalid(INVALID_HOST_FACTS))
    }
}

impl HostFacts {
    fn validate(&self) -> MeasurementResult<()> {
        if self.ram_bytes == 0 {
            return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
        }
        for value in [
            &self.os,
            &self.architecture,
            &self.cpu_model,
            &self.kernel_version,
            &self.signing_mode,
            &self.scratch_filesystem,
        ] {
            if value.is_empty()
                || value.len() > MAX_HOST_FIELD_LENGTH
                || value.chars().any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
            {
                return Err(MeasurementError::Invalid(INVALID_HOST_FACTS));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ArtifactDigests {
    pub manifest_sha256: String,
    pub kernel_sha256: String,
    pub rootfs_sha256: String,
    pub sidecar_sha256: Option<String>,
    pub sizes: ArtifactSizes,
}

#[derive(Clone, Debug, Serialize)]
pub struct ArtifactSizes {
    pub manifest_bytes: u64,
    pub kernel_bytes: u64,
    pub rootfs_bytes: u64,
    pub sidecar_bytes: Option<u64>,
}

impl ArtifactDigests {
    fn validate(&self) -> MeasurementResult<()> {
        if self.sizes.manifest_bytes == 0
            || self.sizes.kernel_bytes == 0
            || self.sizes.rootfs_bytes == 0
            || self.sizes.sidecar_bytes == Some(0)
            || self.sidecar_sha256.is_some() != self.sizes.sidecar_bytes.is_some()
        {
            return Err(MeasurementError::Invalid(INVALID_DIGEST));
        }
        for digest in [
            Some(&self.manifest_sha256),
            Some(&self.kernel_sha256),
            Some(&self.rootfs_sha256),
            self.sidecar_sha256.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if digest.len() != SHA256_HEX_LENGTH
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            {
                return Err(MeasurementError::Invalid(INVALID_DIGEST));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CycleTimings {
    pub preflight_ns: u64,
    pub boot_to_handshake_ns: u64,
    pub spawn_ns: u64,
    pub first_output_ns: u64,
    pub stop_ns: u64,
    pub teardown_ns: u64,
    pub first_output_bytes: usize,
    pub first_output_bytes_per_second: u64,
    pub guest_true_exit_code: i32,
    pub virtiofs: GuestIoSample,
    pub boot_trace: Option<BootTraceSnapshot>,
    pub restore_failure: Option<RestoreFailureReason>,
    pub start_kind: Option<VmStartKind>,
}

pub fn restore_failure_from_trace(trace: &BootTraceSnapshot) -> Option<RestoreFailureReason> {
    trace.events.iter().find_map(|event| match &event.kind {
        BootTraceKind::VzRestoreCompleted { failure } => failure.clone(),
        _ => None,
    })
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct GuestIoSample {
    pub write_start_ns: u64,
    pub write_end_ns: u64,
    pub read_start_ns: u64,
    pub read_end_ns: u64,
    pub bytes: usize,
    pub write_bytes_per_second: u64,
    pub read_bytes_per_second: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestIoTimes {
    pub write_start_ns: u64,
    pub write_end_ns: u64,
    pub read_start_ns: u64,
    pub read_end_ns: u64,
    pub bytes: usize,
}

fn filesystem_clock(marker: &Path) -> MeasurementResult<std::time::SystemTime> {
    std::fs::File::create(marker)
        .and_then(|file| file.metadata())
        .and_then(|metadata| metadata.modified())
        .map_err(|_| MeasurementError::Invalid(HOST_IO_INVALID))
}

pub fn guest_io_sample(times: GuestIoTimes) -> MeasurementResult<GuestIoSample> {
    if times.bytes != GUEST_IO_BYTES
        || times.write_start_ns >= times.write_end_ns
        || times.write_end_ns > times.read_start_ns
        || times.read_start_ns >= times.read_end_ns
    {
        return Err(MeasurementError::Invalid(GUEST_IO_INVALID));
    }
    let rate = |duration| {
        u64::try_from(times.bytes)
            .ok()
            .and_then(|bytes| bytes.checked_mul(NANOS_PER_SECOND))
            .and_then(|bytes| bytes.checked_div(duration))
            .filter(|rate| *rate > 0)
            .ok_or(MeasurementError::Invalid(GUEST_IO_INVALID))
    };
    Ok(GuestIoSample {
        write_start_ns: times.write_start_ns,
        write_end_ns: times.write_end_ns,
        read_start_ns: times.read_start_ns,
        read_end_ns: times.read_end_ns,
        bytes: times.bytes,
        write_bytes_per_second: rate(times.write_end_ns - times.write_start_ns)?,
        read_bytes_per_second: rate(times.read_end_ns - times.read_start_ns)?,
    })
}

fn guest_task(program: &str, arguments: &[&str]) -> MeasurementResult<GuestTask> {
    let profile = WorkerProcessProfile::new(
        PathBuf::from(program),
        arguments.iter().map(|argument| OsString::from(*argument)).collect(),
        Vec::new(),
    )
    .map_err(|_| MeasurementError::Invalid(GUEST_PHASE_FAILED))?;
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: GUEST_TASK_DEADLINE,
            termination_grace: STOP_GRACE,
            drain_deadline: STOP_GRACE,
            output_updates: MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .map_err(|_| MeasurementError::Invalid(GUEST_PHASE_FAILED))
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ResourceSnapshot {
    pub vmm_pids: Vec<u32>,
    pub in_process_vm_active: bool,
    pub virtiofsd_pids: Vec<u32>,
    pub mounts: Vec<String>,
    pub sockets: Vec<String>,
    pub scratch_dirs: Vec<String>,
    pub scratch_files: Vec<String>,
    pub host_peak_rss_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ResourceCycle {
    pub before: ResourceSnapshot,
    pub during: Option<ResourceSnapshot>,
    pub after: ResourceSnapshot,
}

pub trait ResourceProbe: Send + Sync {
    fn snapshot(&self) -> MeasurementResult<ResourceSnapshot>;
}

pub struct NativeResourceProbe {
    pub roots: Arc<Mutex<Vec<PathBuf>>>,
}

impl ResourceProbe for NativeResourceProbe {
    fn snapshot(&self) -> MeasurementResult<ResourceSnapshot> {
        let roots = self.roots.lock().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let mut snapshot = ResourceSnapshot::default();
        #[cfg(target_os = "linux")]
        {
            let process_lines = command_output("ps", &[PS_WIDE_OPTION, "-axo", "pid=,command="])?;
            (snapshot.vmm_pids, snapshot.virtiofsd_pids) =
                owned_process_pids(&process_lines, &roots)?;
        }
        let mounts = command_output("mount", &[])?;
        snapshot.mounts = owned_mounts(&mounts, &roots);
        for (index, root) in roots.iter().enumerate() {
            for name in [RUNTIME_DIRECTORY, SCRATCH_DIRECTORY] {
                let directory = root.join(name);
                if directory.exists() {
                    scan_resources(&directory, root, index, &mut snapshot)?;
                }
            }
        }
        snapshot.vmm_pids.sort_unstable();
        snapshot.virtiofsd_pids.sort_unstable();
        snapshot.mounts.sort_unstable();
        snapshot.sockets.sort_unstable();
        snapshot.scratch_dirs.sort_unstable();
        snapshot.scratch_files.sort_unstable();
        snapshot.host_peak_rss_bytes = host_peak_rss_bytes()?;
        Ok(snapshot)
    }
}

pub(crate) fn owned_mounts(mount_lines: &str, roots: &[PathBuf]) -> Vec<String> {
    let mut mounts = Vec::new();
    for line in mount_lines.lines() {
        let Some((_, location)) = line.split_once(" on ") else {
            continue;
        };
        let target = location
            .split_once(" type ")
            .or_else(|| location.split_once(" ("))
            .map(|(target, _)| Path::new(target));
        let Some(target) = target else {
            continue;
        };
        for (index, root) in roots.iter().enumerate() {
            if let Ok(relative) = target.strip_prefix(root) {
                mounts.push(format!("{index}/{}", relative.display()));
            }
        }
    }
    mounts
}

#[cfg(target_os = "linux")]
pub(crate) fn owned_process_pids(
    process_lines: &str,
    roots: &[PathBuf],
) -> MeasurementResult<(Vec<u32>, Vec<u32>)> {
    let runtime_paths: Vec<_> = roots.iter().map(|root| root.join(RUNTIME_DIRECTORY)).collect();
    let mut vmm_pids = Vec::new();
    let mut virtiofsd_pids = Vec::new();
    for line in process_lines.lines() {
        let mut fields = line.split_whitespace();
        let pid = fields.next().and_then(|value| value.parse::<u32>().ok());
        let executable = fields.next();
        let Some(pid) = pid else {
            continue;
        };
        let Some(executable) = executable else {
            continue;
        };
        let descriptor = executable
            .strip_prefix(PROC_FD_PATH_PREFIX)
            .and_then(|value| value.parse::<u32>().ok())
            .is_some();
        let name = Path::new(executable).file_name().and_then(|value| value.to_str());
        let args: Vec<_> = fields.collect();
        let owns_socket = |flag: &str| {
            args.windows(2).any(|pair| {
                pair[0] == flag
                    && runtime_paths.iter().any(|root| Path::new(pair[1]).starts_with(root))
            })
        };
        if (descriptor || name == Some("cloud-hypervisor")) && owns_socket(VMM_SOCKET_FLAG) {
            vmm_pids.push(pid);
        } else if (descriptor || name == Some("virtiofsd")) && owns_socket(SIDECAR_SOCKET_FLAG) {
            virtiofsd_pids.push(pid);
        }
    }
    vmm_pids.sort_unstable();
    virtiofsd_pids.sort_unstable();
    Ok((vmm_pids, virtiofsd_pids))
}

fn scan_resources(
    directory: &Path,
    root: &Path,
    index: usize,
    snapshot: &mut ResourceSnapshot,
) -> MeasurementResult<()> {
    for entry in
        std::fs::read_dir(directory).map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?
    {
        let entry = entry.map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let relative =
            path.strip_prefix(root).map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        #[cfg(target_os = "macos")]
        if relative == Path::new(SCRATCH_DIRECTORY).join(agents::microvm::MACOS_SNAPSHOT_DIRECTORY)
            && snapshot_cache_valid(&path)?
        {
            continue;
        }
        let identifier = format!("{index}/{}", relative.display());
        if kind.is_socket() {
            snapshot.sockets.push(identifier);
        } else if kind.is_dir() {
            if relative.starts_with(SCRATCH_DIRECTORY) {
                snapshot.scratch_dirs.push(identifier);
            }
            scan_resources(&path, root, index, snapshot)?;
        } else if relative.starts_with(SCRATCH_DIRECTORY) {
            snapshot.scratch_files.push(identifier);
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn snapshot_cache_valid(path: &Path) -> MeasurementResult<bool> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
    if !metadata.is_dir()
        || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Ok(false);
    }
    let entries =
        std::fs::read_dir(path).map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
    let mut templates = Vec::new();
    let mut shares = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { return Ok(false) };
        let (key, is_lock, is_share) = match name.strip_suffix(SNAPSHOT_LOCK_SUFFIX) {
            Some(key) => (key, true, false),
            None => match name.strip_suffix(SNAPSHOT_SHARE_SUFFIX) {
                Some(key) => (key, false, true),
                None => (name, false, false),
            },
        };
        if key.len() != SNAPSHOT_KEY_LENGTH
            || !key.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Ok(false);
        }
        if is_lock {
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
            if !metadata.is_file()
                || metadata.mode() & 0o777 != SNAPSHOT_FILE_MODE
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.nlink() != SNAPSHOT_FILE_LINKS
                || metadata.len() != 0
            {
                return Ok(false);
            }
            continue;
        }
        if is_share {
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
            if !metadata.is_dir()
                || metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE
                || metadata.uid() != unsafe { libc::geteuid() }
                || std::fs::read_dir(entry.path())
                    .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?
                    .next()
                    .is_some()
            {
                return Ok(false);
            }
            shares.push(key.to_owned());
            continue;
        }
        if !entry.file_type().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?.is_dir()
            || !snapshot_template_complete(&entry.path())?
        {
            return Ok(false);
        }
        templates.push(key.to_owned());
    }
    Ok(templates.len() == shares.len() && shares.iter().all(|share| templates.contains(share)))
}

#[cfg(target_os = "macos")]
fn snapshot_template_complete(path: &Path) -> MeasurementResult<bool> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
    if metadata.mode() & 0o777 != SNAPSHOT_DIRECTORY_MODE {
        return Ok(false);
    }
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Ok(false);
    }
    let entries =
        std::fs::read_dir(path).map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { return Ok(false) };
        let kind = entry.file_type().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let metadata =
            entry.metadata().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        let valid = if name == SNAPSHOT_SHARE {
            kind.is_dir()
                && metadata.mode() & 0o777 == SNAPSHOT_DIRECTORY_MODE
                && metadata.uid() == unsafe { libc::geteuid() }
                && std::fs::read_dir(entry.path())
                    .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?
                    .next()
                    .is_none()
        } else if name == SNAPSHOT_SCRATCH || name == SNAPSHOT_STATE || name == SNAPSHOT_MACHINE_ID
        {
            kind.is_file()
                && metadata.mode() & 0o777 == SNAPSHOT_FILE_MODE
                && metadata.uid() == unsafe { libc::geteuid() }
                && metadata.nlink() == SNAPSHOT_FILE_LINKS
                && metadata.len() > 0
                && (name != SNAPSHOT_MACHINE_ID || metadata.len() <= SNAPSHOT_MACHINE_ID_MAX_BYTES)
        } else {
            false
        };
        if !valid {
            return Ok(false);
        }
        names.push(name.to_owned());
    }
    names.sort_unstable();
    Ok(names.iter().map(String::as_str).eq([
        SNAPSHOT_SHARE,
        SNAPSHOT_MACHINE_ID,
        SNAPSHOT_SCRATCH,
        SNAPSHOT_STATE,
    ]))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn host_peak_rss_bytes() -> MeasurementResult<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return Err(MeasurementError::Invalid(INVALID_RESOURCES));
    }
    let usage = unsafe { usage.assume_init() };
    let value =
        u64::try_from(usage.ru_maxrss).map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
    #[cfg(target_os = "linux")]
    {
        value.checked_mul(LINUX_RUSAGE_KIB).ok_or(MeasurementError::Invalid(INVALID_RESOURCES))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(value)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn host_peak_rss_bytes() -> MeasurementResult<u64> {
    Err(MeasurementError::Invalid(INVALID_RESOURCES))
}

#[derive(Clone, Debug, Serialize)]
pub struct BootPercentiles {
    pub samples: usize,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub max_ns: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TeardownPercentiles {
    pub samples: usize,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub max_ns: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct MeasurementRecord {
    pub host: HostFacts,
    pub digests: ArtifactDigests,
    pub repetitions: usize,
    pub cycles: Vec<CycleTimings>,
    pub first_cycle_start_ns: u64,
    pub first_cycle_label: &'static str,
    pub subsequent_start: Option<BootPercentiles>,
    pub spawn: BootPercentiles,
    pub cold_definition: &'static str,
    pub warm_definition: &'static str,
    pub cold_start: Option<BootPercentiles>,
    pub warm_start: Option<BootPercentiles>,
    pub teardown: TeardownPercentiles,
    pub residue: Vec<TeardownResidue>,
    pub resources: Vec<ResourceCycle>,
}

pub fn require_warm_restores(
    record: &MeasurementRecord,
    expected_cycles: usize,
) -> MeasurementResult<()> {
    if expected_cycles < 2
        || record.repetitions != expected_cycles
        || record.cycles.len() != expected_cycles
        || !matches!(
            &record.cycles[0].start_kind,
            Some(VmStartKind::ColdBoot | VmStartKind::ColdBootFallback(_))
        )
        || record.cycles.iter().skip(1).any(|cycle| cycle.start_kind != Some(VmStartKind::Restore))
        || record.cycles.iter().skip(1).any(|cycle| cycle.restore_failure.is_some())
        || record.cycles.iter().skip(1).any(|cycle| {
            !cycle.boot_trace.as_ref().is_some_and(|trace| {
                trace.events.iter().any(|event| {
                    matches!(&event.kind, BootTraceKind::VzRestoreCompleted { failure: None })
                })
            })
        })
        || record.cold_start.as_ref().map(|sample| sample.samples) != Some(1)
        || record.warm_start.as_ref().map(|sample| sample.samples) != Some(expected_cycles - 1)
    {
        return Err(MeasurementError::Invalid(COLD_AND_WARM_START_REQUIRED));
    }
    Ok(())
}

#[derive(Serialize)]
pub struct FailedMeasurementRecord<'a> {
    pub status: &'static str,
    pub boot_trace: &'a BootTraceSnapshot,
    pub restore_failure: Option<RestoreFailureReason>,
}

pub fn failed_measurement_record(error: &MeasurementError) -> Option<FailedMeasurementRecord<'_>> {
    error.failed_cycle_trace().map(|(boot_trace, restore_failure)| FailedMeasurementRecord {
        status: FAILED_RECORD_STATUS,
        boot_trace,
        restore_failure,
    })
}

#[derive(Serialize)]
pub struct RejectedMeasurementRecord<'a> {
    pub status: &'static str,
    pub error: String,
    pub restore_failure: Option<RestoreFailureReason>,
    pub measurement: &'a MeasurementRecord,
}

pub fn rejected_measurement_record<'a>(
    record: &'a MeasurementRecord,
    error: &MeasurementError,
) -> RejectedMeasurementRecord<'a> {
    RejectedMeasurementRecord {
        status: FAILED_RECORD_STATUS,
        error: error.to_string(),
        restore_failure: record
            .cycles
            .iter()
            .skip(1)
            .find_map(|cycle| cycle.restore_failure.clone()),
        measurement: record,
    }
}

pub trait SessionCycle: Send {
    fn run(&mut self) -> MeasurementFuture<'_, CycleTimings>;
    fn in_cycle_snapshot(&self) -> MeasurementResult<Option<ResourceSnapshot>>;
    fn in_process_vm_active(&self) -> MeasurementResult<bool>;
}

#[derive(Default)]
struct Milestones {
    preflight_end: Option<Instant>,
    handshake: Option<Instant>,
    backend_stopped: Option<Instant>,
}

type SharedMilestones = Arc<Mutex<Milestones>>;

enum Milestone {
    Preflight,
    Handshake,
    BackendStopped,
}

fn mark(kind: Milestone, marks: &SharedMilestones, clock: &dyn MeasurementClock) -> Result<()> {
    let mut marks = marks.lock().map_err(|_| Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    })?;
    let slot = match kind {
        Milestone::Preflight => &mut marks.preflight_end,
        Milestone::Handshake => &mut marks.handshake,
        Milestone::BackendStopped => &mut marks.backend_stopped,
    };
    *slot = Some(clock.now());
    Ok(())
}

struct MeasuredBackend {
    inner: Arc<dyn SessionBackend>,
    marks: SharedMilestones,
    clock: Arc<dyn MeasurementClock>,
    launched: Arc<Mutex<Option<Arc<BackendHandle>>>>,
    #[cfg(target_os = "macos")]
    failed_trace: Arc<Mutex<Option<BootTraceSnapshot>>>,
}

impl SessionBackend for MeasuredBackend {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()> {
        self.inner.verify_artifacts(spec)
    }
    fn verify_host(&self, spec: &SessionSpec) -> Result<()> {
        self.inner.verify_host(spec)
    }
    fn verify_sandbox(&self, spec: &SessionSpec) -> Result<()> {
        self.inner.verify_sandbox(spec)
    }
    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle> {
        mark(Milestone::Preflight, &self.marks, self.clock.as_ref())?;
        #[cfg(target_os = "macos")]
        agents::microvm::backend::macos_take_failed_boot_trace_for_test().map_err(|_| {
            Error::MicroVmRefused {
                stage: MicroVmStage::Boot,
                reason: MicroVmRefusal::InsufficientIsolation,
            }
        })?;
        let launched = self.inner.launch(spec, share, scratch);
        #[cfg(target_os = "macos")]
        if launched.is_err() {
            let trace = agents::microvm::backend::macos_take_failed_boot_trace_for_test().map_err(
                |_| Error::MicroVmRefused {
                    stage: MicroVmStage::Boot,
                    reason: MicroVmRefusal::InsufficientIsolation,
                },
            )?;
            *self.failed_trace.lock().map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Boot,
                reason: MicroVmRefusal::InsufficientIsolation,
            })? = trace;
        }
        let inner = Arc::new(launched?);
        *self.launched.lock().map_err(|_| Error::MicroVmRefused {
            stage: MicroVmStage::Boot,
            reason: MicroVmRefusal::InsufficientIsolation,
        })? = Some(Arc::clone(&inner));
        Ok(BackendHandle::from_driver(Box::new(MeasuredDriver {
            inner,
            marks: Arc::clone(&self.marks),
            clock: Arc::clone(&self.clock),
        })))
    }
    fn recover(&self, record: &MicroVmRecord, attempt: RunAttempt) -> Result<TeardownReport> {
        self.inner.recover(record, attempt)
    }
}

struct MeasuredDriver {
    inner: Arc<BackendHandle>,
    marks: SharedMilestones,
    clock: Arc<dyn MeasurementClock>,
}

impl BackendDriver for MeasuredDriver {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.inner.console_tail()
    }
    fn boot_trace(&self) -> Result<Option<BootTraceSnapshot>> {
        self.inner.boot_trace()
    }
    fn record_boot_event(&self, kind: BootTraceKind) -> Result<()> {
        self.inner.record_boot_event(kind)
    }

    fn probe_liveness(&self) -> Result<bool> {
        self.inner.probe_liveness()
    }
    fn share_binding(&self) -> ShareBinding {
        self.inner.share_binding()
    }

    fn recovery_identity(&self) -> Result<Option<String>> {
        self.inner.recovery_identity()
    }

    fn in_process_vm_active(&self) -> Result<bool> {
        self.inner.in_process_vm_active()
    }

    fn stop(&self, grace: Duration) -> Result<GuestExit> {
        let result = self.inner.stop(grace);
        mark(Milestone::BackendStopped, &self.marks, self.clock.as_ref())?;
        result
    }
    fn wait(&self) -> GuestExitFuture<'_> {
        Box::pin(self.inner.wait())
    }
    fn connect_vsock(&self, port: u32) -> Result<Box<dyn VmStream>> {
        self.inner.connect_vsock(port)
    }
}

struct MeasuredTransport {
    inner: Arc<dyn GuestTransport>,
    marks: SharedMilestones,
    clock: Arc<dyn MeasurementClock>,
    resource_probe: Arc<Mutex<Option<Arc<dyn ResourceProbe>>>>,
    in_cycle: Arc<Mutex<Option<ResourceSnapshot>>>,
}

impl GuestTransport for MeasuredTransport {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake> {
        let handshake = self.inner.handshake(backend, description, nonce, mount_identity)?;
        mark(Milestone::Handshake, &self.marks, self.clock.as_ref())?;
        let probe = self
            .resource_probe
            .lock()
            .map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InsufficientIsolation,
            })?
            .clone();
        if let Some(probe) = probe {
            let mut sample = probe.snapshot().map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InsufficientIsolation,
            })?;
            sample.in_process_vm_active = backend.in_process_vm_active()?;
            *self.in_cycle.lock().map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InsufficientIsolation,
            })? = Some(sample);
        }
        Ok(handshake)
    }
    fn send(&self, frame: GuestFrame) -> Result<()> {
        self.inner.send(frame)
    }
    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame> {
        self.inner.exchange(frame)
    }
    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame> {
        self.inner.exchange_bounded(frame, timeout)
    }
    fn abort_exchange(&self) -> Result<()> {
        self.inner.abort_exchange()
    }
    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        self.inner.next()
    }
    fn close_stdin(&self, sequence: u64) -> Result<()> {
        self.inner.close_stdin(sequence)
    }
    fn close(&self, id: &MicroVmSessionId) -> Result<()> {
        self.inner.close(id)
    }
    fn open_mcp(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>> {
        self.inner.open_mcp(backend, hello)
    }
    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()> {
        self.inner.start_egress(backend, session, nonce, capability)
    }
}

pub struct MicroVmCycle {
    spec: Option<SessionSpec>,
    services: SessionServices,
    clock: Arc<dyn MeasurementClock>,
    marks: SharedMilestones,
    resource_probe: Arc<Mutex<Option<Arc<dyn ResourceProbe>>>>,
    in_cycle: Arc<Mutex<Option<ResourceSnapshot>>>,
    launched: Arc<Mutex<Option<Arc<BackendHandle>>>>,
    failed_trace: Arc<Mutex<Option<BootTraceSnapshot>>>,
    console_capture: Option<Arc<Mutex<Option<Vec<u8>>>>>,
}

impl MicroVmCycle {
    pub fn new(
        spec: SessionSpec,
        backend: Arc<dyn SessionBackend>,
        records: Arc<dyn SessionRecords>,
        gateway: Arc<dyn SessionGateway>,
        transport: Arc<dyn GuestTransport>,
        session_clock: Arc<dyn SessionClock>,
        clock: Arc<dyn MeasurementClock>,
    ) -> Self {
        let marks = Arc::new(Mutex::new(Milestones::default()));
        let resource_probe = Arc::new(Mutex::new(None));
        let in_cycle = Arc::new(Mutex::new(None));
        let launched = Arc::new(Mutex::new(None));
        let failed_trace = Arc::new(Mutex::new(None));
        let services = SessionServices::new(
            Arc::new(MeasuredBackend {
                inner: backend,
                marks: Arc::clone(&marks),
                clock: Arc::clone(&clock),
                launched: Arc::clone(&launched),
                #[cfg(target_os = "macos")]
                failed_trace: Arc::clone(&failed_trace),
            }),
            records,
            gateway,
            Arc::new(MeasuredTransport {
                inner: transport,
                marks: Arc::clone(&marks),
                clock: Arc::clone(&clock),
                resource_probe: Arc::clone(&resource_probe),
                in_cycle: Arc::clone(&in_cycle),
            }),
            session_clock,
        );
        Self {
            spec: Some(spec),
            services,
            clock,
            marks,
            resource_probe,
            in_cycle,
            launched,
            failed_trace,
            console_capture: None,
        }
    }

    pub fn with_console_capture(mut self, capture: Arc<Mutex<Option<Vec<u8>>>>) -> Self {
        self.console_capture = Some(capture);
        self
    }

    pub fn with_resource_probe(self, probe: Arc<dyn ResourceProbe>) -> MeasurementResult<Self> {
        *self.resource_probe.lock().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))? =
            Some(probe);
        Ok(self)
    }
}

impl SessionCycle for MicroVmCycle {
    fn in_process_vm_active(&self) -> MeasurementResult<bool> {
        let mut launched =
            self.launched.lock().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?;
        launched
            .take()
            .ok_or(MeasurementError::Invalid(INVALID_RESOURCES))?
            .in_process_vm_active()
            .map_err(MeasurementError::from)
    }

    fn in_cycle_snapshot(&self) -> MeasurementResult<Option<ResourceSnapshot>> {
        self.in_cycle
            .lock()
            .map(|sample| sample.clone())
            .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))
    }

    fn run(&mut self) -> MeasurementFuture<'_, CycleTimings> {
        Box::pin(async {
            let spec =
                self.spec.take().ok_or(MeasurementError::Invalid("cycle already measured"))?;
            let worktree = spec.worktree_path().to_path_buf();
            let payload_dir = tempfile::Builder::new()
                .prefix(GUEST_IO_DIRECTORY_PREFIX)
                .tempdir_in(&worktree)
                .map_err(|_| MeasurementError::Invalid(HOST_IO_INVALID))?;
            let directory = payload_dir
                .path()
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or(MeasurementError::Invalid(HOST_IO_INVALID))?;
            let guest_io_path = format!("{GUEST_WORKTREE_PATH}/{directory}/{GUEST_IO_FILE}");
            let relative_io_path = format!("{directory}/{GUEST_IO_FILE}");
            let outcome = async {
                let start = self.clock.now();
                let (session, mut events) =
                    MicroVmSession::start(spec, self.services.clone()).await?;
                let spawned = self.clock.now();
                let guest_phase = async {
                    let first = tokio::time::timeout(
                        FIRST_OUTPUT_DEADLINE,
                        session.run_guest_task(&guest_task(
                            GUEST_SHELL_PROGRAM,
                            &["-c", GUEST_FIRST_OUTPUT_SCRIPT],
                        )?),
                    )
                    .await;
                    let first = match first {
                        Ok(Ok(result)) => result,
                        Ok(Err(error)) => {
                            return Err(MeasurementError::FirstOutput {
                                cause: FirstOutputFailure::Stream(Box::new(error)),
                                console_tail: None,
                            });
                        }
                        Err(_) => {
                            return Err(MeasurementError::FirstOutput {
                                cause: FirstOutputFailure::Deadline,
                                console_tail: None,
                            });
                        }
                    };
                    let first_output = self.clock.now();
                    if first.exit_code != 0
                        || first.stdout.as_slice() != GUEST_FIRST_OUTPUT_BYTES
                        || !first.stderr.is_empty()
                    {
                        return Err(MeasurementError::Invalid(OUTPUT_INVALID));
                    }
                    while let Ok(event) = events.try_recv() {
                        if matches!(
                            event,
                            SessionEvent::Stdout { .. }
                                | SessionEvent::Stderr { .. }
                                | SessionEvent::OutputTruncated { .. }
                                | SessionEvent::OutputFrameLimitExceeded { .. }
                                | SessionEvent::Exited { .. }
                        ) {
                            return Err(MeasurementError::Invalid(OUTPUT_EVENT_UNEXPECTED));
                        }
                    }
                    let true_result =
                        session.run_guest_task(&guest_task(GUEST_TRUE_PROGRAM, &[])?).await?;
                    if true_result.exit_code != 0 {
                        return Err(MeasurementError::GuestExit {
                            command: GUEST_TRUE_PROGRAM,
                            code: true_result.exit_code,
                        });
                    }
                    if !true_result.stdout.is_empty() || !true_result.stderr.is_empty() {
                        return Err(MeasurementError::Invalid(GUEST_PHASE_FAILED));
                    }
                    let host_start =
                        filesystem_clock(&payload_dir.path().join(HOST_CLOCK_START_FILE))?;
                    let byte_count = GUEST_IO_BYTES.to_string();
                    let mode = format!("{GUEST_IO_MODE:o}");
                    let content_byte = GUEST_IO_CONTENT_BYTE.to_string();
                    let io_result = session
                        .run_guest_task(&guest_task(
                            GUEST_PYTHON_PROGRAM,
                            &[
                                "-c",
                                GUEST_IO_SCRIPT,
                                &guest_io_path,
                                &byte_count,
                                &mode,
                                &content_byte,
                            ],
                        )?)
                        .await?;
                    let host_end = filesystem_clock(&payload_dir.path().join(HOST_CLOCK_END_FILE))?;
                    if io_result.exit_code != 0 {
                        return Err(MeasurementError::GuestExit {
                            command: GUEST_PYTHON_PROGRAM,
                            code: io_result.exit_code,
                        });
                    }
                    if !io_result.stderr.is_empty() {
                        return Err(MeasurementError::Invalid(GUEST_PHASE_FAILED));
                    }
                    let times: GuestIoTimes = serde_json::from_slice(&io_result.stdout)
                        .map_err(|_| MeasurementError::Invalid(GUEST_IO_INVALID))?;
                    let sample = guest_io_sample(times)?;
                    let root =
                        worktree.to_str().ok_or(MeasurementError::Invalid(HOST_IO_INVALID))?;
                    let inspection = git_engine::inspect_working_file(root, &relative_io_path)?;
                    if inspection.bytes.len() != GUEST_IO_BYTES
                        || inspection.bytes.iter().any(|byte| *byte != GUEST_IO_CONTENT_BYTE)
                        || inspection.mode != GUEST_IO_MODE
                        || inspection.modified < host_start
                        || inspection.modified > host_end
                    {
                        return Err(MeasurementError::Invalid(HOST_IO_INVALID));
                    }
                    Ok((first_output, first.stdout.len(), true_result.exit_code, sample))
                }
                .await;
                let (first_output, first_output_bytes, guest_true_exit_code, virtiofs) =
                    match guest_phase {
                        Ok(sample) => sample,
                        Err(error) => {
                            let cleanup = session.stop(STOP_GRACE).await;
                            return Err(match cleanup {
                                Ok(report)
                                    if !report.residue.is_empty()
                                        || !report.guest_stopped
                                        || !report.sidecars_reaped
                                        || !report.mounts_released
                                        || !report.overlay_removed =>
                                {
                                    error.with_secondary(MeasurementError::Residue(report.residue))
                                }
                                Ok(_) => error,
                                Err(secondary) => error.with_secondary(secondary.into()),
                            });
                        }
                    };
                let stop_started = self.clock.now();
                let report = session.stop(STOP_GRACE).await?;
                let teardown_end = self.clock.now();
                if !report.residue.is_empty()
                    || !report.guest_stopped
                    || !report.sidecars_reaped
                    || !report.mounts_released
                    || !report.overlay_removed
                {
                    return Err(MeasurementError::Residue(report.residue));
                }
                let marks =
                    self.marks.lock().map_err(|_| MeasurementError::Invalid(MISSING_MILESTONE))?;
                let preflight_end =
                    marks.preflight_end.ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
                let handshake =
                    marks.handshake.ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
                let backend_stopped =
                    marks.backend_stopped.ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
                let first_output_ns = elapsed(handshake, first_output)?;
                let first_output_bytes_per_second = u64::try_from(first_output_bytes)
                    .map_err(|_| MeasurementError::Invalid(INVALID_CLOCK))?
                    .checked_mul(NANOS_PER_SECOND)
                    .and_then(|bytes| bytes.checked_div(first_output_ns))
                    .ok_or(MeasurementError::Invalid(INVALID_CLOCK))?;
                let launched = self
                    .launched
                    .lock()
                    .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?
                    .clone()
                    .ok_or(MeasurementError::Invalid(MISSING_MILESTONE))?;
                let boot_trace = launched.boot_trace()?;
                let restore_failure = boot_trace.as_ref().and_then(restore_failure_from_trace);
                let start_kind = launched.start_timing().map(|timing| timing.kind);
                Ok(CycleTimings {
                    preflight_ns: elapsed(start, preflight_end)?,
                    boot_to_handshake_ns: elapsed(preflight_end, handshake)?,
                    spawn_ns: elapsed(start, spawned)?,
                    first_output_ns,
                    stop_ns: elapsed(stop_started, backend_stopped)?,
                    teardown_ns: elapsed(backend_stopped, teardown_end)?,
                    first_output_bytes,
                    first_output_bytes_per_second,
                    guest_true_exit_code,
                    virtiofs,
                    boot_trace,
                    restore_failure,
                    start_kind,
                })
            }
            .await;
            let capture_result = (|| -> MeasurementResult<Option<Vec<u8>>> {
                let Some(capture) = &self.console_capture else {
                    return Ok(None);
                };
                let launched = self
                    .launched
                    .lock()
                    .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?
                    .clone();
                let Some(backend) = launched else {
                    return Ok(None);
                };
                let console_tail = backend.console_tail().map_err(MeasurementError::from)?;
                *capture.lock().map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))? =
                    console_tail.clone();
                Ok(console_tail)
            })();
            let close_result =
                payload_dir.close().map_err(|_| MeasurementError::Invalid(HOST_IO_INVALID));
            match outcome {
                Ok(sample) => {
                    capture_result?;
                    close_result?;
                    Ok(sample)
                }
                Err(error) => {
                    let mut primary = match capture_result {
                        Ok(console_tail) => error.with_console_tail(console_tail),
                        Err(secondary) => error.with_secondary(secondary),
                    };
                    let failed_trace = self
                        .failed_trace
                        .lock()
                        .map_err(|_| MeasurementError::Invalid(INVALID_RESOURCES))?
                        .take();
                    if let Some(trace) = failed_trace {
                        primary = primary.with_boot_trace(trace);
                    }
                    if let Err(secondary) = close_result {
                        primary = primary.with_secondary(secondary);
                    }
                    Err(primary)
                }
            }
        })
    }
}

pub struct MeasurementSpec<'a> {
    pub cycles: usize,
    pub host: &'a dyn HostProbe,
    pub clock: Arc<dyn MeasurementClock>,
    pub digests: ArtifactDigests,
    pub resource_probe: Option<&'a dyn ResourceProbe>,
    pub cycle_factory:
        &'a dyn Fn(usize, Arc<dyn MeasurementClock>) -> MeasurementResult<Box<dyn SessionCycle>>,
}

pub async fn measure_microvm(spec: MeasurementSpec<'_>) -> MeasurementResult<MeasurementRecord> {
    if spec.cycles == 0 {
        return Err(MeasurementError::Invalid("cycle count must be positive"));
    }
    let host = spec.host.inspect()?;
    host.validate()?;
    spec.digests.validate()?;
    let mut cycles = Vec::with_capacity(spec.cycles);
    let mut resources = Vec::with_capacity(spec.cycles);
    for index in 0..spec.cycles {
        let mut cycle = (spec.cycle_factory)(index, Arc::clone(&spec.clock))?;
        let before = spec.resource_probe.map(|probe| probe.snapshot()).transpose()?;
        cycles.push(cycle.run().await?);
        let during = cycle.in_cycle_snapshot()?;
        if let Some(probe) = spec.resource_probe {
            let in_process_vm_active = cycle.in_process_vm_active()?;
            let mut after = probe.snapshot()?;
            after.in_process_vm_active = in_process_vm_active;
            let before = before.ok_or(MeasurementError::Invalid(INVALID_RESOURCES))?;
            if added(&before.vmm_pids, &after.vmm_pids)
                || after.in_process_vm_active
                || added(&before.virtiofsd_pids, &after.virtiofsd_pids)
                || added(&before.mounts, &after.mounts)
                || added(&before.sockets, &after.sockets)
                || added(&before.scratch_dirs, &after.scratch_dirs)
                || added(&before.scratch_files, &after.scratch_files)
            {
                return Err(MeasurementError::Invalid(RESOURCE_RESIDUE));
            }
            if during.is_none() {
                return Err(MeasurementError::Invalid(INVALID_RESOURCES));
            }
            resources.push(ResourceCycle { before, during, after });
        }
    }
    let first_cycle_start_ns =
        start_duration(cycles.first().ok_or(MeasurementError::Invalid("missing measured cycle"))?)?;
    let subsequent_start = if cycles.len() > 1 {
        let values: Vec<u64> =
            cycles.iter().skip(1).map(start_duration).collect::<MeasurementResult<_>>()?;
        boot_percentiles(values)?
    } else {
        None
    };
    let spawn = boot_percentiles(cycles.iter().map(|cycle| cycle.spawn_ns).collect())?
        .ok_or(MeasurementError::Invalid("missing measured cycle"))?;
    let mut cold_values = Vec::new();
    let mut warm_values = Vec::new();
    for cycle in &cycles {
        match &cycle.start_kind {
            Some(VmStartKind::ColdBoot | VmStartKind::ColdBootFallback(_)) => {
                cold_values.push(start_duration(cycle)?);
            }
            Some(VmStartKind::Restore) => warm_values.push(start_duration(cycle)?),
            None => {}
        }
    }
    let cold_start = boot_percentiles(cold_values)?;
    let warm_start = boot_percentiles(warm_values)?;
    let mut teardown_values: Vec<u64> = cycles
        .iter()
        .map(|cycle| {
            cycle
                .stop_ns
                .checked_add(cycle.teardown_ns)
                .ok_or(MeasurementError::Invalid(INVALID_CLOCK))
        })
        .collect::<MeasurementResult<_>>()?;
    teardown_values.sort_unstable();
    let teardown = TeardownPercentiles {
        samples: teardown_values.len(),
        p50_ns: percentile(&teardown_values, P50)?,
        p95_ns: percentile(&teardown_values, P95)?,
        max_ns: *teardown_values.last().ok_or(MeasurementError::Invalid(INVALID_CLOCK))?,
    };
    Ok(MeasurementRecord {
        host,
        digests: spec.digests,
        repetitions: cycles.len(),
        cycles,
        first_cycle_start_ns,
        first_cycle_label: FIRST_CYCLE_LABEL,
        subsequent_start,
        spawn,
        cold_definition: COLD_DEFINITION,
        warm_definition: WARM_DEFINITION,
        cold_start,
        warm_start,
        teardown,
        residue: Vec::new(),
        resources,
    })
}

fn boot_percentiles(mut values: Vec<u64>) -> MeasurementResult<Option<BootPercentiles>> {
    if values.is_empty() {
        return Ok(None);
    }
    values.sort_unstable();
    Ok(Some(BootPercentiles {
        samples: values.len(),
        p50_ns: percentile(&values, P50)?,
        p95_ns: percentile(&values, P95)?,
        max_ns: *values.last().ok_or(MeasurementError::Invalid(INVALID_CLOCK))?,
    }))
}

fn added<T: PartialEq>(before: &[T], after: &[T]) -> bool {
    after.iter().any(|item| !before.contains(item))
}

fn start_duration(cycle: &CycleTimings) -> MeasurementResult<u64> {
    cycle
        .preflight_ns
        .checked_add(cycle.boot_to_handshake_ns)
        .ok_or(MeasurementError::Invalid(INVALID_CLOCK))
}

fn percentile(sorted: &[u64], numerator: usize) -> MeasurementResult<u64> {
    let rank = sorted
        .len()
        .checked_mul(numerator)
        .and_then(|value| value.checked_add(PERCENTILE_DENOMINATOR - 1))
        .map(|value| value / PERCENTILE_DENOMINATOR)
        .and_then(|value| value.checked_sub(1))
        .ok_or(MeasurementError::Invalid("invalid percentile population"))?;
    sorted.get(rank).copied().ok_or(MeasurementError::Invalid("missing percentile sample"))
}

fn elapsed(start: Instant, end: Instant) -> MeasurementResult<u64> {
    let nanos = end
        .checked_duration_since(start)
        .ok_or(MeasurementError::Invalid(INVALID_CLOCK))?
        .as_nanos();
    u64::try_from(nanos).map_err(|_| MeasurementError::Invalid(INVALID_CLOCK))
}

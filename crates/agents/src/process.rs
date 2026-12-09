use crate::microvm::task_protocol::{FRAME_DRAIN, MAX_OUTPUT_BYTES};
use crate::session_event_sequence::is_valid_next_session_event;
use crate::worker::{
    OwnedWorker, ShutdownPolicy, Supervision, WorkerContext, WorkerSpec, WorkerStartChecks,
    WorkerTiming, spawn_owned,
};
use crate::{DirectoryIdentity, LeaseError, LeaseId, LeaseService, MutationPermit, WorktreeHandle};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::{Errno, FdFlags, fcntl_setfd, ioctl_fionread};
use rustix::pipe::pipe;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, fchdir, kill_process_group, test_kill_process_group, waitid,
};
use serde::{Deserialize, Serialize};
use shared_errors::microvm::{ResidueKind, TeardownResidue};
use shared_errors::{Error, InvalidRequestSite, WorkerError, WorkerProcessWaitError, WorkerResult};
use shared_errors::{MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::microvm::{EventBytes, GuestExit, SessionEvent, TeardownReport};
use shared_types::remote_workers::{
    MAX_WORKER_OUTPUT_CHUNK_BYTES, WorkerDroppedBytes, WorkerOutcome, WorkerOutputText,
    WorkerOutputUpdate, WorkerSignal, WorkerStream, WorkerTaskInput,
};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::future::Future;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, OwnedPermit, Receiver, Sender, error::TrySendError};
use tokio::sync::watch;

pub const MAX_WORKER_PROFILE_ARGUMENTS: usize = 64;
pub const MAX_WORKER_PROFILE_ENVIRONMENT: usize = 64;
pub const MAX_WORKER_PROFILE_VALUE_BYTES: usize = 4096;
pub const MAX_WORKER_PROCESS_RUNTIME: Duration = Duration::from_secs(24 * 60 * 60);
pub const MAX_WORKER_PROCESS_STOP_WINDOW: Duration = Duration::from_secs(300);
pub const MAX_WORKER_OUTPUT_UPDATES: usize = 256;
const RESERVED_OUTPUT_UPDATES: usize = 2;
pub const MIN_WORKER_OUTPUT_UPDATES: usize = RESERVED_OUTPUT_UPDATES + 1;
pub const WORKER_PROCESS_INPUT_OPERATION: &str = "worker_process_input";
pub const WORKER_PROCESS_OUTPUT_OPERATION: &str = "worker_process_output";
pub const WORKER_PROCESS_RUNTIME_OPERATION: &str = "worker_process_runtime";
pub const WORKER_PROCESS_SIGNAL_OPERATION: &str = "worker_process_signal";
pub const WORKER_PROCESS_WAIT_OPERATION: &str = "worker_process_wait";
pub const WORKER_PROCESS_DRAIN_OPERATION: &str = "worker_process_drain";
pub const WORKER_PROCESS_DIRECTORY_OPERATION: &str = "worker_process_directory";
const AGENT: &str = "worker-process";
const MONITOR_NAME: &str = "gitvane-worker-process";
const READ_CHUNK: usize = 4096;
const MAX_UTF8_TAIL_BYTES: usize = 3;
const CONTAINED_OUTPUT_STREAMS: usize = 2;
const UTF8_REPLACEMENT: &str = "\u{fffd}";
const MIN_UTF8_CHUNK_BYTES: usize = MAX_WORKER_OUTPUT_CHUNK_BYTES - MAX_UTF8_TAIL_BYTES;
const READS_PER_POLL: usize = 64;
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const RETAIN_INTERVAL: Duration = Duration::from_millis(100);
const RETAIN_PROBE_WINDOW: Duration = Duration::from_secs(2);
const RETAIN_DEADLINE: Duration = RETAIN_PROBE_WINDOW;
const CLEANUP_DEADLINE: Duration = RETAIN_PROBE_WINDOW;
const PANIC_CLEANUP_DEADLINE: Duration = Duration::from_millis(500);
const CONTAINED_VM_START_DEADLINE: Duration = Duration::from_secs(30);
const CONTAINED_ACK_DEADLINE: Duration = Duration::from_secs(10);
const NUL: u8 = 0;
const ASSIGNMENT: u8 = b'=';
const OUTPUT_UNRESERVED: &str = "worker output terminal slots are unavailable";
const OUTPUT_CLOSED: &str = "worker output receiver closed; process group stopped";
const COUNTER_EXHAUSTED: &str = "worker dropped output counter overflowed";
const PIPE_MISSING: &str = "worker process pipe is unavailable";
const INPUT_UNCONSUMED: &str = "worker process exited before consuming task input";
const RUNTIME_EXCEEDED: &str = "worker process exceeded its runtime limit";
const STATUS_UNMAPPED: &str = "worker process status has no exit code or signal";
const OUTCOME_REPEATED: &str = "worker process outcome was already recorded";
const GROUP_RETAINED: &str = "process group outlived the drain deadline; worktree retained";
const LEADER_UNREAPED: &str = "worker process leader exit status was not collected";
pub const PROCESS_IDENTITY_JSON_MAX_BYTES: usize = 512;
const EXECUTABLE_UUID_BYTES: usize = 16;
#[cfg(target_os = "linux")]
const PROCESS_START_FIELD_INDEX: usize = 19;
#[cfg(target_os = "macos")]
const MICROS_PER_SECOND: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProcessIdentity {
    pub(crate) pid: u32,
    pub(crate) start_time: u64,
    pub(crate) boot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) executable: Option<ExecutableIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum ExecutableIdentity {
    MachO { uuid: [u8; EXECUTABLE_UUID_BYTES] },
    File { device: u64, inode: u64 },
}

impl ExecutableIdentity {
    pub(crate) fn validate(&self) -> WorkerResult<()> {
        match self {
            #[cfg(target_os = "macos")]
            Self::MachO { uuid } if *uuid != [0; EXECUTABLE_UUID_BYTES] => Ok(()),
            #[cfg(target_os = "linux")]
            Self::File { inode, .. } if *inode != 0 => Ok(()),
            _ => Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED)),
        }
    }
}

pub(crate) type ProcessIdentityRecorder =
    Arc<dyn Fn(ProcessIdentity) -> WorkerResult<()> + Send + Sync>;
pub(crate) type ProcessExitRecorder = Arc<dyn Fn() -> WorkerResult<()> + Send + Sync>;

pub(crate) struct ProcessRecorders {
    pub(crate) identity: Option<ProcessIdentityRecorder>,
    pub(crate) exit: Option<ProcessExitRecorder>,
}

pub struct WorkerAdmission {
    pub service: Arc<LeaseService>,
    pub worktree: WorktreeHandle,
    pub owner: String,
    pub task: String,
    pub timing: WorkerTiming,
}

struct ProcessRecording {
    raw: bool,
    recorders: ProcessRecorders,
}

#[cfg(target_os = "macos")]
const MACOS_BOOT_SESSION_UUID_CAPACITY: usize = 64;
#[cfg(target_os = "macos")]
const BOOT_SESSION_UUID_LENGTH: usize = 36;
#[cfg(target_os = "macos")]
const BOOT_SESSION_UUID_DASHES: [usize; 4] = [8, 13, 18, 23];

fn process_boot_id() -> WorkerResult<String> {
    #[cfg(target_os = "linux")]
    {
        let value = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        let value = value.trim();
        if value.is_empty() {
            return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
        }
        Ok(value.to_owned())
    }
    #[cfg(target_os = "macos")]
    {
        let mut buffer = [0u8; MACOS_BOOT_SESSION_UUID_CAPACITY];
        let mut length = buffer.len();
        let result = unsafe {
            libc::sysctlbyname(
                c"kern.bootsessionuuid".as_ptr(),
                buffer.as_mut_ptr().cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        if result != 0 {
            return Err(fault(WORKER_PROCESS_WAIT_OPERATION, std::io::Error::last_os_error()));
        }
        let value = std::str::from_utf8(&buffer[..length])
            .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?
            .trim_end_matches('\0');
        if value.is_empty() {
            return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
        }
        Ok(value.to_owned())
    }
}

fn boot_id_differs(recorded: &str) -> WorkerResult<bool> {
    #[cfg(target_os = "macos")]
    if !is_boot_session_uuid(recorded) {
        return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
    }
    Ok(process_boot_id()? != recorded)
}

#[cfg(target_os = "macos")]
fn is_boot_session_uuid(value: &str) -> bool {
    value.len() == BOOT_SESSION_UUID_LENGTH
        && value.bytes().enumerate().all(|(index, byte)| {
            if BOOT_SESSION_UUID_DASHES.contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

pub(crate) fn process_start_time(pid: u32) -> WorkerResult<Option<u64>> {
    #[cfg(target_os = "linux")]
    {
        let data = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(data) => data,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(fault(WORKER_PROCESS_WAIT_OPERATION, error)),
        };
        let fields = data
            .rsplit_once(')')
            .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?
            .1;
        let value = fields
            .split_whitespace()
            .nth(PROCESS_START_FIELD_INDEX)
            .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?
            .parse::<u64>()
            .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        Ok(Some(value))
    }
    #[cfg(target_os = "macos")]
    {
        let raw_pid =
            i32::try_from(pid).map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
        let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>())
            .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        let read = unsafe {
            libc::proc_pidinfo(
                raw_pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if read == 0
            && unsafe { libc::kill(raw_pid, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return Ok(None);
        }
        if read != size || info.pbi_pid != pid {
            return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
        }
        let start = info
            .pbi_start_tvsec
            .checked_mul(MICROS_PER_SECOND)
            .and_then(|seconds| seconds.checked_add(info.pbi_start_tvusec))
            .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?;
        Ok(Some(start))
    }
}

pub(crate) fn process_identity(pid: u32) -> WorkerResult<ProcessIdentity> {
    let boot_id = process_boot_id()?;
    let start_time = process_start_time(pid)?
        .filter(|start| *start > 0)
        .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?;
    Ok(ProcessIdentity { pid, start_time, boot_id, executable: None })
}

pub(crate) fn process_executable_identity(pid: u32) -> WorkerResult<Option<ExecutableIdentity>> {
    #[cfg(target_os = "linux")]
    {
        match std::fs::metadata(format!("/proc/{pid}/exe")) {
            Ok(metadata) => {
                Ok(Some(ExecutableIdentity::File { device: metadata.dev(), inode: metadata.ino() }))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if process_start_time(pid)?.is_none() {
                    return Ok(None);
                }
                Err(fault(WORKER_PROCESS_WAIT_OPERATION, error))
            }
            Err(error) => Err(fault(WORKER_PROCESS_WAIT_OPERATION, error)),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let raw_pid =
            i32::try_from(pid).map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        let mut info = unsafe { std::mem::zeroed::<libc::rusage_info_v0>() };
        let result = unsafe {
            libc::proc_pid_rusage(
                raw_pid,
                libc::RUSAGE_INFO_V0,
                (&mut info as *mut libc::rusage_info_v0).cast(),
            )
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            if process_start_time(pid)?.is_none() {
                return Ok(None);
            }
            return Err(fault(WORKER_PROCESS_WAIT_OPERATION, error));
        }
        if info.ri_uuid == [0; EXECUTABLE_UUID_BYTES] {
            return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
        }
        Ok(Some(ExecutableIdentity::MachO { uuid: info.ri_uuid }))
    }
}

pub(crate) fn process_identity_with_executable(pid: u32) -> WorkerResult<ProcessIdentity> {
    let mut identity = process_identity(pid)?;
    identity.executable = Some(
        process_executable_identity(pid)?
            .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?,
    );
    if process_start_time(pid)? != Some(identity.start_time) {
        return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
    }
    Ok(identity)
}

pub fn current_process_identity_json() -> WorkerResult<String> {
    serde_json::to_string(&process_identity_with_executable(std::process::id())?)
        .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))
}

pub fn process_identity_live_json(identity: &str) -> WorkerResult<bool> {
    if identity.len() > PROCESS_IDENTITY_JSON_MAX_BYTES {
        return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
    }
    let identity: ProcessIdentity = serde_json::from_str(identity)
        .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
    if identity.pid == 0 || identity.start_time == 0 || identity.boot_id.is_empty() {
        return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
    }
    if let Some(executable) = &identity.executable {
        executable.validate()?;
    }
    if boot_id_differs(&identity.boot_id)?
        || process_start_time(identity.pid)? != Some(identity.start_time)
    {
        return Ok(false);
    }
    if let Some(executable) = identity.executable
        && process_executable_identity(identity.pid)? != Some(executable)
    {
        return Ok(false);
    }
    Ok(process_start_time(identity.pid)? == Some(identity.start_time))
}

#[cfg(feature = "test-support")]
pub fn process_identity_json_for_test(pid: u32) -> WorkerResult<String> {
    serde_json::to_string(&process_identity_with_executable(pid)?)
        .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))
}

pub(crate) fn process_identity_stopped(identity: &ProcessIdentity) -> WorkerResult<bool> {
    if identity.pid == 0 || identity.start_time == 0 || identity.boot_id.is_empty() {
        return Err(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
    }
    if boot_id_differs(&identity.boot_id)? {
        return Ok(true);
    }
    if process_start_time(identity.pid)? == Some(identity.start_time) {
        return Ok(false);
    }
    let raw_pid =
        i32::try_from(identity.pid).map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
    let group = Pid::from_raw(raw_pid)
        .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?;
    Ok(!group_alive(group)?)
}

pub type WorkerOutputReceiver = Receiver<WorkerOutputUpdate>;
pub type RawOutputReceiver = Receiver<RawOutputUpdate>;

pub enum RawOutputUpdate {
    Chunk { stream: WorkerStream, bytes: EventBytes },
    Truncated { dropped_bytes: u64 },
    Finished { outcome: WorkerOutcome },
}

pub struct GuestTask {
    launch: WorkerProcessLaunch,
    max_processes: u16,
    preview: bool,
    setup: bool,
    agent_overlay: bool,
    agent_git: bool,
}

pub struct ContainedVmLaunch {
    worktree: PathBuf,
    common: PathBuf,
    directory: Arc<File>,
    fence: u64,
}

impl ContainedVmLaunch {
    pub fn new(worktree: PathBuf, common: PathBuf, directory: Arc<File>, fence: u64) -> Self {
        Self { worktree, common, directory, fence }
    }

    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub fn common(&self) -> &Path {
        &self.common
    }

    pub fn directory(&self) -> &File {
        &self.directory
    }

    pub fn fence(&self) -> u64 {
        self.fence
    }
}

pub type ContainedFuture<'a, T> =
    Pin<Box<dyn Future<Output = shared_errors::Result<T>> + Send + 'a>>;

impl GuestTask {
    pub fn new(launch: WorkerProcessLaunch) -> WorkerResult<Self> {
        launch.limits.validate()?;
        Ok(Self {
            launch,
            max_processes: crate::microvm::task_protocol::DEFAULT_PROCESS_CAP,
            preview: false,
            setup: false,
            agent_overlay: false,
            agent_git: false,
        })
    }

    pub fn with_process_cap(mut self, max_processes: u16) -> shared_errors::Result<Self> {
        crate::microvm::task_protocol::validate_process_cap(max_processes)?;
        self.max_processes = max_processes;
        Ok(self)
    }

    pub fn max_processes(&self) -> u16 {
        self.max_processes
    }

    pub fn for_preview(mut self) -> Self {
        self.preview = true;
        self
    }

    pub fn for_environment_setup(mut self) -> Self {
        self.setup = true;
        self
    }

    pub fn for_environment_agent(mut self) -> Self {
        self.agent_overlay = true;
        self
    }

    pub fn for_agent_git(mut self) -> Self {
        self.agent_git = true;
        self
    }

    pub fn uses_environment_overlay(&self) -> bool {
        self.agent_overlay
    }

    pub fn uses_agent_git(&self) -> bool {
        self.agent_git
    }

    pub fn is_preview(&self) -> bool {
        self.preview
    }

    pub fn is_environment_setup(&self) -> bool {
        self.setup
    }

    pub fn profile(&self) -> &WorkerProcessProfile {
        &self.launch.profile
    }

    pub fn input(&self) -> Option<&WorkerTaskInput> {
        self.launch.input.as_ref()
    }

    pub fn limits(&self) -> WorkerProcessLimits {
        self.launch.limits
    }
}

pub trait ContainedWorkerSession: Send {
    fn session_id(&self) -> MicroVmSessionId;
    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()>;
    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>>;
    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport>;
}

pub trait ContainedWorkerBackend: Send + Sync {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()>;
    fn session_id(&self) -> shared_errors::Result<MicroVmSessionId>;
    fn start(
        &self,
        id: MicroVmSessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>>;
    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport>;
    fn force_stop(&self, id: &MicroVmSessionId) -> shared_errors::Result<()>;
}

pub struct OwnedContainedWorker {
    worker: OwnedWorker,
    outcome: Arc<OnceLock<WorkerOutcome>>,
    started: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    teardown_confirmed: Arc<AtomicBool>,
}

pub struct ContainedWorkerCompletion {
    pub outcome: Result<WorkerOutcome, WorkerProcessWaitError<WorkerOutcome>>,
    pub teardown_confirmed: bool,
}

impl OwnedContainedWorker {
    pub fn wait_started(&self, deadline: Duration) -> WorkerResult<()> {
        let receiver = self
            .started
            .lock()
            .map_err(|_| WorkerError::JoinFailed)?
            .take()
            .ok_or(WorkerError::AlreadyObserved)?;
        receiver.recv_timeout(deadline).map_err(|_| {
            WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })
        })
    }

    pub fn id(&self) -> LeaseId {
        self.worker.id()
    }

    pub fn cancel(&self) {
        self.worker.cancel();
    }

    pub async fn wait(&self) -> ContainedWorkerCompletion {
        let completion = self.worker.wait().await;
        let outcome = self.outcome.get().copied();
        let outcome = match (completion, outcome) {
            (Ok(()), Some(outcome)) => Ok(outcome),
            (Ok(()), None) => Err(WorkerProcessWaitError {
                outcome: None,
                error: Box::new(WorkerError::JoinFailed),
            }),
            (Err(error), outcome) => {
                Err(WorkerProcessWaitError { outcome, error: Box::new(error) })
            }
        };
        ContainedWorkerCompletion {
            outcome,
            teardown_confirmed: self.teardown_confirmed.load(Ordering::Acquire),
        }
    }
}

pub fn start_owned_contained_worker(
    service: Arc<LeaseService>,
    worktree: WorktreeHandle,
    owner: &str,
    task_name: &str,
    timing: WorkerTiming,
    task: GuestTask,
    backend: Arc<dyn ContainedWorkerBackend>,
) -> WorkerResult<(OwnedContainedWorker, WorkerOutputReceiver)> {
    start_owned_contained_worker_with_start_check(
        WorkerAdmission {
            service,
            worktree,
            owner: owner.to_owned(),
            task: task_name.to_owned(),
            timing,
        },
        task,
        backend,
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
    )
}

pub fn start_owned_contained_worker_with_start_check(
    admission: WorkerAdmission,
    task: GuestTask,
    backend: Arc<dyn ContainedWorkerBackend>,
    checks: WorkerStartChecks<'_>,
) -> WorkerResult<(OwnedContainedWorker, WorkerOutputReceiver)> {
    let WorkerAdmission { service, worktree, owner, task: task_name, timing } = admission;
    backend.preflight(&task)?;
    let launch_path = worktree.canonical_path().to_path_buf();
    let launch_common = worktree.common_repository_path().to_path_buf();
    let launch_directory = worktree.directory();
    let runtime = tokio::runtime::Handle::try_current().map_err(|_| {
        WorkerError::Operation(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        })
    })?;
    let (sender, receiver) = mpsc::channel(task.limits().output_updates);
    let (started_sender, started_receiver) = sync_channel(1);
    let terminal = reserve(&sender)?;
    let outcome = Arc::new(OnceLock::new());
    let teardown_confirmed = Arc::new(AtomicBool::new(false));
    let recorded = Arc::clone(&outcome);
    let confirmed = Arc::clone(&teardown_confirmed);
    let finished = Arc::clone(&outcome);
    let terminal_confirmed = Arc::clone(&teardown_confirmed);
    let launch_state = Arc::clone(&checks.worker_start);
    #[cfg(feature = "test-support")]
    let start_observer = Arc::clone(&service);
    let worker = spawn_owned(
        WorkerSpec {
            service,
            worktree,
            owner,
            task: task_name,
            supervision: Supervision { timing, shutdown: ShutdownPolicy::ProcessDrain },
        },
        move |context| {
            contained_run(
                context,
                ContainedRun {
                    task,
                    backend,
                    runtime,
                    sender,
                    outcome: recorded,
                    launch_path,
                    launch_common,
                    launch_directory,
                    started_sender,
                    teardown_confirmed: confirmed,
                    launch_state,
                    #[cfg(feature = "test-support")]
                    start_observer,
                },
            )
        },
        move || {
            if terminal_confirmed.load(Ordering::Acquire)
                && let Some(outcome) = finished.get()
            {
                let _sent = terminal.send(WorkerOutputUpdate::Finished { outcome: *outcome });
            }
        },
        checks,
    )?;
    Ok((
        OwnedContainedWorker {
            worker,
            outcome,
            started: Mutex::new(Some(started_receiver)),
            teardown_confirmed,
        },
        receiver,
    ))
}

struct ContainedRun {
    task: GuestTask,
    backend: Arc<dyn ContainedWorkerBackend>,
    runtime: tokio::runtime::Handle,
    sender: Sender<WorkerOutputUpdate>,
    outcome: Arc<OnceLock<WorkerOutcome>>,
    launch_path: PathBuf,
    launch_common: PathBuf,
    launch_directory: Arc<File>,
    started_sender: std::sync::mpsc::SyncSender<()>,
    teardown_confirmed: Arc<AtomicBool>,
    launch_state: Arc<dyn Fn() -> WorkerResult<()> + Send + Sync>,
    #[cfg(feature = "test-support")]
    start_observer: Arc<LeaseService>,
}

fn contained_run(context: WorkerContext, run: ContainedRun) -> WorkerResult<()> {
    match catch_unwind(AssertUnwindSafe(|| contained_run_inner(&context, run))) {
        Ok(result) => result,
        Err(_) => {
            context.quarantine()?;
            Err(WorkerError::JoinFailed)
        }
    }
}

struct ContainedMutationGuard<'a> {
    context: &'a WorkerContext,
    _permit: MutationPermit,
    teardown_verified: bool,
}

impl Drop for ContainedMutationGuard<'_> {
    fn drop(&mut self) {
        if !self.teardown_verified
            && let Err(error) = self.context.quarantine()
        {
            eprintln!("contained worker quarantine failed: {error}");
        }
    }
}

fn contained_run_inner(context: &WorkerContext, run: ContainedRun) -> WorkerResult<()> {
    let ContainedRun {
        task,
        backend,
        runtime,
        sender,
        outcome,
        launch_path,
        launch_common,
        launch_directory,
        started_sender,
        teardown_confirmed,
        launch_state,
        #[cfg(feature = "test-support")]
        start_observer,
    } = run;
    let mut permit = ContainedMutationGuard {
        context,
        _permit: context.begin_mutation()?,
        teardown_verified: false,
    };
    let id = backend.session_id().map_err(WorkerError::Operation)?;
    let launch = ContainedVmLaunch::new(
        launch_path,
        launch_common,
        launch_directory,
        permit._permit.fence(),
    );
    #[cfg(feature = "test-support")]
    start_observer.notify_contained_before_start()?;
    if let Err(error) = launch_state().and_then(|()| context.checkpoint()) {
        permit.teardown_verified = true;
        return Err(error);
    }
    #[cfg(feature = "test-support")]
    start_observer.notify_contained_after_start_check()?;
    let start = runtime.block_on(async {
        tokio::time::timeout(
            task.limits().max_runtime.min(CONTAINED_VM_START_DEADLINE),
            backend.start(id.clone(), launch),
        )
        .await
    });
    let post_start = launch_state().and_then(|()| context.checkpoint());
    let (session, start_error) = match start {
        Ok(Ok(session)) => (Some(session), None),
        Ok(Err(error)) => (None, Some(WorkerError::Operation(error))),
        Err(_) => (
            None,
            Some(WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Boot,
                reason: MicroVmRefusal::InsufficientIsolation,
            })),
        ),
    };
    if let Some(error) = start_error {
        contained_teardown(
            &runtime,
            task.limits().drain_deadline,
            &*backend,
            &id,
            backend.stop_start(id.clone()),
        )?;
        teardown_confirmed.store(true, Ordering::Release);
        permit.teardown_verified = true;
        return Err(match post_start {
            Ok(()) => error,
            Err(error) => error,
        });
    }
    let mut session = session.ok_or(WorkerError::JoinFailed)?;
    let mut result = post_start.and_then(|()| {
        if session.session_id() == id {
            Ok(())
        } else {
            Err(WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Boot,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            }))
        }
    });
    let mut acknowledgement_timed_out = false;
    if result.is_ok() {
        result = match runtime.block_on(async {
            tokio::time::timeout(
                task.limits().max_runtime.min(CONTAINED_ACK_DEADLINE),
                session.acknowledge(&task),
            )
            .await
        }) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(WorkerError::Operation(error)),
            Err(_) => {
                acknowledgement_timed_out = true;
                Err(WorkerError::Operation(Error::MicroVmRefused {
                    stage: MicroVmStage::Handshake,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                }))
            }
        };
    }
    let mut observed = None;
    if result.is_ok() && started_sender.send(()).is_err() {
        result = Err(WorkerError::Cancelled);
    }
    if result.is_ok() {
        result = contained_events(context, &task, &runtime, &sender, &mut *session)
            .map(|exit| observed = Some(exit));
    }
    let clean = match contained_teardown(
        &runtime,
        task.limits().drain_deadline,
        &*backend,
        &id,
        session.stop(),
    ) {
        Ok(()) => true,
        Err(error) => {
            result = Err(error);
            false
        }
    };
    if clean {
        teardown_confirmed.store(true, Ordering::Release);
    }
    permit.teardown_verified = clean && !acknowledgement_timed_out;
    drop(permit);
    let terminal = observed.or_else(|| {
        result
            .as_ref()
            .err()
            .filter(|error| crate::cancellation_refusal(error))
            .map(|_| WorkerOutcome::Fenced {})
    });
    if let Some(outcome_value) = terminal {
        outcome.set(outcome_value).map_err(|_| WorkerError::JoinFailed)?;
    }
    result
}

fn contained_teardown(
    runtime: &tokio::runtime::Handle,
    deadline: Duration,
    backend: &dyn ContainedWorkerBackend,
    id: &MicroVmSessionId,
    stop: ContainedFuture<'_, TeardownReport>,
) -> WorkerResult<()> {
    let result = runtime.block_on(async { tokio::time::timeout(deadline, stop).await });
    let residue = match result {
        Ok(Ok(report))
            if report.session_id == *id
                && report.guest_stopped
                && report.sidecars_reaped
                && report.mounts_released
                && report.overlay_removed
                && report.residue.is_empty() =>
        {
            return Ok(());
        }
        Ok(Ok(report)) => report.residue,
        Ok(Err(Error::MicroVmTeardown { residue, .. })) => residue,
        Ok(Err(_)) | Err(_) => Vec::new(),
    };
    let force_result = backend.force_stop(id);
    let mut residue = residue;
    if residue.is_empty() || force_result.is_err() {
        residue.push(TeardownResidue {
            kind: ResidueKind::VmProcess,
            identifier: id.as_str().to_owned(),
        });
    }
    Err(WorkerError::Operation(Error::MicroVmTeardown { session_id: id.clone(), residue }))
}

fn contained_events(
    context: &WorkerContext,
    task: &GuestTask,
    runtime: &tokio::runtime::Handle,
    sender: &Sender<WorkerOutputUpdate>,
    session: &mut dyn ContainedWorkerSession,
) -> WorkerResult<WorkerOutcome> {
    let started = Instant::now();
    let mut last_sequence = None;
    let mut output = ContainedOutput {
        runtime,
        sender,
        deadline: task.limits().drain_deadline,
        emitted_updates: 0,
        update_limit: task.limits().output_updates - 1,
        received_bytes: 0,
        stdout: ContainedText::default(),
        stderr: ContainedText::default(),
    };
    let result = (|| loop {
        context.checkpoint()?;
        if started.elapsed() >= task.limits().max_runtime.saturating_add(FRAME_DRAIN) {
            return Err(WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::GuestTaskTimedOut,
            }));
        }
        let event = runtime.block_on(async {
            tokio::select! {
                event = session.next_event() => Some(event),
                _ = tokio::time::sleep(POLL_INTERVAL) => None,
            }
        });
        let Some(event) = event else { continue };
        let event = event.map_err(WorkerError::Operation)?.ok_or_else(protocol_refusal)?;
        if !is_valid_next_session_event(last_sequence, &event) {
            return Err(protocol_refusal());
        }
        last_sequence = Some(event.sequence());
        match event {
            SessionEvent::Stdout { bytes, .. } => {
                output.push(WorkerStream::Stdout, bytes.as_slice())?;
            }
            SessionEvent::Stderr { bytes, .. } => {
                output.push(WorkerStream::Stderr, bytes.as_slice())?;
            }
            SessionEvent::OutputTruncated { dropped_bytes, .. } => {
                let dropped_bytes =
                    WorkerDroppedBytes::new(dropped_bytes).map_err(|_| protocol_refusal())?;
                output.finish()?;
                output.send(WorkerOutputUpdate::Truncated { dropped_bytes })?;
            }
            SessionEvent::OutputFrameLimitExceeded { .. } => {
                output.finish()?;
                output.send(WorkerOutputUpdate::FrameLimitExceeded {})?;
            }
            SessionEvent::Exited { outcome, .. } => return contained_outcome(outcome),
            SessionEvent::EgressDenied { .. } => {}
            SessionEvent::EgressAllowed { .. } => {}
        }
    })();
    let finished = output.finish();
    let outcome = result?;
    finished?;
    Ok(outcome)
}

#[derive(Default)]
struct ContainedText {
    tail: [u8; MAX_UTF8_TAIL_BYTES],
    tail_len: usize,
    text: String,
}

impl ContainedText {
    fn decode(&mut self, bytes: &[u8]) -> WorkerResult<String> {
        let mut pending = Vec::with_capacity(self.tail_len + bytes.len());
        pending.extend_from_slice(&self.tail[..self.tail_len]);
        pending.extend_from_slice(bytes);
        let complete = complete_len(&pending);
        let tail = &pending[complete..];
        if tail.len() > MAX_UTF8_TAIL_BYTES {
            return Err(protocol_refusal());
        }
        self.tail_len = tail.len();
        self.tail[..self.tail_len].copy_from_slice(tail);
        Ok(String::from_utf8_lossy(&pending[..complete]).into_owned())
    }
}

struct ContainedOutput<'a> {
    runtime: &'a tokio::runtime::Handle,
    sender: &'a Sender<WorkerOutputUpdate>,
    deadline: Duration,
    emitted_updates: usize,
    update_limit: usize,
    received_bytes: usize,
    stdout: ContainedText,
    stderr: ContainedText,
}

impl ContainedOutput<'_> {
    fn stream(&mut self, stream: WorkerStream) -> &mut ContainedText {
        match stream {
            WorkerStream::Stdout => &mut self.stdout,
            WorkerStream::Stderr => &mut self.stderr,
        }
    }

    fn push(&mut self, stream: WorkerStream, bytes: &[u8]) -> WorkerResult<()> {
        self.received_bytes =
            self.received_bytes.checked_add(bytes.len()).ok_or_else(protocol_refusal)?;
        if self.received_bytes > MAX_OUTPUT_BYTES {
            return Err(protocol_refusal());
        }
        let text = self.stream(stream).decode(bytes)?;
        self.append(stream, &text)?;
        let unsent = MAX_OUTPUT_BYTES - self.received_bytes
            + self.stdout.text.len()
            + self.stderr.text.len()
            + self.stdout.tail_len
            + self.stderr.tail_len
            + CONTAINED_OUTPUT_STREAMS * (UTF8_REPLACEMENT.len() - 1)
            - self.stream(stream).text.len();
        let reserved =
            unsent / MIN_UTF8_CHUNK_BYTES + CONTAINED_OUTPUT_STREAMS + RESERVED_OUTPUT_UPDATES - 1;
        if self
            .update_limit
            .checked_sub(self.emitted_updates + 1)
            .is_some_and(|spare| spare >= reserved)
        {
            self.flush(stream)?;
        }
        Ok(())
    }

    fn append(&mut self, stream: WorkerStream, mut text: &str) -> WorkerResult<()> {
        while !text.is_empty() {
            let buffered = &mut self.stream(stream).text;
            let mut end = text.len().min(MAX_WORKER_OUTPUT_CHUNK_BYTES - buffered.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            buffered.push_str(&text[..end]);
            text = &text[end..];
            if buffered.len() == MAX_WORKER_OUTPUT_CHUNK_BYTES || !text.is_empty() {
                self.flush(stream)?;
            }
        }
        Ok(())
    }

    fn flush(&mut self, stream: WorkerStream) -> WorkerResult<()> {
        let text = &mut self.stream(stream).text;
        if text.is_empty() {
            return Ok(());
        }
        let text =
            WorkerOutputText::try_from(std::mem::take(text)).map_err(|_| protocol_refusal())?;
        self.send(WorkerOutputUpdate::Chunk { stream, text })
    }

    fn flush_streams(&mut self) -> WorkerResult<()> {
        self.flush(WorkerStream::Stdout)?;
        self.flush(WorkerStream::Stderr)
    }

    fn finish(&mut self) -> WorkerResult<()> {
        for stream in [WorkerStream::Stdout, WorkerStream::Stderr] {
            if self.stream(stream).tail_len != 0 {
                self.stream(stream).tail_len = 0;
                self.append(stream, UTF8_REPLACEMENT)?;
            }
        }
        self.flush_streams()
    }

    fn send(&mut self, update: WorkerOutputUpdate) -> WorkerResult<()> {
        send_contained_update(
            self.runtime,
            self.sender,
            update,
            self.deadline,
            &mut self.emitted_updates,
            self.update_limit,
        )
    }
}

fn send_contained_update(
    runtime: &tokio::runtime::Handle,
    sender: &Sender<WorkerOutputUpdate>,
    update: WorkerOutputUpdate,
    deadline: Duration,
    emitted_updates: &mut usize,
    update_limit: usize,
) -> WorkerResult<()> {
    if *emitted_updates >= update_limit {
        return Err(protocol_refusal());
    }
    runtime
        .block_on(async { tokio::time::timeout(deadline, sender.send(update)).await })
        .map_err(|_| protocol_refusal())?
        .map_err(|_| protocol_refusal())?;
    *emitted_updates += 1;
    Ok(())
}

fn contained_outcome(exit: GuestExit) -> WorkerResult<WorkerOutcome> {
    match exit {
        GuestExit::Code { code } => {
            Ok(WorkerOutcome::Exited { code: u8::try_from(code).map_err(|_| protocol_refusal())? })
        }
        GuestExit::Signal { signal } => Ok(WorkerOutcome::Signaled {
            signal: WorkerSignal::try_from(u8::try_from(signal).map_err(|_| protocol_refusal())?)
                .map_err(|_| protocol_refusal())?,
        }),
        GuestExit::Lost
        | GuestExit::Failed { .. }
        | GuestExit::HostRejected { .. }
        | GuestExit::Refused { .. }
        | GuestExit::SubscriptionRefreshFailed => Err(protocol_refusal()),
    }
}

fn protocol_refusal() -> WorkerError {
    WorkerError::Operation(Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    })
}

#[derive(Debug, Clone)]
pub struct WorkerProcessProfile {
    executable: PathBuf,
    arguments: Vec<OsString>,
    environment: Vec<(OsString, OsString)>,
    working_directory: Option<Arc<File>>,
    os_sandbox_worktree: Option<PathBuf>,
    os_sandbox_denied_paths: Vec<PathBuf>,
}
impl WorkerProcessProfile {
    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn arguments(&self) -> &[OsString] {
        &self.arguments
    }

    pub fn environment(&self) -> &[(OsString, OsString)] {
        &self.environment
    }

    pub fn new(
        executable: PathBuf,
        arguments: Vec<OsString>,
        environment: Vec<(OsString, OsString)>,
    ) -> WorkerResult<Self> {
        let plain = executable.is_absolute()
            && executable
                .components()
                .all(|component| matches!(component, Component::RootDir | Component::Normal(_)));
        if !plain
            || !bounded(executable.as_os_str())
            || arguments.len() > MAX_WORKER_PROFILE_ARGUMENTS
            || environment.len() > MAX_WORKER_PROFILE_ENVIRONMENT
            || !arguments.iter().all(|argument| bounded(argument))
            || !environment.iter().all(|(name, value)| variable(name) && bounded(value))
        {
            return Err(invalid(InvalidRequestSite::WorkerProfileInvalid));
        }
        Ok(Self {
            executable,
            arguments,
            environment,
            working_directory: None,
            os_sandbox_worktree: None,
            os_sandbox_denied_paths: Vec::new(),
        })
    }

    pub fn with_working_directory(mut self, directory: Arc<File>) -> Self {
        self.working_directory = Some(directory);
        self
    }

    pub fn with_os_sandbox(mut self, worktree: PathBuf, denied_paths: Vec<PathBuf>) -> Self {
        self.os_sandbox_worktree = Some(worktree);
        self.os_sandbox_denied_paths = denied_paths;
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WorkerProcessLimits {
    pub max_runtime: Duration,
    pub termination_grace: Duration,
    pub drain_deadline: Duration,
    pub output_updates: usize,
}
impl WorkerProcessLimits {
    fn validate(&self) -> WorkerResult<()> {
        let window = |value: Duration| !value.is_zero() && value <= MAX_WORKER_PROCESS_STOP_WINDOW;
        if self.max_runtime.is_zero()
            || self.max_runtime > MAX_WORKER_PROCESS_RUNTIME
            || !window(self.termination_grace)
            || !window(self.drain_deadline)
            || !(MIN_WORKER_OUTPUT_UPDATES..=MAX_WORKER_OUTPUT_UPDATES)
                .contains(&self.output_updates)
        {
            return Err(invalid(InvalidRequestSite::WorkerLimitsInvalid));
        }
        Ok(())
    }
}

pub struct WorkerProcessLaunch {
    pub profile: Arc<WorkerProcessProfile>,
    pub input: Option<WorkerTaskInput>,
    pub limits: WorkerProcessLimits,
}

pub struct OwnedProcess {
    worker: OwnedWorker,
    outcome: Arc<OnceLock<WorkerOutcome>>,
    readiness: watch::Receiver<LaunchStatus>,
    #[cfg(feature = "test-support")]
    force_start_failure: AtomicBool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LaunchStatus {
    Pending,
    Ready,
    Failed,
    FailedStopped,
}
impl OwnedProcess {
    #[cfg(feature = "test-support")]
    pub(crate) fn fail_readiness_for_test(&self) {
        self.force_start_failure.store(true, Ordering::Release);
    }
    pub fn id(&self) -> LeaseId {
        self.worker.id()
    }
    pub fn cancel(&self) {
        self.worker.cancel();
    }
    pub(crate) fn confirmed_failed_launch_stop(&self) -> bool {
        *self.readiness.borrow() == LaunchStatus::FailedStopped
    }
    pub async fn wait_started(&self) -> WorkerResult<()> {
        #[cfg(feature = "test-support")]
        if self.force_start_failure.load(Ordering::Acquire) {
            return Err(WorkerError::JoinFailed);
        }
        let mut readiness = self.readiness.clone();
        loop {
            let status = *readiness.borrow_and_update();
            match status {
                LaunchStatus::Ready => return Ok(()),
                LaunchStatus::Failed | LaunchStatus::FailedStopped => {
                    return Err(WorkerError::JoinFailed);
                }
                LaunchStatus::Pending => {
                    readiness.changed().await.map_err(|_| WorkerError::JoinFailed)?;
                }
            }
        }
    }
    pub async fn wait(&self) -> Result<WorkerOutcome, WorkerProcessWaitError<WorkerOutcome>> {
        let completion = self.worker.wait().await;
        let outcome = self.outcome.get().copied();
        match (completion, outcome) {
            (Ok(()), Some(outcome)) => Ok(outcome),
            (Ok(()), None) => Err(WorkerProcessWaitError {
                outcome: None,
                error: Box::new(WorkerError::JoinFailed),
            }),
            (Err(error), outcome) => {
                Err(WorkerProcessWaitError { outcome, error: Box::new(error) })
            }
        }
    }
}

pub fn start_owned_process(
    service: Arc<LeaseService>,
    worktree: WorktreeHandle,
    owner: &str,
    task: &str,
    timing: WorkerTiming,
    launch: WorkerProcessLaunch,
) -> WorkerResult<(OwnedProcess, WorkerOutputReceiver)> {
    start_owned_process_with_start_check(
        WorkerAdmission {
            service,
            worktree,
            owner: owner.to_owned(),
            task: task.to_owned(),
            timing,
        },
        launch,
        WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
    )
}

pub fn start_owned_process_with_start_check(
    admission: WorkerAdmission,
    launch: WorkerProcessLaunch,
    checks: WorkerStartChecks<'_>,
) -> WorkerResult<(OwnedProcess, WorkerOutputReceiver)> {
    let (process, output, _) = start_owned_process_inner(ProcessStart {
        admission,
        launch,
        recording: ProcessRecording {
            raw: false,
            recorders: ProcessRecorders { identity: None, exit: None },
        },
        checks,
    })?;
    Ok((process, output))
}

pub(crate) fn start_owned_process_raw_recorded(
    service: Arc<LeaseService>,
    worktree: WorktreeHandle,
    owner: &str,
    task: &str,
    timing: WorkerTiming,
    launch: WorkerProcessLaunch,
    recorders: ProcessRecorders,
) -> WorkerResult<(OwnedProcess, RawOutputReceiver)> {
    let (process, _, raw) = start_owned_process_inner(ProcessStart {
        admission: WorkerAdmission {
            service,
            worktree,
            owner: owner.to_owned(),
            task: task.to_owned(),
            timing,
        },
        launch,
        recording: ProcessRecording { raw: true, recorders },
        checks: WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
    })?;
    Ok((process, raw.ok_or_else(|| fault(WORKER_PROCESS_OUTPUT_OPERATION, OUTPUT_UNRESERVED))?))
}

#[cfg(feature = "test-support")]
pub fn start_owned_process_with_recorder_for_test(
    service: Arc<LeaseService>,
    worktree: WorktreeHandle,
    owner: &str,
    task: &str,
    timing: WorkerTiming,
    launch: WorkerProcessLaunch,
    recorder: Arc<dyn Fn() -> WorkerResult<()> + Send + Sync>,
) -> WorkerResult<(OwnedProcess, WorkerOutputReceiver)> {
    let record: ProcessIdentityRecorder = Arc::new(move |_| recorder());
    let (process, output, _) = start_owned_process_inner(ProcessStart {
        admission: WorkerAdmission {
            service,
            worktree,
            owner: owner.to_owned(),
            task: task.to_owned(),
            timing,
        },
        launch,
        recording: ProcessRecording {
            raw: false,
            recorders: ProcessRecorders { identity: Some(record), exit: None },
        },
        checks: WorkerStartChecks { before_spawn: &|| Ok(()), worker_start: Arc::new(|| Ok(())) },
    })?;
    Ok((process, output))
}

struct ProcessStart<'a> {
    admission: WorkerAdmission,
    launch: WorkerProcessLaunch,
    recording: ProcessRecording,
    checks: WorkerStartChecks<'a>,
}

fn start_owned_process_inner(
    start: ProcessStart<'_>,
) -> WorkerResult<(OwnedProcess, WorkerOutputReceiver, Option<RawOutputReceiver>)> {
    let ProcessStart { admission, launch, recording, checks } = start;
    let WorkerAdmission { service, worktree, owner, task, timing } = admission;
    if !cfg!(feature = "test-support") {
        return Err(WorkerError::Operation(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation,
        }));
    }
    launch.limits.validate()?;
    let (sender, receiver) = mpsc::channel(launch.limits.output_updates);
    let terminal = reserve(&sender)?;
    let (raw_sink, raw_terminal, raw_receiver) = if recording.raw {
        let (raw_sender, raw_receiver) = mpsc::channel(launch.limits.output_updates);
        let raw_terminal = reserve_raw(&raw_sender)?;
        let raw_sink = RawOutputSink {
            notice: reserve_raw(&raw_sender)?,
            sender: raw_sender,
            dropped: 0,
            closed: false,
        };
        (Some(raw_sink), Some(raw_terminal), Some(raw_receiver))
    } else {
        (None, None, None)
    };
    let sink =
        OutputSink { notice: reserve(&sender)?, sender, dropped: 0, closed: false, raw: raw_sink };
    let outcome = Arc::new(OnceLock::new());
    let recorded = Arc::clone(&outcome);
    let finished = Arc::clone(&outcome);
    let entered = Arc::new(AtomicBool::new(false));
    let admitted = Arc::clone(&entered);
    let (ready_sender, ready_receiver) = watch::channel(LaunchStatus::Pending);
    let pinned = worktree.directory();
    let after_spawn = Arc::clone(&service);
    let worker = spawn_owned(
        WorkerSpec {
            service,
            worktree,
            owner,
            task,
            supervision: Supervision { timing, shutdown: ShutdownPolicy::ProcessDrain },
        },
        move |context| {
            admitted.store(true, Ordering::Release);
            run(
                context,
                ProcessMonitor {
                    launch,
                    pinned,
                    sink,
                    outcome: recorded,
                    readiness: ready_sender,
                    recorders: recording.recorders,
                    after_spawn,
                },
            )
        },
        move || {
            if let Some(outcome) = final_outcome(&finished, &entered) {
                let _sender = terminal.send(WorkerOutputUpdate::Finished { outcome });
                if let Some(raw_terminal) = raw_terminal {
                    let _raw_sender = raw_terminal.send(RawOutputUpdate::Finished { outcome });
                }
            }
        },
        checks,
    )?;
    Ok((
        OwnedProcess {
            worker,
            outcome,
            readiness: ready_receiver,
            #[cfg(feature = "test-support")]
            force_start_failure: AtomicBool::new(false),
        },
        receiver,
        raw_receiver,
    ))
}

struct ProcessMonitor {
    launch: WorkerProcessLaunch,
    pinned: Arc<File>,
    sink: OutputSink,
    outcome: Arc<OnceLock<WorkerOutcome>>,
    readiness: watch::Sender<LaunchStatus>,
    recorders: ProcessRecorders,
    after_spawn: Arc<LeaseService>,
}

fn run(context: WorkerContext, monitor: ProcessMonitor) -> WorkerResult<()> {
    let (report, reported) = sync_channel(1);
    let recorded = Arc::clone(&monitor.outcome);
    let panic_recorded = Arc::clone(&recorded);
    let readiness = monitor.readiness.clone();
    let spawned = thread::Builder::new().name(MONITOR_NAME.to_owned()).spawn(move || {
        let result = match catch_unwind(AssertUnwindSafe(|| monitor_inner(context, monitor))) {
            Ok(result) => result,
            Err(_) => {
                readiness.send_replace(LaunchStatus::Failed);
                launch_failed(&panic_recorded, WorkerError::JoinFailed)
            }
        };
        let _observed = report.send(result);
    });
    if let Err(error) = spawned {
        return launch_failed(&recorded, WorkerError::Spawn(error));
    }
    reported.recv().map_err(|_| WorkerError::JoinFailed)?
}

fn monitor_inner(context: WorkerContext, monitor: ProcessMonitor) -> WorkerResult<()> {
    let ProcessMonitor { launch, pinned, sink, outcome, readiness, recorders, after_spawn } =
        monitor;
    let started = context.begin_mutation().and_then(|permit| {
        let validated_directory = permit.validated_directory()?;
        let validated_identity = directory_identity(&validated_directory)?;
        if !Arc::ptr_eq(&pinned, &validated_directory)
            || launch
                .profile
                .working_directory
                .as_ref()
                .map(|directory| directory_identity(directory))
                .transpose()?
                .is_some_and(|profile_identity| profile_identity != validated_identity)
        {
            return Err(WorkerError::Lease(LeaseError::AuthorityRefused));
        }
        context.checkpoint()?;
        Ok((permit, spawn(&launch.profile, &pinned)?))
    });
    match started {
        Ok((permit, (child, input_pipe))) => {
            #[cfg(feature = "test-support")]
            let pid = child.id();
            let mut child = ProcessGuard::new(child);
            #[cfg(feature = "test-support")]
            let startup_check = after_spawn
                .notify_process_after_spawn(pid)
                .map_err(WorkerError::Lease)
                .and_then(|()| context.checkpoint());
            #[cfg(not(feature = "test-support"))]
            let startup_check = {
                let _ = after_spawn;
                context.checkpoint()
            };
            if let Err(error) = startup_check {
                let cleanup = child.cleanup(CLEANUP_DEADLINE).and_then(|()| {
                    if group_alive(child.group)? {
                        return Err(WorkerError::ProcessGroupRetentionTimedOut);
                    }
                    child.confirm_group_gone();
                    Ok(())
                });
                let quarantine = if cleanup.is_err() { context.quarantine() } else { Ok(()) };
                readiness.send_replace(if cleanup.is_ok() {
                    LaunchStatus::FailedStopped
                } else {
                    LaunchStatus::Failed
                });
                let failure = match cleanup {
                    Ok(()) => error,
                    Err(cleanup) => chain(error, cleanup),
                };
                return launch_failed(
                    &outcome,
                    match quarantine {
                        Ok(()) => failure,
                        Err(quarantine) => chain(failure, quarantine),
                    },
                );
            }
            if let Some(recorder) = recorders.identity.as_ref() {
                let recorded = process_identity(child.child_mut()?.id())
                    .and_then(|identity| recorder(identity));
                if let Err(error) = recorded {
                    let cleanup = child.cleanup(CLEANUP_DEADLINE).and_then(|()| {
                        if group_alive(child.group)? {
                            return Err(WorkerError::ProcessGroupRetentionTimedOut);
                        }
                        child.confirm_group_gone();
                        Ok(())
                    });
                    let observation = match &cleanup {
                        Ok(()) => match recorders.exit.as_ref() {
                            Some(exit_recorder) => exit_recorder(),
                            None => Ok(()),
                        },
                        Err(_) => Ok(()),
                    };
                    let quarantine = if cleanup.is_err() { context.quarantine() } else { Ok(()) };
                    readiness.send_replace(if cleanup.is_ok() && observation.is_ok() {
                        LaunchStatus::FailedStopped
                    } else {
                        LaunchStatus::Failed
                    });
                    let failure = match cleanup {
                        Ok(()) => error,
                        Err(cleanup) => chain(error, cleanup),
                    };
                    let failure = match quarantine {
                        Ok(()) => failure,
                        Err(quarantine) => chain(failure, quarantine),
                    };
                    let failure = match observation {
                        Ok(()) => failure,
                        Err(observation) => chain(failure, observation),
                    };
                    return launch_failed(&outcome, failure);
                }
            }
            readiness.send_replace(LaunchStatus::Ready);
            let child = child
                .child
                .take()
                .ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?;
            settle(&context, permit, child, input_pipe, &launch, sink, &outcome)
        }
        Err(error) => {
            readiness.send_replace(LaunchStatus::Failed);
            launch_failed(&outcome, error)
        }
    }
}

fn final_outcome(outcome: &OnceLock<WorkerOutcome>, entered: &AtomicBool) -> Option<WorkerOutcome> {
    match outcome.get() {
        Some(outcome) => Some(*outcome),
        None if entered.load(Ordering::Acquire) => None,
        None => Some(WorkerOutcome::LaunchFailed {}),
    }
}

enum Stop {
    Exited,
    Cancelled,
    Detached,
    Expired,
    Failed(WorkerError),
}
impl Stop {
    fn failure(self) -> Option<WorkerError> {
        match self {
            Self::Exited | Self::Cancelled => None,
            Self::Detached => Some(fault(WORKER_PROCESS_OUTPUT_OPERATION, OUTPUT_CLOSED)),
            Self::Expired => Some(fault(WORKER_PROCESS_RUNTIME_OPERATION, RUNTIME_EXCEEDED)),
            Self::Failed(error) => Some(error),
        }
    }
}

// see NGG-68
fn settle(
    context: &WorkerContext,
    permit: MutationPermit,
    child: Child,
    input_pipe: InputPipe,
    launch: &WorkerProcessLaunch,
    sink: OutputSink,
    outcome: &OnceLock<WorkerOutcome>,
) -> WorkerResult<()> {
    let mut child = ProcessGuard::new(child);
    match catch_unwind(AssertUnwindSafe(|| {
        settle_inner(context, permit, &mut child, input_pipe, launch, sink, outcome)
    })) {
        Ok(result) => result,
        Err(_) => {
            let cleanup = child.cleanup(PANIC_CLEANUP_DEADLINE).and_then(|()| {
                if child.group_gone || !group_alive(child.group)? {
                    child.confirm_group_gone();
                    Ok(())
                } else {
                    Err(WorkerError::ProcessGroupRetentionTimedOut)
                }
            });
            let quarantine = if cleanup.is_err() { context.quarantine() } else { Ok(()) };
            completed(merge(merge(Some(WorkerError::JoinFailed), cleanup), quarantine))
        }
    }
}

fn settle_inner(
    context: &WorkerContext,
    permit: MutationPermit,
    child: &mut ProcessGuard,
    input_pipe: InputPipe,
    launch: &WorkerProcessLaunch,
    sink: OutputSink,
    outcome: &OnceLock<WorkerOutcome>,
) -> WorkerResult<()> {
    let group = child.group;
    let limits = launch.limits;
    let input = match launch.input.as_ref() {
        Some(input) => input.as_str().as_bytes(),
        None => &[],
    };
    let mut streams = Streams::new(input, sink);
    let stop = match streams.attach(child.child_mut()?, input_pipe) {
        Ok(()) => streams.observe(context, group, limits.max_runtime),
        Err(error) => Stop::Failed(error),
    };
    let (fenced, checkpoint_failure) = if matches!(stop, Stop::Cancelled) {
        match permit.checkpoint() {
            Ok(()) => (false, None),
            Err(LeaseError::Fenced | LeaseError::AuthorityRefused) => (true, None),
            Err(error) => (false, Some(error.into())),
        }
    } else {
        (false, None)
    };
    let exited = matches!(stop, Stop::Exited);
    let graceful = !exited;
    let checkpoint_result = checkpoint_failure.map_or(Ok(()), Err);
    let mut failure = merge(stop.failure(), checkpoint_result);
    failure = merge(failure, terminate(&mut streams, group, graceful, limits.termination_grace));
    let mut leader = Leader { child, status: None };
    let drained = streams.drain(&mut leader, group, limits.drain_deadline);
    let retained = !matches!(drained, Ok(true));
    if exited && !retained && launch.input.is_some() {
        failure = merge(failure, streams.verify_input_delivery());
    }
    if !retained {
        leader.child.confirm_group_gone();
    }
    let overdue = drained.and_then(|gone| {
        if gone {
            return Ok(());
        }
        Err(fault(WORKER_PROCESS_DRAIN_OPERATION, GROUP_RETAINED))
    });
    failure = merge(failure, overdue);
    failure = merge(failure, streams.close());
    if retained {
        match retain(&mut leader, group) {
            Retention::Gone(result) => {
                leader.child.confirm_group_gone();
                failure = merge(failure, result);
            }
            Retention::Quarantined(error) => {
                failure = merge(failure, context.quarantine());
                failure = merge(failure, Err(error));
            }
        }
    }
    failure = merge(failure, leader.child.cleanup(CLEANUP_DEADLINE));
    let observed = if fenced { Ok(WorkerOutcome::Fenced {}) } else { leader.outcome() };
    drop(permit);
    failure = merge(failure, observed.and_then(|observed| record(outcome, observed)));
    completed(failure)
}

struct ProcessGuard {
    child: Option<Child>,
    group: Pid,
    group_gone: bool,
}
impl ProcessGuard {
    fn new(child: Child) -> Self {
        let group = Pid::from_child(&child);
        Self { child: Some(child), group, group_gone: false }
    }
    fn confirm_group_gone(&mut self) {
        self.group_gone = true;
    }
    fn child_mut(&mut self) -> WorkerResult<&mut Child> {
        self.child.as_mut().ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))
    }
    fn cleanup(&mut self, deadline: Duration) -> WorkerResult<()> {
        if !self.group_gone
            && let Err(error) = kill_process_group(self.group, Signal::KILL)
        {
            let signal_error = fault(WORKER_PROCESS_SIGNAL_OPERATION, error);
            match self.child_mut()?.try_wait() {
                Ok(Some(_)) => self.child = None,
                Ok(None) => {}
                Err(error) => {
                    return Err(chain(signal_error, fault(WORKER_PROCESS_WAIT_OPERATION, error)));
                }
            }
            return Err(signal_error);
        }
        let started = Instant::now();
        let mut reaped = false;
        let mut wait_failure = None;
        while started.elapsed() < deadline {
            match self.child_mut()?.try_wait() {
                Ok(Some(_)) => {
                    reaped = true;
                    break;
                }
                Ok(None) => thread::sleep(POLL_INTERVAL),
                Err(error) => {
                    wait_failure = Some(fault(WORKER_PROCESS_WAIT_OPERATION, error));
                    break;
                }
            }
        }
        if reaped {
            self.child = None;
        } else if wait_failure.is_none() {
            wait_failure = Some(fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED));
        }
        completed(wait_failure)
    }
}
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        if self.child.is_some() && !self.group_gone {
            let _ = kill_process_group(self.group, Signal::KILL);
        }
    }
}

struct Leader<'a> {
    child: &'a mut ProcessGuard,
    status: Option<ExitStatus>,
}
impl Leader<'_> {
    fn reap(&mut self) -> WorkerResult<bool> {
        if self.status.is_none() {
            self.status = self
                .child
                .child_mut()?
                .try_wait()
                .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        }
        Ok(self.status.is_some())
    }
    fn outcome(&self) -> WorkerResult<WorkerOutcome> {
        classify(self.status.ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, LEADER_UNREAPED))?)
    }
}

// see NGG-243
enum Retention {
    Gone(WorkerResult<()>),
    Quarantined(WorkerError),
}

fn retain(leader: &mut Leader<'_>, group: Pid) -> Retention {
    let started = Instant::now();
    let mut failure = None;
    let mut failing_since = None;
    loop {
        match leader.reap().and_then(|reaped| Ok(reaped && !group_alive(group)?)) {
            Ok(true) => return Retention::Gone(completed(failure)),
            Ok(false) => failing_since = None,
            Err(error) => {
                let since = failing_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= RETAIN_PROBE_WINDOW {
                    return Retention::Quarantined(error);
                }
                failure = failure.or(Some(error));
            }
        }
        if started.elapsed() >= RETAIN_DEADLINE {
            return Retention::Quarantined(WorkerError::ProcessGroupRetentionTimedOut);
        }
        thread::sleep(RETAIN_INTERVAL);
    }
}

fn terminate(
    streams: &mut Streams,
    group: Pid,
    graceful: bool,
    grace: Duration,
) -> WorkerResult<()> {
    let mut failure = None;
    if graceful {
        let lingered =
            signal_group(group, Signal::TERM).and_then(|()| streams.linger(group, grace));
        failure = merge(failure, lingered);
    }
    completed(merge(failure, signal_group(group, Signal::KILL)))
}

struct InputPipe {
    reader: File,
    writer: File,
}

fn directory_identity(directory: &File) -> WorkerResult<DirectoryIdentity> {
    let metadata =
        directory.metadata().map_err(|error| fault(WORKER_PROCESS_DIRECTORY_OPERATION, error))?;
    Ok(DirectoryIdentity::from_metadata(&metadata))
}

fn spawn(
    profile: &WorkerProcessProfile,
    directory: &Arc<File>,
) -> WorkerResult<(Child, InputPipe)> {
    let (reader, writer) = pipe().map_err(|error| fault(WORKER_PROCESS_INPUT_OPERATION, error))?;
    fcntl_setfd(&reader, FdFlags::CLOEXEC)
        .map_err(|error| fault(WORKER_PROCESS_INPUT_OPERATION, error))?;
    fcntl_setfd(&writer, FdFlags::CLOEXEC)
        .map_err(|error| fault(WORKER_PROCESS_INPUT_OPERATION, error))?;
    let input_reader = File::from(reader);
    let child_reader =
        input_reader.try_clone().map_err(|error| fault(WORKER_PROCESS_INPUT_OPERATION, error))?;
    let input_writer = File::from(writer);
    let mut command = if let Some(worktree) = &profile.os_sandbox_worktree {
        let path = std::fs::canonicalize(worktree)
            .map_err(|_| WorkerError::Operation(crate::os_sandbox::unavailable()))?;
        let path_metadata = std::fs::metadata(&path)
            .map_err(|_| WorkerError::Operation(crate::os_sandbox::unavailable()))?;
        let pinned_metadata = directory
            .metadata()
            .map_err(|_| WorkerError::Operation(crate::os_sandbox::unavailable()))?;
        if path != *worktree
            || !path_metadata.is_dir()
            || path_metadata.dev() != pinned_metadata.dev()
            || path_metadata.ino() != pinned_metadata.ino()
        {
            return Err(WorkerError::Operation(crate::os_sandbox::unavailable()));
        }
        crate::os_sandbox::command(
            worktree,
            &profile.executable,
            &profile.arguments,
            &profile.os_sandbox_denied_paths,
        )
        .map_err(WorkerError::Operation)?
    } else {
        let mut command = Command::new(&profile.executable);
        command.args(&profile.arguments);
        command
    };
    command
        .env_clear()
        .envs(profile.environment.iter().map(|(name, value)| (name, value)))
        .process_group(0)
        .stdin(Stdio::from(child_reader))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(worktree) = &profile.os_sandbox_worktree {
        command.env("HOME", worktree).env("TMPDIR", worktree);
    }
    let pinned = Arc::clone(directory);
    let working_directory = profile.working_directory.as_ref().map(Arc::clone);
    unsafe {
        command.pre_exec(move || {
            if let Some(directory) = &working_directory {
                fcntl_setfd(directory.as_ref(), rustix::io::FdFlags::empty())
                    .map_err(std::io::Error::from)?;
            }
            fchdir(pinned.as_ref()).map_err(std::io::Error::from)
        });
    }
    let child = command.spawn().map_err(WorkerError::Spawn)?;
    Ok((child, InputPipe { reader: input_reader, writer: input_writer }))
}

struct Streams<'a> {
    input: &'a [u8],
    written: usize,
    stdin: Option<File>,
    stdin_reader: Option<File>,
    stdout: Pipe<ChildStdout>,
    stderr: Pipe<ChildStderr>,
    sink: OutputSink,
}
impl<'a> Streams<'a> {
    fn new(input: &'a [u8], sink: OutputSink) -> Self {
        Self {
            input,
            written: 0,
            stdin: None,
            stdin_reader: None,
            stdout: Pipe::new(WorkerStream::Stdout),
            stderr: Pipe::new(WorkerStream::Stderr),
            sink,
        }
    }
    fn attach(&mut self, child: &mut Child, input_pipe: InputPipe) -> WorkerResult<()> {
        let InputPipe { reader: stdin_reader, writer: stdin } = input_pipe;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| fault(WORKER_PROCESS_OUTPUT_OPERATION, PIPE_MISSING))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| fault(WORKER_PROCESS_OUTPUT_OPERATION, PIPE_MISSING))?;
        nonblocking(&stdin, WORKER_PROCESS_INPUT_OPERATION)?;
        nonblocking(&stdout, WORKER_PROCESS_OUTPUT_OPERATION)?;
        nonblocking(&stderr, WORKER_PROCESS_OUTPUT_OPERATION)?;
        self.stdin = Some(stdin);
        self.stdin_reader = Some(stdin_reader);
        self.stdout.reader = Some(stdout);
        self.stderr.reader = Some(stderr);
        Ok(())
    }
    fn observe(&mut self, context: &WorkerContext, group: Pid, limit: Duration) -> Stop {
        let started = Instant::now();
        loop {
            match self.poll(context, group, started, limit) {
                Ok(Some(stop)) => return stop,
                Ok(None) => {}
                Err(error) => return Stop::Failed(error),
            }
        }
    }
    fn poll(
        &mut self,
        context: &WorkerContext,
        group: Pid,
        started: Instant,
        limit: Duration,
    ) -> WorkerResult<Option<Stop>> {
        let fed = self.feed()?;
        let pumped = self.pump()?;
        if self.sink.detached() {
            return Ok(Some(Stop::Detached));
        }
        if leader_exited(group)? {
            return Ok(Some(Stop::Exited));
        }
        if context.cancellation_requested()? {
            return Ok(Some(Stop::Cancelled));
        }
        if started.elapsed() >= limit {
            return Ok(Some(Stop::Expired));
        }
        if !fed && !pumped {
            thread::sleep(POLL_INTERVAL);
        }
        Ok(None)
    }
    fn linger(&mut self, group: Pid, grace: Duration) -> WorkerResult<()> {
        let started = Instant::now();
        while started.elapsed() < grace && !leader_exited(group)? {
            if !self.pump()? {
                thread::sleep(POLL_INTERVAL);
            }
        }
        Ok(())
    }
    fn drain(&mut self, leader: &mut Leader, group: Pid, window: Duration) -> WorkerResult<bool> {
        self.stdin = None;
        let started = Instant::now();
        while started.elapsed() < window {
            let pumped = self.pump()?;
            if leader.reap()? && !group_alive(group)? {
                while self.pump()? && started.elapsed() < window {}
                return Ok(true);
            }
            if !pumped {
                thread::sleep(POLL_INTERVAL);
            }
        }
        Ok(false)
    }
    fn feed(&mut self) -> WorkerResult<bool> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Ok(false);
        };
        let mut progressed = false;
        while self.written < self.input.len() {
            match stdin.write(&self.input[self.written..]) {
                Ok(0) => break,
                Ok(count) => {
                    self.written += count;
                    progressed = true;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(progressed),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::BrokenPipe => {
                    return Err(fault(WORKER_PROCESS_INPUT_OPERATION, error));
                }
                Err(error) => return Err(fault(WORKER_PROCESS_INPUT_OPERATION, error)),
            }
        }
        self.stdin = None;
        Ok(progressed)
    }
    fn verify_input_delivery(&self) -> WorkerResult<()> {
        let reader = self
            .stdin_reader
            .as_ref()
            .ok_or_else(|| fault(WORKER_PROCESS_INPUT_OPERATION, PIPE_MISSING))?;
        let unread =
            ioctl_fionread(reader).map_err(|error| fault(WORKER_PROCESS_INPUT_OPERATION, error))?;
        if self.written != self.input.len() || unread != 0 {
            return Err(fault(WORKER_PROCESS_INPUT_OPERATION, INPUT_UNCONSUMED));
        }
        Ok(())
    }
    fn pump(&mut self) -> WorkerResult<bool> {
        let stdout = self.stdout.pump(&mut self.sink)?;
        let stderr = self.stderr.pump(&mut self.sink)?;
        Ok(stdout || stderr)
    }
    fn close(self) -> WorkerResult<()> {
        self.sink.close()
    }
}

struct Pipe<R> {
    reader: Option<R>,
    pending: Vec<u8>,
    stream: WorkerStream,
}
impl<R: Read> Pipe<R> {
    fn new(stream: WorkerStream) -> Self {
        Self { reader: None, pending: Vec::new(), stream }
    }
    fn pump(&mut self, sink: &mut OutputSink) -> WorkerResult<bool> {
        let mut buffer = [0; READ_CHUNK];
        let mut progressed = false;
        for _ in 0..READS_PER_POLL {
            let Some(reader) = self.reader.as_mut() else {
                break;
            };
            match reader.read(&mut buffer) {
                Ok(0) => {
                    self.reader = None;
                    if sink.raw.is_none() {
                        let rest = std::mem::take(&mut self.pending);
                        sink.text(self.stream, String::from_utf8_lossy(&rest).into_owned())?;
                    }
                }
                Ok(count) => {
                    sink.bytes(self.stream, &buffer[..count])?;
                    if sink.raw.is_none() {
                        self.pending.extend_from_slice(&buffer[..count]);
                        let complete = complete_len(&self.pending);
                        let text = String::from_utf8_lossy(&self.pending[..complete]).into_owned();
                        self.pending.drain(..complete);
                        sink.text(self.stream, text)?;
                    }
                    progressed = true;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(fault(WORKER_PROCESS_OUTPUT_OPERATION, error)),
            }
        }
        Ok(progressed)
    }
}

struct OutputSink {
    sender: Sender<WorkerOutputUpdate>,
    notice: OwnedPermit<WorkerOutputUpdate>,
    dropped: u64,
    closed: bool,
    raw: Option<RawOutputSink>,
}
impl OutputSink {
    fn bytes(&mut self, stream: WorkerStream, bytes: &[u8]) -> WorkerResult<()> {
        if let Some(raw) = &mut self.raw {
            raw.send(stream, bytes)?;
        }
        Ok(())
    }
    fn detached(&self) -> bool {
        match &self.raw {
            Some(raw) => raw.closed || raw.sender.is_closed(),
            None => self.closed || self.sender.is_closed(),
        }
    }
    fn text(&mut self, stream: WorkerStream, text: String) -> WorkerResult<()> {
        if text.is_empty() || self.closed {
            return Ok(());
        }
        let size = u64::try_from(text.len())
            .map_err(|error| fault(WORKER_PROCESS_OUTPUT_OPERATION, error))?;
        let update = WorkerOutputUpdate::Chunk { stream, text: WorkerOutputText::try_from(text)? };
        if !self.flush()? {
            return self.count(size);
        }
        match self.sender.try_send(update) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => self.count(size),
            Err(TrySendError::Closed(_)) => {
                self.closed = true;
                Ok(())
            }
        }
    }
    fn flush(&mut self) -> WorkerResult<bool> {
        if self.dropped == 0 {
            return Ok(true);
        }
        let dropped_bytes = WorkerDroppedBytes::new(self.dropped)?;
        match self.sender.try_send(WorkerOutputUpdate::Truncated { dropped_bytes }) {
            Ok(()) => {
                self.dropped = 0;
                Ok(true)
            }
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Closed(_)) => {
                self.closed = true;
                Ok(false)
            }
        }
    }
    fn count(&mut self, size: u64) -> WorkerResult<()> {
        self.dropped = self
            .dropped
            .checked_add(size)
            .ok_or_else(|| fault(WORKER_PROCESS_OUTPUT_OPERATION, COUNTER_EXHAUSTED))?;
        Ok(())
    }
    fn close(mut self) -> WorkerResult<()> {
        if let Some(raw) = self.raw.take() {
            raw.close()?;
        }
        if self.flush()? || self.closed {
            return Ok(());
        }
        let dropped_bytes = WorkerDroppedBytes::new(self.dropped)?;
        let _sender = self.notice.send(WorkerOutputUpdate::Truncated { dropped_bytes });
        Ok(())
    }
}

struct RawOutputSink {
    sender: Sender<RawOutputUpdate>,
    notice: OwnedPermit<RawOutputUpdate>,
    dropped: u64,
    closed: bool,
}

impl RawOutputSink {
    fn send(&mut self, stream: WorkerStream, bytes: &[u8]) -> WorkerResult<()> {
        if bytes.is_empty() || self.closed {
            return Ok(());
        }
        let size = u64::try_from(bytes.len())
            .map_err(|error| fault(WORKER_PROCESS_OUTPUT_OPERATION, error))?;
        let update = RawOutputUpdate::Chunk {
            stream,
            bytes: EventBytes::try_from(bytes.to_vec()).map_err(WorkerError::Operation)?,
        };
        if !self.flush()? {
            return self.count(size);
        }
        match self.sender.try_send(update) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => self.count(size),
            Err(TrySendError::Closed(_)) => {
                self.closed = true;
                Ok(())
            }
        }
    }

    fn flush(&mut self) -> WorkerResult<bool> {
        if self.dropped == 0 {
            return Ok(true);
        }
        match self.sender.try_send(RawOutputUpdate::Truncated { dropped_bytes: self.dropped }) {
            Ok(()) => {
                self.dropped = 0;
                Ok(true)
            }
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Closed(_)) => {
                self.closed = true;
                Ok(false)
            }
        }
    }

    fn count(&mut self, size: u64) -> WorkerResult<()> {
        self.dropped = self
            .dropped
            .checked_add(size)
            .ok_or_else(|| fault(WORKER_PROCESS_OUTPUT_OPERATION, COUNTER_EXHAUSTED))?;
        Ok(())
    }

    fn close(mut self) -> WorkerResult<()> {
        if self.flush()? || self.closed {
            return Ok(());
        }
        let _sender = self.notice.send(RawOutputUpdate::Truncated { dropped_bytes: self.dropped });
        Ok(())
    }
}

fn complete_len(bytes: &[u8]) -> usize {
    let mut start = 0;
    loop {
        match std::str::from_utf8(&bytes[start..]) {
            Ok(_) => return bytes.len(),
            Err(error) => match error.error_len() {
                Some(invalid) => start += error.valid_up_to() + invalid,
                None => return start + error.valid_up_to(),
            },
        }
    }
}

fn classify(status: ExitStatus) -> WorkerResult<WorkerOutcome> {
    if let Some(code) = status.code() {
        let code =
            u8::try_from(code).map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
        return Ok(WorkerOutcome::Exited { code });
    }
    let signal =
        status.signal().ok_or_else(|| fault(WORKER_PROCESS_WAIT_OPERATION, STATUS_UNMAPPED))?;
    let signal =
        u8::try_from(signal).map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))?;
    Ok(WorkerOutcome::Signaled { signal: WorkerSignal::try_from(signal)? })
}

fn record(outcome: &OnceLock<WorkerOutcome>, value: WorkerOutcome) -> WorkerResult<()> {
    outcome.set(value).map_err(|_| fault(WORKER_PROCESS_WAIT_OPERATION, OUTCOME_REPEATED))
}

fn leader_exited(group: Pid) -> WorkerResult<bool> {
    waitid(
        WaitId::Pid(group),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map(|status| status.is_some())
    .map_err(|error| fault(WORKER_PROCESS_WAIT_OPERATION, error))
}

fn group_alive(group: Pid) -> WorkerResult<bool> {
    match test_kill_process_group(group) {
        Ok(()) | Err(Errno::PERM) => Ok(true),
        Err(Errno::SRCH) => Ok(false),
        Err(error) => Err(fault(WORKER_PROCESS_WAIT_OPERATION, error)),
    }
}

fn signal_group(group: Pid, signal: Signal) -> WorkerResult<()> {
    match kill_process_group(group, signal) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(error) => Err(fault(WORKER_PROCESS_SIGNAL_OPERATION, error)),
    }
}

fn nonblocking(pipe: impl AsFd, operation: &'static str) -> WorkerResult<()> {
    let flags = fcntl_getfl(&pipe).map_err(|error| fault(operation, error))?;
    fcntl_setfl(&pipe, flags | OFlags::NONBLOCK).map_err(|error| fault(operation, error))
}

fn reserve(sender: &Sender<WorkerOutputUpdate>) -> WorkerResult<OwnedPermit<WorkerOutputUpdate>> {
    sender
        .clone()
        .try_reserve_owned()
        .map_err(|_| fault(WORKER_PROCESS_OUTPUT_OPERATION, OUTPUT_UNRESERVED))
}

fn reserve_raw(sender: &Sender<RawOutputUpdate>) -> WorkerResult<OwnedPermit<RawOutputUpdate>> {
    sender
        .clone()
        .try_reserve_owned()
        .map_err(|_| fault(WORKER_PROCESS_OUTPUT_OPERATION, OUTPUT_UNRESERVED))
}

fn launch_failed(outcome: &OnceLock<WorkerOutcome>, error: WorkerError) -> WorkerResult<()> {
    match record(outcome, WorkerOutcome::LaunchFailed {}) {
        Ok(()) => Err(error),
        Err(completion) => Err(chain(error, completion)),
    }
}

fn merge(first: Option<WorkerError>, next: WorkerResult<()>) -> Option<WorkerError> {
    match (first, next) {
        (first, Ok(())) => first,
        (None, Err(error)) => Some(error),
        (Some(cause), Err(completion)) => Some(chain(cause, completion)),
    }
}

fn chain(cause: WorkerError, completion: WorkerError) -> WorkerError {
    WorkerError::StoppingFailed { cause: Box::new(cause), completion: Box::new(completion) }
}

fn completed(failure: Option<WorkerError>) -> WorkerResult<()> {
    match failure {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn bounded(value: &OsStr) -> bool {
    value.len() <= MAX_WORKER_PROFILE_VALUE_BYTES && !value.as_bytes().contains(&NUL)
}

fn variable(name: &OsStr) -> bool {
    !name.is_empty() && bounded(name) && !name.as_bytes().contains(&ASSIGNMENT)
}

fn invalid(site: InvalidRequestSite) -> WorkerError {
    Error::invalid_agent_run(site).into()
}

fn fault(operation: &'static str, detail: impl std::fmt::Display) -> WorkerError {
    Error::Agent { agent: AGENT.to_owned(), operation, detail: detail.to_string() }.into()
}

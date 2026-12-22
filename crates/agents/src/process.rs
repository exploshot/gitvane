use crate::microvm::task_protocol::{FRAME_DRAIN, MAX_OUTPUT_BYTES};
use crate::session_event_sequence::is_valid_next_session_event;
use crate::worker::{
    OwnedWorker, ShutdownPolicy, Supervision, WorkerContext, WorkerSpec, WorkerStartChecks,
    WorkerTiming, spawn_owned,
};
use crate::{LeaseId, LeaseService, MutationPermit, WorktreeHandle};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process_group};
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
#[cfg(target_os = "linux")]
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{self, OwnedPermit, Receiver, Sender};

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
const MAX_UTF8_TAIL_BYTES: usize = 3;
const CONTAINED_OUTPUT_STREAMS: usize = 2;
const UTF8_REPLACEMENT: &str = "\u{fffd}";
const MIN_UTF8_CHUNK_BYTES: usize = MAX_WORKER_OUTPUT_CHUNK_BYTES - MAX_UTF8_TAIL_BYTES;
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const CONTAINED_VM_START_DEADLINE: Duration = Duration::from_secs(30);
const CONTAINED_ACK_DEADLINE: Duration = Duration::from_secs(10);
const NUL: u8 = 0;
const ASSIGNMENT: u8 = b'=';
const OUTPUT_UNRESERVED: &str = "worker output terminal slots are unavailable";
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
    if let Err(error) = launch_state().and_then(|()| context.checkpoint()) {
        permit.teardown_verified = true;
        return Err(error);
    }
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
        Ok(Self { executable, arguments, environment })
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
}

impl OwnedProcess {
    pub fn id(&self) -> LeaseId {
        self.worker.id()
    }
    pub fn cancel(&self) {
        self.worker.cancel();
    }
    pub(crate) fn confirmed_failed_launch_stop(&self) -> bool {
        false
    }
    pub async fn wait_started(&self) -> WorkerResult<()> {
        Err(WorkerError::JoinFailed)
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

pub fn start_owned_process_with_start_check(
    admission: WorkerAdmission,
    launch: WorkerProcessLaunch,
    checks: WorkerStartChecks<'_>,
) -> WorkerResult<(OwnedProcess, WorkerOutputReceiver)> {
    let _ = (admission, launch, checks);
    Err(WorkerError::Operation(Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    }))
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
    let _ = (service, worktree, owner, task, timing, launch, recorders.identity, recorders.exit);
    Err(WorkerError::Operation(Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InsufficientIsolation,
    }))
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

fn group_alive(group: Pid) -> WorkerResult<bool> {
    match test_kill_process_group(group) {
        Ok(()) | Err(Errno::PERM) => Ok(true),
        Err(Errno::SRCH) => Ok(false),
        Err(error) => Err(fault(WORKER_PROCESS_WAIT_OPERATION, error)),
    }
}

fn reserve<Update>(sender: &Sender<Update>) -> WorkerResult<OwnedPermit<Update>> {
    sender
        .clone()
        .try_reserve_owned()
        .map_err(|_| fault(WORKER_PROCESS_OUTPUT_OPERATION, OUTPUT_UNRESERVED))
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

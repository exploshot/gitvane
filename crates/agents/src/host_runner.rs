use crate::RepositoryLeaseFence;
use crate::host_process::{
    HostProcessIo, ProcessGroupGuard, deliver_stdin, group_is_empty, start_bounded_host_process_io,
    stop_group_blocking,
};
use crate::microvm::task_protocol::MAX_OUTPUT_BYTES;
use crate::process::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession, GuestTask,
    WorkerProcessLimits,
};
use crate::run_lifecycle::{
    AgentRunFuture, AgentRunner, GuestRunLaunch, RunBackendHandle, RunContext, RunHandle,
    RunnerExitEvidence, RunnerLiveness, RunnerStopProof, RunnerStopReport,
};
use rustix::process::Pid;
use shared_errors::microvm::{ResidueKind, TeardownResidue};
use shared_errors::{
    AgentRunError, Error, InvalidRequestSite, MicroVmRefusal, MicroVmSessionId, MicroVmStage,
    Result, WorkerError, WorkerResult,
};
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
use shared_types::microvm::{EventBytes, GuestExit, ScratchUsage, SessionEvent, TeardownReport};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::{Notify, mpsc, watch};

const HOST_READ_CHUNK_BYTES: usize = 8 * 1024;
const HOST_EVENT_QUEUE_CAPACITY: usize = 64;
const HOST_OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(5);
const HOST_RUNNER_AGENT: &str = "host-runner";
const HOST_IDENTITY_OPERATION: &str = "host_runner_leader_identity";
const HOST_ENVIRONMENT_ALLOW: &[&str] =
    &["HOME", "PATH", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "LANGUAGE", "TMPDIR"];
const HOST_ENVIRONMENT_FIXED_NAMES: &[&str] = &["PATH", "HOME", "SSH_AUTH_SOCK"];
const HOST_ENVIRONMENT_REFUSED_PREFIXES: &[&str] =
    &["LD_", "DYLD_", "GITVANE_", "DBUS_", "GIT_", "OP_"];
const HOST_ENVIRONMENT_REFUSED_SEGMENTS: &[&str] = &[
    "TOKEN",
    "SECRET",
    "SECRETS",
    "CREDENTIAL",
    "CREDENTIALS",
    "PASSWORD",
    "KEY",
    "COOKIE",
    "AUTH",
];

fn host_environment_name_refused(name: &str) -> bool {
    HOST_ENVIRONMENT_FIXED_NAMES.contains(&name)
        || HOST_ENVIRONMENT_REFUSED_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || name.split('_').any(|segment| {
            HOST_ENVIRONMENT_REFUSED_SEGMENTS
                .iter()
                .any(|refused| refused.eq_ignore_ascii_case(segment))
        })
}

fn environment_refused() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
    }
}

pub fn filtered_host_environment(
    requested: &[(OsString, OsString)],
) -> Result<Vec<(OsString, OsString)>> {
    let mut environment: Vec<(OsString, OsString)> = HOST_ENVIRONMENT_ALLOW
        .iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (OsString::from(*name), value)))
        .collect();
    for (name, value) in requested {
        let name_str = name.to_str().ok_or_else(environment_refused)?;
        if host_environment_name_refused(name_str) {
            return Err(environment_refused());
        }
        environment.retain(|(existing, _)| existing != name);
        environment.push((name.clone(), value.clone()));
    }
    Ok(environment)
}

fn host_run_environment(launch: &GuestRunLaunch) -> Result<Vec<(OsString, OsString)>> {
    let mut requested = Vec::with_capacity(launch.profile.environment_names.len());
    for name in &launch.profile.environment_names {
        let pair = launch
            .environment
            .iter()
            .find(|(key, _)| key.as_os_str() == OsStr::new(name.as_str()))
            .ok_or_else(environment_refused)?;
        requested.push(pair.clone());
    }
    filtered_host_environment(&requested)
}

fn classify_exit_status(status: std::process::ExitStatus) -> GuestExit {
    match status.code() {
        Some(code) => GuestExit::Code { code },
        None => match status.signal() {
            Some(signal) => GuestExit::Signal { signal },
            None => GuestExit::Lost,
        },
    }
}

struct ForwardedOutput {
    last_sequence: u64,
    output_limit_exceeded: bool,
    read_failed: bool,
}

async fn forward_output(
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    sender: mpsc::Sender<SessionEvent>,
) -> ForwardedOutput {
    let mut stdout_buffer = [0_u8; HOST_READ_CHUNK_BYTES];
    let mut stderr_buffer = [0_u8; HOST_READ_CHUNK_BYTES];
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut sequence = 0_u64;
    let mut total_bytes = 0_usize;
    let mut output_limit_exceeded = false;
    let mut read_failed = false;
    while !stdout_done || !stderr_done {
        tokio::select! {
            result = stdout.read(&mut stdout_buffer), if !stdout_done => {
                match result {
                    Ok(0) => stdout_done = true,
                    Ok(count) => {
                        if !send_output_chunk(&sender, &stdout_buffer[..count], true, &mut sequence, &mut total_bytes, &mut output_limit_exceeded).await {
                            stdout_done = true;
                            stderr_done = true;
                        }
                    }
                    Err(_) => { stdout_done = true; read_failed = true; }
                }
            }
            result = stderr.read(&mut stderr_buffer), if !stderr_done => {
                match result {
                    Ok(0) => stderr_done = true,
                    Ok(count) => {
                        if !send_output_chunk(&sender, &stderr_buffer[..count], false, &mut sequence, &mut total_bytes, &mut output_limit_exceeded).await {
                            stdout_done = true;
                            stderr_done = true;
                        }
                    }
                    Err(_) => { stderr_done = true; read_failed = true; }
                }
            }
        }
    }
    ForwardedOutput { last_sequence: sequence, output_limit_exceeded, read_failed }
}

async fn send_output_chunk(
    sender: &mpsc::Sender<SessionEvent>,
    bytes: &[u8],
    stdout: bool,
    sequence: &mut u64,
    total_bytes: &mut usize,
    output_limit_exceeded: &mut bool,
) -> bool {
    if *output_limit_exceeded {
        return true;
    }
    let budget = MAX_OUTPUT_BYTES.saturating_sub(*total_bytes);
    let accepted = bytes.len().min(budget);
    *total_bytes = total_bytes.saturating_add(bytes.len());
    if accepted > 0 {
        let Ok(event_bytes) = EventBytes::try_from(bytes[..accepted].to_vec()) else {
            return false;
        };
        *sequence += 1;
        let event = if stdout {
            SessionEvent::Stdout { sequence: *sequence, bytes: event_bytes }
        } else {
            SessionEvent::Stderr { sequence: *sequence, bytes: event_bytes }
        };
        if sender.send(event).await.is_err() {
            return false;
        }
    }
    if *total_bytes >= MAX_OUTPUT_BYTES {
        *output_limit_exceeded = true;
    }
    true
}

fn worker_error_to_agent(error: WorkerError) -> Error {
    match error {
        WorkerError::Operation(error) => error,
        other => Error::Agent {
            agent: HOST_RUNNER_AGENT.to_owned(),
            operation: HOST_IDENTITY_OPERATION,
            detail: other.to_string(),
        },
    }
}

fn leader_start_time(group: Pid) -> Result<u64> {
    crate::process::process_start_time(group.as_raw_pid() as u32)
        .map_err(worker_error_to_agent)?
        .ok_or_else(|| vm_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation))
}

fn group_leader_identity_matches(group: Pid, start_time: u64) -> bool {
    let pid = group.as_raw_pid() as u32;
    matches!(crate::process::process_start_time(pid), Ok(Some(observed)) if observed == start_time)
}

fn failed(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone(), cause: None }
}

fn vm_refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

fn runner_lost(run_id: AgentRunId) -> Error {
    Error::AgentRun { reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() } }
}

fn stop_unconfirmed(run_id: AgentRunId) -> Error {
    Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id: run_id.to_hex() } }
}

struct SupervisionChannels {
    events_tx: mpsc::Sender<SessionEvent>,
    status_tx: watch::Sender<RunnerLiveness>,
    stop_signal: Arc<Notify>,
}

async fn supervise_host_process(
    mut child: Child,
    mut guard: ProcessGroupGuard,
    session_id: MicroVmSessionId,
    limits: WorkerProcessLimits,
    stdout: ChildStdout,
    stderr: ChildStderr,
    channels: SupervisionChannels,
) -> TeardownReport {
    let SupervisionChannels { events_tx, status_tx, stop_signal } = channels;
    let forward = tokio::spawn(forward_output(stdout, stderr, events_tx.clone()));
    let deadline = tokio::time::Instant::now() + limits.max_runtime;
    let natural = tokio::select! {
        result = child.wait() => Some(result),
        () = tokio::time::sleep_until(deadline) => None,
        () = stop_signal.notified() => None,
    };
    let early_exit = match natural {
        Some(Ok(status)) => Some(classify_exit_status(status)),
        _ => None,
    };
    let group_stop = match guard.group() {
        Some(group) => match group_is_empty(group) {
            Ok(true) => {
                guard.mark_confirmed_empty();
                Ok(true)
            }
            Ok(false) => guard.stop_group(&mut child, limits.termination_grace).await,
            Err(error) => Err(error),
        },
        None => Ok(true),
    };
    let confirmed_empty = match group_stop {
        Ok(confirmed) => confirmed,
        Err(_) => false,
    };
    let exit = match early_exit {
        Some(exit) => exit,
        None => match child.wait().await {
            Ok(status) => classify_exit_status(status),
            Err(_) => GuestExit::Lost,
        },
    };
    let drained = tokio::time::timeout(HOST_OUTPUT_DRAIN_GRACE, forward).await;
    let (last_sequence, output_limit_exceeded, read_failed) = match drained {
        Ok(Ok(result)) => (result.last_sequence, result.output_limit_exceeded, result.read_failed),
        Ok(Err(_)) | Err(_) => (0, false, true),
    };
    let exit = if output_limit_exceeded {
        GuestExit::Failed { stage: MicroVmStage::Stream }
    } else {
        exit
    };
    let mut residue = Vec::new();
    if !confirmed_empty {
        residue.push(TeardownResidue {
            kind: ResidueKind::VmProcess,
            identifier: session_id.as_str().to_owned(),
        });
    }
    if read_failed {
        residue.push(TeardownResidue {
            kind: ResidueKind::Record,
            identifier: session_id.as_str().to_owned(),
        });
    }
    let teardown = TeardownReport {
        session_id: session_id.clone(),
        scratch_usage: ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: confirmed_empty,
        mounts_released: true,
        overlay_removed: true,
        residue,
    };
    status_tx.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(exit.clone())));
    let sequence = last_sequence.saturating_add(1).max(1);
    match tokio::time::timeout(
        limits.drain_deadline,
        events_tx.send(SessionEvent::Exited { sequence, outcome: exit }),
    )
    .await
    {
        Ok(Ok(())) | Ok(Err(_)) | Err(_) => {}
    }
    teardown
}

struct HostProcessSupervision {
    status_tx: watch::Sender<RunnerLiveness>,
    stop_signal: Arc<Notify>,
    supervisor: tokio::sync::Mutex<Option<tokio::task::JoinHandle<TeardownReport>>>,
    settled: tokio::sync::Mutex<Option<TeardownReport>>,
}

impl HostProcessSupervision {
    fn spawn(
        child: Child,
        guard: ProcessGroupGuard,
        session_id: MicroVmSessionId,
        limits: WorkerProcessLimits,
        stdout: ChildStdout,
        stderr: ChildStderr,
    ) -> (Arc<Self>, mpsc::Receiver<SessionEvent>) {
        let (events_tx, events_rx) = mpsc::channel(HOST_EVENT_QUEUE_CAPACITY);
        let (status_tx, _status_rx) = watch::channel(RunnerLiveness::Alive);
        let stop_signal = Arc::new(Notify::new());
        let channels = SupervisionChannels {
            events_tx,
            status_tx: status_tx.clone(),
            stop_signal: Arc::clone(&stop_signal),
        };
        let handle = tokio::spawn(supervise_host_process(
            child, guard, session_id, limits, stdout, stderr, channels,
        ));
        let supervision = Arc::new(Self {
            status_tx,
            stop_signal,
            supervisor: tokio::sync::Mutex::new(Some(handle)),
            settled: tokio::sync::Mutex::new(None),
        });
        (supervision, events_rx)
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status_tx.subscribe()
    }

    fn probe_alive(&self) -> bool {
        !matches!(*self.status_tx.borrow(), RunnerLiveness::Exited(_))
    }

    fn cancel(&self) {
        self.stop_signal.notify_one();
    }

    async fn stop(&self) -> std::result::Result<TeardownReport, ()> {
        self.stop_signal.notify_one();
        let mut supervisor = self.supervisor.lock().await;
        if let Some(handle) = supervisor.take() {
            let report = handle.await.map_err(|_| ())?;
            *self.settled.lock().await = Some(report.clone());
            return Ok(report);
        }
        drop(supervisor);
        self.settled.lock().await.clone().ok_or(())
    }
}

struct HostRunInner {
    run_id: AgentRunId,
    session_id: MicroVmSessionId,
    supervision: Arc<HostProcessSupervision>,
    events: StdMutex<Option<mpsc::Receiver<SessionEvent>>>,
}

struct HostBackendHandle {
    inner: Arc<HostRunInner>,
}

impl RunBackendHandle for HostBackendHandle {
    fn session_id(&self) -> MicroVmSessionId {
        self.inner.session_id.clone()
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.inner.supervision.terminal_status()
    }

    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let supervision = Arc::clone(&self.inner.supervision);
        Box::pin(async move { Ok(supervision.probe_alive()) })
    }

    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        self.inner
            .events
            .lock()
            .map_err(|_| runner_lost(self.inner.run_id))?
            .take()
            .ok_or_else(|| runner_lost(self.inner.run_id))
    }

    fn cancel(&self) {
        self.inner.supervision.cancel();
    }

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            inner.supervision.stop().await.map_err(|()| stop_unconfirmed(inner.run_id))
        })
    }
}

#[derive(Clone)]
struct TrackedHostRun {
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
    inner: Arc<HostRunInner>,
}

#[derive(Default)]
pub struct HostRunner {
    tracked: Arc<StdMutex<HashMap<AgentRunId, TrackedHostRun>>>,
}

impl HostRunner {
    pub fn new() -> Self {
        Self::default()
    }
}

impl AgentRunner for HostRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::Host
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let tracked = Arc::clone(&self.tracked);
        Box::pin(async move {
            context.input.validate()?;
            if context.required_isolation != IsolationClass::Host {
                return Err(Error::AgentRun {
                    reason: AgentRunError::IsolationUnavailable {
                        required: context.required_isolation.to_string(),
                        micro_vm_refusal: None,
                    },
                });
            }
            let RunContext { run_id, attempt, lease_fence, launch_fence, worktree, launch, .. } =
                context;
            let executable_path = Path::new(launch.profile.program.as_str());
            if !executable_path.is_absolute() {
                return Err(Error::invalid_agent_run(InvalidRequestSite::WorkerProfileInvalid));
            }
            let arguments: Vec<&str> =
                launch.profile.arguments.iter().map(String::as_str).collect();
            let environment = host_run_environment(&launch)?;
            let limits = launch.limits;
            let directory = worktree.canonical_path.clone();
            let session_id = MicroVmSessionId::try_from(run_id.to_hex())?;

            let mut spawned: Option<(HostProcessIo, ProcessGroupGuard)> = None;
            let mut spawn = || -> Result<()> {
                let io = start_bounded_host_process_io(
                    executable_path,
                    &arguments,
                    &directory,
                    environment.clone(),
                    false,
                )?;
                let guard = ProcessGroupGuard::new(&io.child)?;
                spawned = Some((io, guard));
                Ok(())
            };
            launch_fence.publish(&mut spawn)?;
            let (io, guard) = spawned.ok_or_else(|| {
                Error::invalid_agent_run(InvalidRequestSite::WorkerProfileInvalid)
            })?;
            let HostProcessIo { child, stdout, stderr, .. } = io;

            let (supervision, events_rx) = HostProcessSupervision::spawn(
                child,
                guard,
                session_id.clone(),
                limits,
                stdout,
                stderr,
            );
            let inner = Arc::new(HostRunInner {
                run_id,
                session_id,
                supervision,
                events: StdMutex::new(Some(events_rx)),
            });
            tracked.lock().map_err(|_| runner_lost(run_id))?.insert(
                run_id,
                TrackedHostRun { attempt, fence: lease_fence, inner: Arc::clone(&inner) },
            );
            RunHandle::micro_vm(run_id, attempt, Box::new(HostBackendHandle { inner }))
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        let tracked = Arc::clone(&self.tracked);
        let run_id = handle.run_id();
        let stop = handle.stop_micro_vm();
        Box::pin(async move {
            let report = stop.await?;
            if report.confirmed() {
                tracked.lock().map_err(|_| runner_lost(run_id))?.remove(&run_id);
            }
            Ok(report)
        })
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        let tracked = Arc::clone(&self.tracked);
        Box::pin(async move {
            let entry = tracked.lock().map_err(|_| runner_lost(run_id))?.get(&run_id).cloned();
            let Some(entry) = entry else {
                return Ok(None);
            };
            if entry.attempt != attempt || entry.fence != fence {
                return Ok(None);
            }
            let report =
                entry.inner.supervision.stop().await.map_err(|()| stop_unconfirmed(run_id))?;
            let clean = report.guest_stopped
                && report.sidecars_reaped
                && report.mounts_released
                && report.overlay_removed
                && report.residue.is_empty();
            if !clean {
                return Ok(None);
            }
            tracked.lock().map_err(|_| runner_lost(run_id))?.remove(&run_id);
            Ok(Some(RunnerStopProof::recovery_stopped(run_id, attempt, fence)))
        })
    }
}

struct TrackedHostCheck {
    group: Pid,
    start_time: u64,
    grace: Duration,
}

struct HostContainedSession {
    id: MicroVmSessionId,
    directory: PathBuf,
    sessions: Arc<StdMutex<HashMap<MicroVmSessionId, TrackedHostCheck>>>,
    supervision: Option<Arc<HostProcessSupervision>>,
    events: Option<mpsc::Receiver<SessionEvent>>,
}

fn empty_host_teardown(id: MicroVmSessionId, confirmed_empty: bool) -> TeardownReport {
    let residue = if confirmed_empty {
        Vec::new()
    } else {
        vec![TeardownResidue { kind: ResidueKind::VmProcess, identifier: id.as_str().to_owned() }]
    };
    TeardownReport {
        session_id: id,
        scratch_usage: ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: confirmed_empty,
        mounts_released: true,
        overlay_removed: true,
        residue,
    }
}

impl ContainedWorkerSession for HostContainedSession {
    fn session_id(&self) -> MicroVmSessionId {
        self.id.clone()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let profile = task.profile().clone();
        let input = task.input().map(|value| value.as_str().as_bytes().to_vec());
        let limits = task.limits();
        Box::pin(async move {
            let executable = profile.executable();
            if !executable.is_absolute() {
                return Err(vm_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation));
            }
            let mut arguments = Vec::with_capacity(profile.arguments().len());
            for argument in profile.arguments() {
                arguments.push(argument.to_str().ok_or_else(|| {
                    vm_refused(MicroVmStage::Boot, MicroVmRefusal::InvalidGuestProtocol)
                })?);
            }
            let environment = filtered_host_environment(profile.environment())?;
            let with_stdin = input.is_some();
            let io = start_bounded_host_process_io(
                executable,
                &arguments,
                &self.directory,
                environment,
                with_stdin,
            )?;
            let guard = ProcessGroupGuard::new(&io.child).map_err(|_| {
                vm_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)
            })?;
            let group = guard.group().ok_or_else(|| {
                vm_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)
            })?;
            let start_time = leader_start_time(group)?;
            let tracked = TrackedHostCheck { group, start_time, grace: limits.termination_grace };
            match self.sessions.lock() {
                Ok(mut sessions) => {
                    sessions.insert(self.id.clone(), tracked);
                }
                Err(_) => return Err(failed(MicroVmStage::Boot, &self.id)),
            }
            let HostProcessIo { child, stdin, stdout, stderr, .. } = io;
            if let Some(bytes) = input {
                tokio::spawn(async move {
                    match deliver_stdin(stdin, bytes).await {
                        Ok(()) | Err(_) => {}
                    }
                });
            }
            let (supervision, events) = HostProcessSupervision::spawn(
                child,
                guard,
                self.id.clone(),
                limits,
                stdout,
                stderr,
            );
            self.supervision = Some(supervision);
            self.events = Some(events);
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            let events =
                self.events.as_mut().ok_or_else(|| failed(MicroVmStage::Stream, &self.id))?;
            Ok(events.recv().await)
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        let id = self.id.clone();
        let sessions = Arc::clone(&self.sessions);
        let supervision = self.supervision.clone();
        Box::pin(async move {
            let Some(supervision) = supervision else {
                return Ok(empty_host_teardown(id, true));
            };
            let report = supervision.stop().await.map_err(|()| failed(MicroVmStage::Stop, &id))?;
            if report.sidecars_reaped && report.residue.is_empty() {
                match sessions.lock() {
                    Ok(mut sessions) => {
                        sessions.remove(&id);
                    }
                    Err(_) => return Err(failed(MicroVmStage::Stop, &id)),
                }
            }
            Ok(report)
        })
    }
}

#[derive(Default)]
pub struct HostContainedWorkerBackend {
    sessions: Arc<StdMutex<HashMap<MicroVmSessionId, TrackedHostCheck>>>,
}

impl HostContainedWorkerBackend {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ContainedWorkerBackend for HostContainedWorkerBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        if !task.profile().executable().is_absolute() {
            return Err(WorkerError::Operation(Error::invalid_agent_run(
                InvalidRequestSite::WorkerProfileInvalid,
            )));
        }
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())
    }

    fn start(
        &self,
        id: MicroVmSessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        let directory = launch.worktree().to_path_buf();
        let sessions = Arc::clone(&self.sessions);
        Box::pin(async move {
            Ok(Box::new(HostContainedSession {
                id,
                directory,
                sessions,
                supervision: None,
                events: None,
            }) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move { Ok(empty_host_teardown(id, true)) })
    }

    fn force_stop(&self, id: &MicroVmSessionId) -> Result<()> {
        let entry = match self.sessions.lock() {
            Ok(mut sessions) => sessions.remove(id),
            Err(_) => return Err(failed(MicroVmStage::Stop, id)),
        };
        let Some(TrackedHostCheck { group, start_time, grace }) = entry else {
            return Ok(());
        };
        if !group_leader_identity_matches(group, start_time) {
            return Ok(());
        }
        stop_group_blocking(group, grace)?;
        Ok(())
    }
}

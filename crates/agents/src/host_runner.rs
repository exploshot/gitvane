use crate::RepositoryLeaseFence;
use crate::child_io::{ChildCapture, ChildCaptureOptions, capture_child};
use crate::host_process::{
    HostProcessIo, ProcessGroupGuard, group_is_empty, start_bounded_host_process_io,
    stop_group_blocking,
};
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
use shared_types::microvm::{
    EventBytes, GuestExit, MAX_SESSION_EVENT_BYTES, ScratchUsage, SessionEvent, TeardownReport,
};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child as StdChild, Command as StdCommand, Stdio as StdStdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::{Notify, mpsc, watch};

const HOST_READ_CHUNK_BYTES: usize = 8 * 1024;
const HOST_EVENT_QUEUE_CAPACITY: usize = 64;
const HOST_CHECK_GRACE: Duration = Duration::from_secs(5);
const HOST_CHECK_READER_NAME: &str = "gitvane-host-check";
const HOST_ENVIRONMENT_ALLOW: &[&str] =
    &["HOME", "PATH", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "LANGUAGE", "TMPDIR"];

// NGG-4361: an own, fixed allow-list; nothing ambient reaches the agent that
// is not named here, and explicit launch-carried names are merged in after.
pub fn host_run_environment(launch: &GuestRunLaunch) -> Result<Vec<(OsString, OsString)>> {
    let mut environment: Vec<(OsString, OsString)> = HOST_ENVIRONMENT_ALLOW
        .iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (OsString::from(*name), value)))
        .collect();
    for name in &launch.profile.environment_names {
        let pair = launch
            .environment
            .iter()
            .find(|(key, _)| key.as_os_str() == OsStr::new(name.as_str()))
            .ok_or_else(|| Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
            })?;
        environment.retain(|(existing, _)| existing != &pair.0);
        environment.push(pair.clone());
    }
    Ok(environment)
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

fn failed(stage: MicroVmStage, session_id: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage, session_id: session_id.clone(), cause: None }
}

// NGG-4361: one task assigns every sequence number so stdout/stderr
// interleaving can never arrive out of order at the shared events channel.
async fn forward_output(
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    sender: mpsc::Sender<SessionEvent>,
) {
    let mut stdout_buffer = [0_u8; HOST_READ_CHUNK_BYTES];
    let mut stderr_buffer = [0_u8; HOST_READ_CHUNK_BYTES];
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut sequence = 0_u64;
    while !stdout_done || !stderr_done {
        tokio::select! {
            result = stdout.read(&mut stdout_buffer), if !stdout_done => {
                match result {
                    Ok(0) | Err(_) => stdout_done = true,
                    Ok(count) => {
                        let Ok(bytes) = EventBytes::try_from(stdout_buffer[..count].to_vec())
                        else {
                            stdout_done = true;
                            continue;
                        };
                        sequence += 1;
                        if sender.send(SessionEvent::Stdout { sequence, bytes }).await.is_err() {
                            return;
                        }
                    }
                }
            }
            result = stderr.read(&mut stderr_buffer), if !stderr_done => {
                match result {
                    Ok(0) | Err(_) => stderr_done = true,
                    Ok(count) => {
                        let Ok(bytes) = EventBytes::try_from(stderr_buffer[..count].to_vec())
                        else {
                            stderr_done = true;
                            continue;
                        };
                        sequence += 1;
                        if sender.send(SessionEvent::Stderr { sequence, bytes }).await.is_err() {
                            return;
                        }
                    }
                }
            }
        }
    }
}

async fn supervise_host_process(
    mut child: Child,
    mut guard: ProcessGroupGuard,
    session_id: MicroVmSessionId,
    limits: WorkerProcessLimits,
    status_tx: watch::Sender<RunnerLiveness>,
    stop_signal: Arc<Notify>,
) -> Result<TeardownReport> {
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
    let confirmed_empty = match guard.group() {
        Some(group) => {
            if group_is_empty(group)? {
                true
            } else {
                guard.stop_group(&mut child, limits.termination_grace).await?
            }
        }
        None => true,
    };
    let exit = match early_exit {
        Some(exit) => exit,
        None => match child.wait().await {
            Ok(status) => classify_exit_status(status),
            Err(_) => GuestExit::Lost,
        },
    };
    let _ = status_tx.send(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(exit)));
    let residue = if confirmed_empty {
        Vec::new()
    } else {
        vec![TeardownResidue {
            kind: ResidueKind::VmProcess,
            identifier: session_id.as_str().to_owned(),
        }]
    };
    Ok(TeardownReport {
        session_id,
        scratch_usage: ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: confirmed_empty,
        mounts_released: true,
        overlay_removed: true,
        residue,
    })
}

struct HostRunInner {
    run_id: AgentRunId,
    session_id: MicroVmSessionId,
    status_tx: watch::Sender<RunnerLiveness>,
    events: StdMutex<Option<mpsc::Receiver<SessionEvent>>>,
    stop_signal: Arc<Notify>,
    supervisor: tokio::sync::Mutex<Option<tokio::task::JoinHandle<Result<TeardownReport>>>>,
    settled: tokio::sync::Mutex<Option<TeardownReport>>,
    identity_json: Option<String>,
}

impl HostRunInner {
    fn stop_unconfirmed(&self) -> Error {
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id: self.run_id.to_hex() } }
    }

    async fn stop(&self) -> Result<TeardownReport> {
        self.stop_signal.notify_one();
        let mut supervisor = self.supervisor.lock().await;
        if let Some(handle) = supervisor.take() {
            drop(supervisor);
            let report = handle.await.map_err(|_| self.stop_unconfirmed())??;
            *self.settled.lock().await = Some(report.clone());
            return Ok(report);
        }
        drop(supervisor);
        self.settled.lock().await.clone().ok_or_else(|| self.stop_unconfirmed())
    }
}

pub struct HostBackendHandle {
    inner: Arc<HostRunInner>,
}

impl RunBackendHandle for HostBackendHandle {
    fn session_id(&self) -> MicroVmSessionId {
        self.inner.session_id.clone()
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.inner.status_tx.subscribe()
    }

    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { Ok(!matches!(*inner.status_tx.borrow(), RunnerLiveness::Exited(_))) })
    }

    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        self.inner
            .events
            .lock()
            .map_err(|_| Error::AgentRun {
                reason: AgentRunError::RunnerLost { run_id: self.inner.run_id.to_hex() },
            })?
            .take()
            .ok_or_else(|| Error::AgentRun {
                reason: AgentRunError::RunnerLost { run_id: self.inner.run_id.to_hex() },
            })
    }

    fn cancel(&self) {
        self.inner.stop_signal.notify_one();
    }

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { inner.stop().await })
    }

    fn child_process_identity_json(&self) -> Option<String> {
        self.inner.identity_json.clone()
    }
}

#[derive(Clone)]
struct TrackedHostRun {
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
    inner: Arc<HostRunInner>,
}

pub struct HostRunner {
    tracked: Arc<StdMutex<HashMap<AgentRunId, TrackedHostRun>>>,
}

impl Default for HostRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl HostRunner {
    pub fn new() -> Self {
        Self { tracked: Arc::new(StdMutex::new(HashMap::new())) }
    }

    fn runner_lost(run_id: AgentRunId) -> Error {
        Error::AgentRun { reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() } }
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

            let mut spawned: Option<HostProcessIo> = None;
            let mut spawn = || -> Result<()> {
                spawned = Some(start_bounded_host_process_io(
                    executable_path,
                    &arguments,
                    &directory,
                    environment.clone(),
                    false,
                )?);
                Ok(())
            };
            launch_fence.publish(&mut spawn)?;
            let io = spawned.ok_or_else(|| {
                Error::invalid_agent_run(InvalidRequestSite::WorkerProfileInvalid)
            })?;
            let HostProcessIo { child, stdout, stderr, .. } = io;

            let guard = ProcessGroupGuard::new(&child)?;
            let identity_json = match child.id() {
                Some(pid) => crate::process::process_identity_with_executable(pid)
                    .ok()
                    .and_then(|identity| serde_json::to_string(&identity).ok()),
                None => None,
            };
            let (status_tx, _status_rx) = watch::channel(RunnerLiveness::Alive);
            let (events_tx, events_rx) = mpsc::channel(HOST_EVENT_QUEUE_CAPACITY);
            let stop_signal = Arc::new(Notify::new());
            tokio::spawn(forward_output(stdout, stderr, events_tx));
            let supervisor = tokio::spawn(supervise_host_process(
                child,
                guard,
                session_id.clone(),
                limits,
                status_tx.clone(),
                Arc::clone(&stop_signal),
            ));
            let inner = Arc::new(HostRunInner {
                run_id,
                session_id,
                status_tx,
                events: StdMutex::new(Some(events_rx)),
                stop_signal,
                supervisor: tokio::sync::Mutex::new(Some(supervisor)),
                settled: tokio::sync::Mutex::new(None),
                identity_json,
            });
            tracked.lock().map_err(|_| Self::runner_lost(run_id))?.insert(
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
            if let Ok(mut tracked) = tracked.lock() {
                tracked.remove(&run_id);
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
            let entry =
                tracked.lock().map_err(|_| Self::runner_lost(run_id))?.get(&run_id).cloned();
            let Some(entry) = entry else {
                return Ok(None);
            };
            if entry.attempt != attempt || entry.fence != fence {
                return Ok(None);
            }
            let report = entry.inner.stop().await?;
            let clean = report.guest_stopped
                && report.sidecars_reaped
                && report.mounts_released
                && report.overlay_removed
                && report.residue.is_empty();
            if !clean {
                return Ok(None);
            }
            if let Ok(mut tracked) = tracked.lock() {
                tracked.remove(&run_id);
            }
            Ok(Some(RunnerStopProof::recovery_stopped(run_id, attempt, fence)))
        })
    }
}

struct HostContainedSession {
    id: MicroVmSessionId,
    directory: PathBuf,
    sessions: Arc<StdMutex<HashMap<MicroVmSessionId, Pid>>>,
    group: Option<Pid>,
    receiver: Option<mpsc::Receiver<Result<SessionEvent>>>,
}

fn build_output_events(capture: &ChildCapture, sequence: &mut u64) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    for (bytes, stdout) in [(&capture.stdout.bytes, true), (&capture.stderr.bytes, false)] {
        for chunk in bytes.chunks(MAX_SESSION_EVENT_BYTES) {
            let Ok(bytes) = EventBytes::try_from(chunk.to_vec()) else { continue };
            *sequence += 1;
            events.push(if stdout {
                SessionEvent::Stdout { sequence: *sequence, bytes }
            } else {
                SessionEvent::Stderr { sequence: *sequence, bytes }
            });
        }
    }
    events
}

#[allow(clippy::too_many_arguments)]
fn run_host_check(
    mut child: StdChild,
    group: Pid,
    limits: WorkerProcessLimits,
    id: MicroVmSessionId,
    sessions: Arc<StdMutex<HashMap<MicroVmSessionId, Pid>>>,
    input: Option<Vec<u8>>,
    sender: mpsc::Sender<Result<SessionEvent>>,
) {
    let captured = capture_child(
        &mut child,
        ChildCaptureOptions {
            input: input.as_deref(),
            max_output_bytes: crate::microvm::task_protocol::MAX_OUTPUT_BYTES,
            truncate: true,
            timeout: Some(limits.max_runtime),
            drain_timeout: limits.drain_deadline,
            cancelled: None,
        },
    );
    let mut sequence = 0_u64;
    let (events_tail, exit) = match captured {
        Ok(capture) => {
            let events = build_output_events(&capture, &mut sequence);
            (events, classify_exit_status(capture.status))
        }
        Err(_) => {
            if let Err(error) = child.kill() {
                eprintln!("host check leader kill failed: {error}");
            }
            (Vec::new(), GuestExit::Lost)
        }
    };
    let confirmed_empty = match group_is_empty(group) {
        Ok(true) => true,
        _ => match stop_group_blocking(group, limits.termination_grace) {
            Ok(empty) => empty,
            Err(error) => {
                eprintln!("host check group stop failed: {error}");
                false
            }
        },
    };
    if confirmed_empty && let Ok(mut sessions) = sessions.lock() {
        sessions.remove(&id);
    }
    for event in events_tail {
        if sender.blocking_send(Ok(event)).is_err() {
            return;
        }
    }
    sequence += 1;
    let _ = sender.blocking_send(Ok(SessionEvent::Exited { sequence, outcome: exit }));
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
            let mut command = StdCommand::new(profile.executable());
            command
                .args(profile.arguments())
                .current_dir(&self.directory)
                .env_clear()
                .envs(profile.environment().iter().cloned())
                .process_group(0)
                .stdin(if input.is_some() { StdStdio::piped() } else { StdStdio::null() })
                .stdout(StdStdio::piped())
                .stderr(StdStdio::piped());
            let child = command.spawn().map_err(|_| {
                vm_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)
            })?;
            let group =
                i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(|| {
                    vm_refused(MicroVmStage::Boot, MicroVmRefusal::InsufficientIsolation)
                })?;
            if let Ok(mut sessions) = self.sessions.lock() {
                sessions.insert(self.id.clone(), group);
            }
            self.group = Some(group);
            let (sender, receiver) = mpsc::channel(HOST_EVENT_QUEUE_CAPACITY);
            self.receiver = Some(receiver);
            let id = self.id.clone();
            let sessions = Arc::clone(&self.sessions);
            std::thread::Builder::new()
                .name(HOST_CHECK_READER_NAME.to_owned())
                .spawn(move || run_host_check(child, group, limits, id, sessions, input, sender))
                .map_err(|_| {
                    vm_refused(MicroVmStage::Stream, MicroVmRefusal::InsufficientIsolation)
                })?;
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        let id = self.id.clone();
        Box::pin(async move {
            let receiver =
                self.receiver.as_mut().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
            receiver.recv().await.transpose()
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        let id = self.id.clone();
        let group = self.group.take();
        let sessions = Arc::clone(&self.sessions);
        Box::pin(async move {
            let confirmed_empty = match group {
                Some(group) => {
                    let group_id = id.clone();
                    tokio::task::spawn_blocking(move || -> Result<bool> {
                        if group_is_empty(group)? {
                            return Ok(true);
                        }
                        stop_group_blocking(group, HOST_CHECK_GRACE)
                    })
                    .await
                    .map_err(|_| failed(MicroVmStage::Stop, &group_id))??
                }
                None => true,
            };
            // NGG-4361: only drop the force-stop registration once confirmed empty.
            if confirmed_empty && let Ok(mut sessions) = sessions.lock() {
                sessions.remove(&id);
            }
            Ok(empty_host_teardown(id, confirmed_empty))
        })
    }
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

fn vm_refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

#[derive(Default)]
pub struct HostContainedWorkerBackend {
    sessions: Arc<StdMutex<HashMap<MicroVmSessionId, Pid>>>,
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
                group: None,
                receiver: None,
            }) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move { Ok(empty_host_teardown(id, true)) })
    }

    fn force_stop(&self, id: &MicroVmSessionId) -> Result<()> {
        let group = match self.sessions.lock() {
            Ok(mut sessions) => sessions.remove(id),
            Err(_) => None,
        };
        if let Some(group) = group {
            stop_group_blocking(group, HOST_CHECK_GRACE)?;
        }
        Ok(())
    }
}

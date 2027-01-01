use crate::conflict_delivery::place_host_conflict_bundle;
use crate::host_launch::HostKeyRunCredential;
use crate::host_process::{
    HostProcessIo, ProcessGroupGuard, end_leftover_group, process_group_from_pid, spawn_host_run,
    stop_orphaned_process_group,
};
use crate::microvm::session::failed_guest_exit;
use crate::microvm::session::helpers::{failed, lock};
use crate::microvm::task_protocol::MAX_OUTPUT_BYTES;
use crate::process::{Lifeline, RecordedProcess, recorded_process};
use crate::run_lifecycle::runner_lost;
use crate::run_value_redaction::RunValueRedactor;
use crate::{
    AgentRunFuture, AgentRunner, ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend,
    ContainedWorkerSession, GuestTask, RepositoryLeaseFence, RunBackendHandle, RunClock,
    RunContext, RunHandle, RunnerExitEvidence, RunnerLiveness, RunnerStopProof, RunnerStopReport,
    WorkerProcessLimits,
};
use shared_errors::microvm::{ResidueKind, TeardownResidue};
use shared_errors::{
    AgentRunError, AgentToolingRejection, Error, InvalidRequestSite, MicroVmRefusal,
    MicroVmSessionId as SessionId, MicroVmStage as Stage, Result, WorkerResult,
};
use shared_types::agent_runtime::{AgentRunId, IsolationClass, RunAttempt};
use shared_types::durable::{MAX_AGENT_OUTPUT_BYTES, MIN_AGENT_OUTPUT_BYTES};
use shared_types::microvm::{
    EventBytes, GuestExit, ScratchUsage, SessionEvent as Event, TeardownReport,
};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{Notify, mpsc, watch};

const MIN_REDACTED_SERVER_VALUE_BYTES: usize = 6;
const HOST_READ_CHUNK_BYTES: usize = 8 * 1024;
const HOST_EVENT_QUEUE_CAPACITY: usize = 64;
const HOST_OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(5);
const HOST_GROUP_RECOVERY_GRACE: Duration = Duration::from_secs(5);
const HOST_RUN_MARKER: &str = "GITVANE_HOST_RUN";
const RUN_GATE_SHELL: &str = "/bin/sh";
const RUN_GATE_NAME: &str = "gitvane-run";
const RUN_GATE_SCRIPT: &str = "IFS= read -r gate && exec \"$@\"";
const RUN_GATE_RELEASE: &[u8] = b"\n";
const HOST_ENVIRONMENT_ALLOW: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "TERM",
    "TMPDIR",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "SSL_CERT_FILE",
    "NIX_SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

fn environment_refused() -> Error {
    Error::MicroVmRefused {
        stage: Stage::Preflight,
        reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
    }
}

fn inherited_name_allowed(name: &OsStr) -> bool {
    name.to_str().is_some_and(|key| HOST_ENVIRONMENT_ALLOW.contains(&key) || key.starts_with("LC_"))
}

pub(crate) async fn filtered_host_environment(
    inherited: &[(OsString, OsString)],
) -> Result<Vec<(OsString, OsString)>> {
    let mut environment: BTreeMap<_, _> =
        std::env::vars_os().filter(|(name, _)| inherited_name_allowed(name)).collect();
    for (name, value) in inherited {
        if !inherited_name_allowed(name) {
            return Err(environment_refused());
        }
        environment.insert(name.clone(), value.clone());
    }
    let path = std::env::join_paths(
        tokio::task::spawn_blocking(crate::cli_launch_paths)
            .await
            .map_err(|_| environment_refused())??,
    )
    .map_err(|_| environment_refused())?;
    environment.insert(OsString::from("PATH"), path);
    Ok(environment.into_iter().collect())
}

fn spawn_guarded(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    input: Vec<u8>,
    session: &SessionId,
) -> Result<GuardedHostProcess> {
    let refused = |_: Error| failed(Stage::Preflight, session);
    let io = spawn_host_run(program, arguments, directory, environment, input).map_err(refused)?;
    let guard = ProcessGroupGuard::new(&io.child).map_err(refused)?;
    Ok(GuardedHostProcess { guard, io })
}

fn spawn_gated(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    input: &[u8],
    session: &SessionId,
) -> Result<GuardedHostProcess> {
    let program = program.to_str().ok_or_else(environment_refused)?;
    let mut gated = vec!["-c", RUN_GATE_SCRIPT, RUN_GATE_NAME, program];
    gated.extend(arguments);
    let input = [RUN_GATE_RELEASE, input].concat();
    spawn_guarded(Path::new(RUN_GATE_SHELL), &gated, directory, environment, input, session)
}

struct GuardedHostProcess {
    guard: ProcessGroupGuard,
    io: HostProcessIo,
}

async fn run_refused(refusal: Option<&mut watch::Receiver<Option<Error>>>) {
    if let Some(refusal) = refusal {
        let open = refusal.wait_for(Option::is_some).await.is_ok();
        if open {
            return;
        }
    }
    std::future::pending().await
}

fn classify_exit_status(status: std::process::ExitStatus) -> GuestExit {
    match (status.code(), status.signal()) {
        (Some(code), _) => GuestExit::Code { code },
        (None, Some(signal)) => GuestExit::Signal { signal },
        (None, None) => GuestExit::Lost,
    }
}

#[derive(Default)]
struct OutputProgress {
    sequence: AtomicU64,
    sending: AtomicBool,
    reader_closed: AtomicBool,
}

impl OutputProgress {
    async fn send(&self, sender: &mpsc::Sender<Event>, event: impl FnOnce(u64) -> Event) {
        if self.reader_closed.load(Ordering::Acquire) {
            return;
        }
        self.sending.store(true, Ordering::Release);
        match sender.reserve().await {
            Ok(permit) => {
                let sequence = self.sequence.fetch_add(1, Ordering::AcqRel) + 1;
                permit.send(event(sequence));
            }
            Err(_) => {
                self.reader_closed.store(true, Ordering::Release);
            }
        }
        self.sending.store(false, Ordering::Release);
    }
}

async fn deliver_input(
    mut stdin: ChildStdin,
    input: Vec<u8>,
    stop_signal: Arc<Notify>,
    session_id: SessionId,
) -> Result<()> {
    match stdin.write_all(&input).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(_) => {
            stop_signal.notify_one();
            Err(failed(Stage::Stream, &session_id))
        }
    }
}

async fn forward_output(
    (mut stdout, mut stdout_redactor): (ChildStdout, RunValueRedactor),
    (mut stderr, mut stderr_redactor): (ChildStderr, RunValueRedactor),
    sender: mpsc::Sender<Event>,
    progress: Arc<OutputProgress>,
    output_bytes: u64,
    stop_signal: Arc<Notify>,
    session_id: SessionId,
) -> Result<bool> {
    let mut stdout_buffer = [0_u8; HOST_READ_CHUNK_BYTES];
    let mut stderr_buffer = [0_u8; HOST_READ_CHUNK_BYTES];
    let (mut stdout_done, mut stderr_done) = (false, false);
    let mut total_bytes = 0_u64;
    while !stdout_done || !stderr_done {
        let (result, is_stdout) = tokio::select! {
            result = stdout.read(&mut stdout_buffer), if !stdout_done => (result, true),
            result = stderr.read(&mut stderr_buffer), if !stderr_done => (result, false),
        };
        let count = result.map_err(|_| failed(Stage::Stream, &session_id))?;
        let count_u64 = u64::try_from(count).map_err(|_| failed(Stage::Stream, &session_id))?;
        total_bytes += count_u64;
        if total_bytes > output_bytes {
            stop_signal.notify_one();
            progress
                .send(&sender, |sequence| Event::OutputTruncated {
                    sequence,
                    dropped_bytes: count_u64,
                })
                .await;
            return Ok(true);
        }
        let (redactor, buffer, done) = if is_stdout {
            (&mut stdout_redactor, &stdout_buffer, &mut stdout_done)
        } else {
            (&mut stderr_redactor, &stderr_buffer, &mut stderr_done)
        };
        *done = count == 0;
        let clean = if *done { redactor.finish() } else { redactor.push(&buffer[..count]) };
        if clean.is_empty() {
            continue;
        }
        let bytes = EventBytes::try_from(clean)?;
        progress
            .send(&sender, |sequence| {
                if is_stdout {
                    Event::Stdout { sequence, bytes }
                } else {
                    Event::Stderr { sequence, bytes }
                }
            })
            .await;
    }
    Ok(false)
}

fn host_teardown(id: SessionId, confirmed_empty: bool) -> TeardownReport {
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

struct SupervisedHost {
    guard: ProcessGroupGuard,
    child: tokio::process::Child,
    host_key: Option<HostKeyRunCredential>,
    conflict_bundle: Option<tempfile::TempDir>,
    _lifeline: Option<Lifeline>,
}

impl SupervisedHost {
    async fn stop_group(&mut self, grace: Duration) -> Result<bool> {
        self.revoke();
        let confirmed_empty = self.guard.stop_group(&mut self.child, grace).await?;
        if confirmed_empty {
            self.host_key = None;
            drop(self.conflict_bundle.take());
        }
        Ok(confirmed_empty)
    }

    fn revoke(&self) {
        if let Some(credential) = &self.host_key {
            credential.revoke();
        }
    }
}

impl Drop for SupervisedHost {
    fn drop(&mut self) {
        self.revoke();
    }
}

enum SupervisorState {
    Running(tokio::task::JoinHandle<(Result<TeardownReport>, SupervisedHost)>),
    Finished(Result<TeardownReport>, Box<SupervisedHost>),
    Lost,
}

struct HostSession {
    id: SessionId,
    status: watch::Receiver<RunnerLiveness>,
    stop_signal: Arc<Notify>,
    supervisor: tokio::sync::Mutex<SupervisorState>,
    events: StdMutex<Option<mpsc::Receiver<Event>>>,
    host_relay: StdMutex<Option<crate::host_relay::HostRelayListener>>,
    clock: Arc<RunClock>,
}

fn run_value_redactor(
    host_key: Option<&HostKeyRunCredential>,
    server_environment: &[(OsString, OsString)],
) -> RunValueRedactor {
    let key = host_key.map(|credential| credential.run_value().as_bytes().to_vec());
    let passed = server_environment
        .iter()
        .map(|(_, value)| value.as_encoded_bytes())
        .filter(|value| value.len() >= MIN_REDACTED_SERVER_VALUE_BYTES);
    let escaped = passed.clone().filter_map(json_escaped);
    RunValueRedactor::of(key.into_iter().chain(passed.map(<[u8]>::to_vec)).chain(escaped))
}

fn json_escaped(value: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(value).ok()?;
    let quoted = serde_json::to_string(text).ok()?;
    let inner = quoted.strip_prefix('"')?.strip_suffix('"')?;
    (inner != text).then(|| inner.as_bytes().to_vec())
}

impl HostSession {
    fn spawn(
        spawned: GuardedHostProcess,
        session_id: SessionId,
        limits: WorkerProcessLimits,
        output_bytes: u64,
        host_relay: Option<crate::host_relay::HostRelayListener>,
        host_key: Option<HostKeyRunCredential>,
        conflict_bundle: Option<tempfile::TempDir>,
    ) -> Arc<Self> {
        let GuardedHostProcess { guard, io } = spawned;
        let HostProcessIo { child, input, stdout, stderr, lifeline } = io;
        let redactor = match &host_relay {
            Some(relay) => relay.redactor.clone(),
            None => RunValueRedactor::default(),
        };
        let mut refusal = host_key.as_ref().map(HostKeyRunCredential::refusal);
        let (events_tx, events_rx) = mpsc::channel(HOST_EVENT_QUEUE_CAPACITY);
        let (status_tx, status) = watch::channel(RunnerLiveness::Alive);
        let stop_signal = Arc::new(Notify::new());
        let signal = Arc::clone(&stop_signal);
        let clock = Arc::<RunClock>::default();
        let run_clock = Arc::clone(&clock);
        let id = session_id.clone();
        let mut supervised =
            SupervisedHost { guard, child, host_key, conflict_bundle, _lifeline: lifeline };
        let started = tokio::time::Instant::now();
        let handle = tokio::spawn(async move {
            let progress = Arc::new(OutputProgress::default());
            let mut delivery = tokio::task::JoinSet::new();
            if let Some((stdin, input)) = input {
                delivery.spawn(deliver_input(
                    stdin,
                    input,
                    Arc::clone(&signal),
                    session_id.clone(),
                ));
            }
            let mut forward = tokio::task::JoinSet::new();
            forward.spawn(forward_output(
                (stdout, redactor.clone()),
                (stderr, redactor),
                events_tx.clone(),
                Arc::clone(&progress),
                output_bytes,
                Arc::clone(&signal),
                session_id.clone(),
            ));
            let result = async {
                let mut out_of_time = false;
                let natural = tokio::select! {
                    biased;
                    result = supervised.child.wait() => Some(result),
                    () = run_clock.expired(started, limits.max_runtime) => {
                        out_of_time = true;
                        None
                    }
                    () = signal.notified() => None,
                    () = run_refused(refusal.as_mut()) => None,
                };
                let confirmed_empty = supervised.stop_group(limits.termination_grace).await?;
                delivery.abort_all();
                let mut exit = match natural {
                    Some(status) => {
                        classify_exit_status(status.map_err(|_| failed(Stage::Stop, &session_id))?)
                    }
                    None => match supervised
                        .child
                        .try_wait()
                        .map_err(|_| failed(Stage::Stop, &session_id))?
                    {
                        Some(status) => classify_exit_status(status),
                        None => GuestExit::Lost,
                    },
                };
                while let Some(delivered) = delivery.join_next().await {
                    match delivered {
                        Ok(Ok(())) => {}
                        Ok(Err(_)) => exit = GuestExit::Failed { stage: Stage::Stream },
                        Err(error) if error.is_cancelled() => {}
                        Err(_) => return Err(failed(Stage::Stream, &session_id)),
                    }
                }
                let drained = loop {
                    match tokio::time::timeout(HOST_OUTPUT_DRAIN_GRACE, forward.join_next()).await {
                        Ok(result) => {
                            break Some(
                                result
                                    .ok_or_else(|| failed(Stage::Stream, &session_id))?
                                    .map_err(|_| failed(Stage::Stream, &session_id))?,
                            );
                        }
                        Err(_) if progress.sending.load(Ordering::Acquire) => continue,
                        Err(_) => {
                            forward.abort_all();
                            match forward
                                .join_next()
                                .await
                                .ok_or_else(|| failed(Stage::Stream, &session_id))?
                            {
                                Err(error) if error.is_cancelled() => break None,
                                Err(_) => return Err(failed(Stage::Stream, &session_id)),
                                Ok(result) => break Some(result),
                            }
                        }
                    }
                };
                match drained {
                    None => {
                        progress.send(&events_tx, |sequence| Event::OutputCutOff { sequence }).await
                    }
                    Some(result) => {
                        if result? {
                            exit = GuestExit::Failed { stage: Stage::Stream };
                        }
                    }
                }
                if out_of_time {
                    exit = GuestExit::Failed { stage: Stage::Stream };
                }
                if let Some(error) = refusal.as_ref().and_then(|refusal| refusal.borrow().clone()) {
                    exit = failed_guest_exit(&error, Stage::Egress);
                }
                progress
                    .send(&events_tx, |sequence| Event::Exited { sequence, outcome: exit.clone() })
                    .await;
                status_tx.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(exit)));
                Ok(host_teardown(session_id, confirmed_empty))
            }
            .await;
            if result.is_err() {
                status_tx.send_replace(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                    GuestExit::Lost,
                )));
            }
            (result, supervised)
        });
        Arc::new(Self {
            id,
            status,
            stop_signal,
            supervisor: tokio::sync::Mutex::new(SupervisorState::Running(handle)),
            events: StdMutex::new(Some(events_rx)),
            host_relay: StdMutex::new(host_relay),
            clock,
        })
    }

    async fn finish(&self) -> Result<TeardownReport> {
        self.stop_signal.notify_one();
        let mut state = self.supervisor.lock().await;
        if let SupervisorState::Running(handle) = &mut *state {
            *state = match handle.await {
                Ok((result, supervised)) => SupervisorState::Finished(result, Box::new(supervised)),
                Err(_) => SupervisorState::Lost,
            };
        }
        let SupervisorState::Finished(result, supervised) = &mut *state else {
            return Err(failed(Stage::Stop, &self.id));
        };
        if !result.as_ref().is_ok_and(|report| report.sidecars_reaped && report.residue.is_empty())
        {
            *result = supervised
                .stop_group(Duration::ZERO)
                .await
                .map(|empty| host_teardown(self.id.clone(), empty));
        }
        result.clone()
    }
}

impl RunBackendHandle for Arc<HostSession> {
    fn session_id(&self) -> SessionId {
        self.id.clone()
    }
    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.clone()
    }
    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let status = self.status.clone();
        let id = self.id.clone();
        Box::pin(async move {
            if !matches!(*status.borrow(), RunnerLiveness::Alive) {
                return Ok(false);
            }
            status.has_changed().map_err(|_| failed(Stage::Stream, &id))?;
            Ok(true)
        })
    }
    fn take_events(&self) -> Result<mpsc::Receiver<Event>> {
        lock(&self.events, &self.id)?.take().ok_or_else(|| failed(Stage::Stream, &self.id))
    }
    fn cancel(&self) {
        self.stop_signal.notify_one();
    }
    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let session = Arc::clone(self);
        Box::pin(async move { session.finish().await })
    }
    fn open_host_mcp_channel(
        &self,
        _run_id: AgentRunId,
        _fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<crate::microvm::session::McpHostChannel> {
        let session = Arc::clone(self);
        Box::pin(async move {
            let relay = lock(&session.host_relay, &session.id)?.take();
            let relay = relay.ok_or_else(|| failed(Stage::Preflight, &session.id))?;
            Ok(relay.accept().await?.with_run_clock(Arc::clone(&session.clock)))
        })
    }
}

#[derive(Clone)]
struct TrackedHostRun {
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
    session: Arc<HostSession>,
}

pub struct PersistedHostProcessIdentity {
    pub attempt: RunAttempt,
    pub fence: u64,
    pub identity_json: Option<String>,
}

pub type HostIdentityLookup =
    Arc<dyn Fn(AgentRunId) -> Result<Option<PersistedHostProcessIdentity>> + Send + Sync>;

pub type HostIdentityRecorder =
    Arc<dyn Fn(AgentRunId, PersistedHostProcessIdentity) -> Result<()> + Send + Sync>;

pub struct HostRunner {
    tracked: Arc<StdMutex<HashMap<AgentRunId, TrackedHostRun>>>,
    output_limit: Arc<dyn Fn() -> Result<u64> + Send + Sync>,
    identity_lookup: HostIdentityLookup,
    identity_recorder: HostIdentityRecorder,
}

impl HostRunner {
    pub fn new(
        output_limit: Arc<dyn Fn() -> Result<u64> + Send + Sync>,
        identity_lookup: HostIdentityLookup,
        identity_recorder: HostIdentityRecorder,
    ) -> Self {
        Self {
            tracked: Arc::new(StdMutex::new(HashMap::new())),
            output_limit,
            identity_lookup,
            identity_recorder,
        }
    }
}

impl AgentRunner for HostRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::Host
    }
    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let tracked = Arc::clone(&self.tracked);
        let output_limit = Arc::clone(&self.output_limit);
        let identity_recorder = Arc::clone(&self.identity_recorder);
        Box::pin(async move {
            context.input.validate()?;
            let output_bytes = output_limit()?;
            if !(MIN_AGENT_OUTPUT_BYTES..=MAX_AGENT_OUTPUT_BYTES).contains(&output_bytes) {
                return Err(Error::invalid_agent_run(InvalidRequestSite::WorkerLimitsInvalid));
            }
            if context.required_isolation != IsolationClass::Host {
                return Err(Error::AgentRun {
                    reason: AgentRunError::IsolationUnavailable {
                        required: context.required_isolation.to_string(),
                        micro_vm_refusal: None,
                    },
                });
            }
            let directory = context.worktree.canonical_path.clone();
            let fence = context.lease_fence;
            let RunContext { run_id, attempt, launch_fence, launch, host_relay, .. } = context;
            let mut conflict_bundle = None;
            let (executable_path, arguments, environment, input, session_id, relay, host_key) =
                match host_relay {
                    Some(mut prepared) => {
                        let mut relay = prepared.relay.take().ok_or(Error::AgentTooling {
                            reason: AgentToolingRejection::HostProfileRequired,
                        })?;
                        let host_key = prepared.host_key.take();
                        let server_environment = std::mem::take(&mut prepared.server_environment);
                        relay.redactor = run_value_redactor(host_key.as_ref(), &server_environment);
                        let mut command = match (prepared.launch, &host_key) {
                            (crate::LaneLaunch::Subscription(command), None)
                            | (crate::LaneLaunch::ApiKey { command, .. }, Some(_)) => command,
                            _ => {
                                return Err(Error::AgentTooling {
                                    reason: AgentToolingRejection::HostKeyConfigurationRejected,
                                });
                            }
                        };
                        let locations =
                            crate::host_launch::host_cli_locations_for(command.program)?;
                        conflict_bundle = place_host_conflict_bundle(&mut command)?;
                        let mut environment = crate::host_launch::host_cli_environment(
                            &mut command,
                            &directory,
                            host_key.as_ref(),
                            &launch_fence.cancel_handle(),
                        )
                        .await?;
                        environment.extend(server_environment);
                        let executable_path =
                            crate::host_launch::host_executable(command.program, &locations)?;
                        (
                            executable_path,
                            command.arguments,
                            environment,
                            command.stdin,
                            SessionId::try_from(run_id.to_hex())?,
                            Some(relay),
                            host_key,
                        )
                    }
                    None => {
                        let executable_path = PathBuf::from(launch.profile.program.as_str());
                        if !executable_path.is_absolute() {
                            return Err(Error::invalid_agent_run(
                                InvalidRequestSite::WorkerProfileInvalid,
                            ));
                        }
                        let inherited = launch
                            .profile
                            .environment_names
                            .iter()
                            .map(|name| {
                                launch
                                    .environment
                                    .iter()
                                    .find(|(key, _)| key == OsStr::new(name))
                                    .cloned()
                                    .ok_or_else(environment_refused)
                            })
                            .collect::<Result<Vec<_>>>()?;
                        let environment = filtered_host_environment(&inherited).await?;
                        let session_id = SessionId::try_from(run_id.to_hex())?;
                        (
                            executable_path,
                            launch.profile.arguments.clone(),
                            environment,
                            Vec::new(),
                            session_id,
                            None,
                            None,
                        )
                    }
                };
            let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();

            let mut tracked = tracked.lock().map_err(|_| runner_lost(run_id))?;
            let mut spawned = None;
            let published = launch_fence.publish(&mut || {
                let gated = spawn_gated(
                    executable_path.as_path(),
                    &arguments,
                    &directory,
                    [environment.clone(), vec![(HOST_RUN_MARKER.into(), run_id.to_hex().into())]]
                        .concat(),
                    &input,
                    &session_id,
                )?;
                let identity_json = crate::process::child_identity_json(&gated.io.child)
                    .map_err(|_| failed(Stage::Preflight, &session_id))?;
                identity_recorder(
                    run_id,
                    PersistedHostProcessIdentity {
                        attempt,
                        fence: fence.get(),
                        identity_json: Some(identity_json),
                    },
                )?;
                spawned = Some(gated);
                Ok(())
            });
            if published.is_err()
                && let Some(credential) = &host_key
            {
                credential.revoke();
            }
            published?;
            let spawned = spawned.ok_or_else(|| {
                Error::invalid_agent_run(InvalidRequestSite::WorkerProfileInvalid)
            })?;
            let session = HostSession::spawn(
                spawned,
                session_id,
                launch.limits,
                output_bytes,
                relay,
                host_key,
                conflict_bundle,
            );
            tracked
                .insert(run_id, TrackedHostRun { attempt, fence, session: Arc::clone(&session) });
            RunHandle::micro_vm(run_id, attempt, Box::new(session))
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
        let identity_lookup = Arc::clone(&self.identity_lookup);
        Box::pin(async move {
            let entry = tracked.lock().map_err(|_| runner_lost(run_id))?.get(&run_id).cloned();
            if let Some(entry) = entry {
                if entry.attempt != attempt || entry.fence != fence {
                    return Ok(None);
                }
                let report = entry.session.finish().await?;
                if !report.sidecars_reaped || !report.residue.is_empty() {
                    return Ok(None);
                }
                tracked.lock().map_err(|_| runner_lost(run_id))?.remove(&run_id);
                return Ok(Some(RunnerStopProof::recovery_stopped(run_id, attempt, fence)));
            }
            recover_lost_across_restart(run_id, attempt, fence, identity_lookup).await
        })
    }
}

async fn recover_lost_across_restart(
    run_id: AgentRunId,
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
    identity_lookup: HostIdentityLookup,
) -> Result<Option<RunnerStopProof>> {
    let never_released = || Some(RunnerStopProof::recovery_stopped(run_id, attempt, fence));
    let Some(persisted) = identity_lookup(run_id)? else {
        return Ok(never_released());
    };
    if persisted.attempt < attempt {
        return Ok(never_released());
    }
    if persisted.attempt != attempt || fence.get() != persisted.fence {
        return Ok(None);
    }
    let Some(identity_json) = persisted.identity_json else {
        return Ok(None);
    };
    let ended = match recorded_process(&identity_json).map_err(|_| runner_lost(run_id))? {
        RecordedProcess::Ended => Some(false),
        RecordedProcess::LeaderGone(pid) => {
            let marker = format!("{HOST_RUN_MARKER}={}", run_id.to_hex());
            end_leftover_group(process_group_from_pid(pid)?, marker, HOST_GROUP_RECOVERY_GRACE)
                .await?
        }
        RecordedProcess::Live(pid) => {
            stop_orphaned_process_group(process_group_from_pid(pid)?, HOST_GROUP_RECOVERY_GRACE)
                .await?
                .then_some(true)
        }
    };
    Ok(ended.and_then(|ended| never_released().map(|proof| proof.having_ended_leftovers(ended))))
}

struct HostContainedSession {
    id: SessionId,
    directory: PathBuf,
    sessions: Arc<StdMutex<HashMap<SessionId, Arc<HostSession>>>>,
    session: Option<Arc<HostSession>>,
    events: Option<mpsc::Receiver<Event>>,
}

impl ContainedWorkerSession for HostContainedSession {
    fn session_id(&self) -> SessionId {
        self.id.clone()
    }
    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let profile = task.profile().clone();
        let limits = task.limits();
        Box::pin(async move {
            if self.session.is_some() {
                return Err(environment_refused());
            }
            let arguments: Vec<&str> = profile
                .arguments()
                .iter()
                .map(|argument| argument.to_str().ok_or_else(environment_refused))
                .collect::<Result<_>>()?;
            let environment = filtered_host_environment(profile.environment()).await?;
            let mut sessions = lock(&self.sessions, &self.id)?;
            let spawned = spawn_guarded(
                profile.executable(),
                &arguments,
                &self.directory,
                environment,
                Vec::new(),
                &self.id,
            )?;
            let session = HostSession::spawn(
                spawned,
                self.id.clone(),
                limits,
                MAX_OUTPUT_BYTES as u64,
                None,
                None,
                None,
            );
            sessions.insert(self.id.clone(), Arc::clone(&session));
            self.session = Some(Arc::clone(&session));
            self.events = Some(session.take_events()?);
            Ok(())
        })
    }
    fn next_event(&mut self) -> ContainedFuture<'_, Option<Event>> {
        let events = self.events.as_mut().ok_or_else(|| failed(Stage::Stream, &self.id));
        Box::pin(async move { Ok(events?.recv().await) })
    }
    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move {
            drop(self.events.take());
            let report = match &self.session {
                Some(session) => session.finish().await?,
                None => host_teardown(self.id.clone(), true),
            };
            if report.sidecars_reaped && report.residue.is_empty() {
                lock(&self.sessions, &self.id)?.remove(&self.id);
            }
            Ok(report)
        })
    }
}

#[derive(Default)]
pub struct HostContainedWorkerBackend {
    sessions: Arc<StdMutex<HashMap<SessionId, Arc<HostSession>>>>,
}

impl ContainedWorkerBackend for HostContainedWorkerBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        if task.input().is_some() {
            return Err(environment_refused().into());
        }
        Ok(())
    }
    fn session_id(&self) -> Result<SessionId> {
        SessionId::try_from(AgentRunId::generate()?.to_hex())
    }
    fn start(
        &self,
        id: SessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        let session = HostContainedSession {
            id,
            directory: launch.worktree().to_path_buf(),
            sessions: Arc::clone(&self.sessions),
            session: None,
            events: None,
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
    }
    fn stop_start(&self, id: SessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move { Ok(host_teardown(id, true)) })
    }
    fn force_stop(&self, id: &SessionId) -> Result<()> {
        if let Some(session) = lock(&self.sessions, id)?.get(id) {
            session.cancel();
        }
        Ok(())
    }
}

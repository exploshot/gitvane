use crate::AccountLease;
use crate::isolation_label;
use crate::microvm::session::McpHostChannel;
use crate::model_lanes::LaneLaunch;
use crate::process::{
    ProcessExitRecorder, ProcessIdentity, ProcessIdentityRecorder, process_identity_stopped,
    start_owned_process_raw_recorded,
};
use crate::session_event_sequence::is_valid_next_session_event;
use crate::{
    LeaseService, OwnedProcess, PublicationPermit, RawOutputReceiver, RawOutputUpdate,
    RepositoryLeaseFence, RepositoryLeasePermit, WorkerProcessLaunch, WorkerProcessLimits,
    WorkerTiming, WorktreeHandle,
};
use git_engine::{
    AgentWorktreeIdentity, agent_worktree_path, create_agent_worktree, identify_agent_worktree,
    inspect_agent_worktree, refuse_filtered_agent_worktree, remove_clean_agent_worktree,
    repository_identity,
};
use shared_errors::{
    AgentRunError, AgentToolingRejection, Error, InvalidRequestSite, LeaseError, MicroVmRefusal,
    MicroVmStage, Result, WorkerError, WorkerProcessWaitError,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunStep, IsolationClass, RunAttempt, RunFailure,
    RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition,
};
use shared_types::agent_tooling::{CliSessionId, McpServerActivation, RunToolGrant};
use shared_types::microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestExit, MicroVmSessionId, SessionEvent,
    TeardownReport, TeardownResidue,
};
use shared_types::remote_workers::WorkerOutcome;
use shared_types::remote_workers::{WorkerStream, WorkerTaskInput};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex as StdMutex};
use store::{AGENT_RUN_PAGE_LIMIT, AgentArtifactWriteInput, AgentRunRecord, SqlStore};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

pub type AgentRunFuture<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerControlFrame {
    OutputTruncated { dropped_bytes: u64 },
    OutputFrameLimitExceeded,
    EgressDenied { host: EgressHost, reason: EgressDenyReason },
    EgressAllowed { host: EgressHost, status: u16, elapsed_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerOutputFrame {
    Stdout(EventBytes),
    Stderr(EventBytes),
    Control(RunnerControlFrame),
    Terminal(RunnerLiveness),
}

pub struct RunnerOutputStream {
    source: RunnerOutputSource,
    run_id: AgentRunId,
    last_sequence: u64,
    finished: bool,
    #[cfg(feature = "test-support")]
    after_empty_poll: Option<Box<dyn FnOnce() + Send>>,
}

enum RunnerOutputSource {
    Direct(RawOutputReceiver),
    MicroVm(mpsc::Receiver<SessionEvent>, watch::Receiver<RunnerLiveness>),
}

impl RunnerOutputStream {
    pub async fn recv(&mut self) -> Result<Option<RunnerOutputFrame>> {
        if self.finished {
            return Ok(None);
        }
        let frame = match &mut self.source {
            RunnerOutputSource::Direct(output) => {
                let update = output.recv().await.ok_or_else(|| runner_lost(self.run_id))?;
                match update {
                    RawOutputUpdate::Chunk { stream, bytes } => match stream {
                        WorkerStream::Stdout => RunnerOutputFrame::Stdout(bytes),
                        WorkerStream::Stderr => RunnerOutputFrame::Stderr(bytes),
                    },
                    RawOutputUpdate::Truncated { dropped_bytes } => {
                        RunnerOutputFrame::Control(RunnerControlFrame::OutputTruncated {
                            dropped_bytes,
                        })
                    }
                    RawOutputUpdate::Finished { outcome } => {
                        let status = match outcome {
                            WorkerOutcome::Fenced {} => RunnerLiveness::Fenced,
                            outcome => RunnerLiveness::Exited(RunnerExitEvidence::Process(outcome)),
                        };
                        RunnerOutputFrame::Terminal(status)
                    }
                }
            }
            RunnerOutputSource::MicroVm(events, status) => loop {
                match events.try_recv() {
                    Ok(event) => break map_vm_output(event, &mut self.last_sequence)?,
                    Err(mpsc::error::TryRecvError::Disconnected) => {}
                    Err(mpsc::error::TryRecvError::Empty) => {
                        #[cfg(feature = "test-support")]
                        if let Some(after_empty_poll) = self.after_empty_poll.take() {
                            after_empty_poll();
                        }
                    }
                }
                let liveness =
                    observed_liveness(IsolationClass::MicroVm, status.borrow_and_update().clone());
                match events.try_recv() {
                    Ok(event) => break map_vm_output(event, &mut self.last_sequence)?,
                    Err(mpsc::error::TryRecvError::Empty) => {}
                    Err(mpsc::error::TryRecvError::Disconnected) => {}
                }
                match liveness {
                    RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Refused {
                        reason,
                    })) => {
                        return Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, reason });
                    }
                    RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                        GuestExit::SubscriptionRefreshFailed,
                    )) => {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::SubscriptionRefreshFailed,
                        });
                    }
                    RunnerLiveness::Exited(exit) => {
                        break RunnerOutputFrame::Terminal(RunnerLiveness::Exited(exit));
                    }
                    RunnerLiveness::Fenced => {
                        break RunnerOutputFrame::Terminal(RunnerLiveness::Fenced);
                    }
                    RunnerLiveness::Unknown => return Err(runner_lost(self.run_id)),
                    RunnerLiveness::Alive => {}
                }
                if events.is_closed() {
                    return Err(runner_lost(self.run_id));
                }
                tokio::select! {
                    event = events.recv() => {
                        break map_vm_output(event.ok_or_else(|| runner_lost(self.run_id))?,
                            &mut self.last_sequence)?;
                    }
                    changed = status.changed() => {
                        changed.map_err(|_| runner_lost(self.run_id))?;
                    }
                }
            },
        };
        if matches!(frame, RunnerOutputFrame::Terminal(_)) {
            self.finished = true;
        }
        Ok(Some(frame))
    }

    #[cfg(feature = "test-support")]
    pub fn after_empty_poll_for_test(&mut self, callback: impl FnOnce() + Send + 'static) {
        self.after_empty_poll = Some(Box::new(callback));
    }
}

fn map_vm_output(event: SessionEvent, last_sequence: &mut u64) -> Result<RunnerOutputFrame> {
    if !is_valid_next_session_event(Some(*last_sequence), &event) {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        });
    }
    if matches!(event, SessionEvent::OutputTruncated { dropped_bytes: 0, .. }) {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        });
    }
    *last_sequence = event.sequence();
    Ok(match event {
        SessionEvent::Stdout { bytes, .. } => RunnerOutputFrame::Stdout(bytes),
        SessionEvent::Stderr { bytes, .. } => RunnerOutputFrame::Stderr(bytes),
        SessionEvent::OutputTruncated { dropped_bytes, .. } => {
            RunnerOutputFrame::Control(RunnerControlFrame::OutputTruncated { dropped_bytes })
        }
        SessionEvent::OutputFrameLimitExceeded { .. } => {
            RunnerOutputFrame::Control(RunnerControlFrame::OutputFrameLimitExceeded)
        }
        SessionEvent::EgressDenied { host, reason, .. } => {
            RunnerOutputFrame::Control(RunnerControlFrame::EgressDenied { host, reason })
        }
        SessionEvent::EgressAllowed { host, status, elapsed_ms, .. } => {
            RunnerOutputFrame::Control(RunnerControlFrame::EgressAllowed {
                host,
                status,
                elapsed_ms,
            })
        }
        SessionEvent::Exited { outcome, .. } => {
            if let GuestExit::Refused { reason } = outcome {
                return Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, reason });
            }
            if outcome == GuestExit::SubscriptionRefreshFailed {
                return Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed });
            }
            if outcome == GuestExit::Lost {
                return Err(Error::MicroVmRefused {
                    stage: MicroVmStage::Stream,
                    reason: MicroVmRefusal::GuestStreamClosed,
                });
            }
            RunnerOutputFrame::Terminal(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(
                outcome,
            )))
        }
    })
}

const INITIAL_ATTEMPT: u64 = 0;
const ATTEMPT_INCREMENT: u64 = 1;
const STEP_SEQUENCE_OFFSET: u64 = 1;
const UNASSIGNED_EVENT_SEQUENCE: u64 = 0;
const SUCCESS_EXIT_CODE: u8 = 0;
const FENCE_CHECKPOINT_QUEUE_CAPACITY: usize = 1;
const PROCESS_EXIT_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerLiveness {
    Alive,
    Exited(RunnerExitEvidence),
    Fenced,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerExitEvidence {
    Process(WorkerOutcome),
    MicroVm(GuestExit),
}

impl RunnerExitEvidence {
    pub fn run_failure(&self) -> RunFailure {
        match self {
            Self::MicroVm(GuestExit::Refused { reason: MicroVmRefusal::EgressSocketStalled }) => {
                RunFailure::EgressSocketStalled
            }
            Self::MicroVm(GuestExit::SubscriptionRefreshFailed) => {
                RunFailure::SubscriptionRefreshFailed
            }
            Self::MicroVm(GuestExit::Code { code }) => RunFailure::RunnerExitCode { code: *code },
            Self::MicroVm(GuestExit::Failed { stage }) => {
                RunFailure::RunnerStageFailed { stage: *stage }
            }
            Self::MicroVm(GuestExit::HostRejected { cause }) => {
                RunFailure::RunnerHostRejected { cause: cause.clone() }
            }
            Self::MicroVm(GuestExit::Signal { .. } | GuestExit::Refused { .. }) => {
                RunFailure::RunnerFailed
            }
            Self::MicroVm(GuestExit::Lost) | Self::Process(_) => RunFailure::RunnerLost,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunnerStopVerdict {
    Exited(RunnerExitEvidence),
    Fenced,
    NotConfirmed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunnerStopProof {
    run_id: AgentRunId,
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
}

impl RunnerStopProof {
    fn owned_process_exited(
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> Self {
        Self { run_id, attempt, fence }
    }

    pub(crate) fn process_identity_stopped(
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> Self {
        Self { run_id, attempt, fence }
    }

    #[cfg(feature = "test-support")]
    pub fn observed_exit_for_test(
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> Self {
        Self { run_id, attempt, fence }
    }

    pub fn confirms_fenced_attempt(
        self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        old_fence: RepositoryLeaseFence,
        new_fence: RepositoryLeaseFence,
    ) -> bool {
        self.matches_attempt(run_id, attempt, old_fence) && new_fence > old_fence
    }

    pub fn matches_attempt(
        self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> bool {
        self.run_id == run_id && self.attempt == attempt && self.fence == fence
    }

    pub(crate) fn run_id(self) -> AgentRunId {
        self.run_id
    }

    pub(crate) fn fence(self) -> RepositoryLeaseFence {
        self.fence
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerStopReport {
    run_id: AgentRunId,
    attempt: RunAttempt,
    verdict: RunnerStopVerdict,
    publication_settled: bool,
    teardown: Option<TeardownReport>,
    unconfirmed_residue: Vec<TeardownResidue>,
}

impl RunnerStopReport {
    #[cfg(feature = "test-support")]
    pub fn fenced_for_test(run_id: AgentRunId, attempt: RunAttempt) -> Self {
        Self {
            run_id,
            attempt,
            verdict: RunnerStopVerdict::Fenced,
            publication_settled: true,
            teardown: None,
            unconfirmed_residue: Vec::new(),
        }
    }

    pub fn confirmed(&self) -> bool {
        let termination =
            matches!(self.verdict, RunnerStopVerdict::Exited(_) | RunnerStopVerdict::Fenced);
        termination
            && self.unconfirmed_residue.is_empty()
            && self.teardown.as_ref().is_none_or(|teardown| {
                teardown.guest_stopped
                    && teardown.sidecars_reaped
                    && teardown.mounts_released
                    && teardown.overlay_removed
                    && teardown.residue.is_empty()
            })
    }

    pub fn verdict(&self) -> RunnerStopVerdict {
        self.verdict.clone()
    }

    pub fn residue(&self) -> &[TeardownResidue] {
        self.teardown
            .as_ref()
            .map_or(self.unconfirmed_residue.as_slice(), |teardown| teardown.residue.as_slice())
    }
}

pub struct RunHandle {
    run_id: AgentRunId,
    attempt: RunAttempt,
    runner: Arc<RunHandleKind>,
    status: watch::Receiver<RunnerLiveness>,
    publication: watch::Receiver<PublicationState>,
    checkpoint: Option<mpsc::Sender<oneshot::Sender<Result<()>>>>,
    stop_proven: Option<watch::Sender<bool>>,
    settled_stop: Mutex<Option<RunnerStopReport>>,
    direct_output: StdMutex<Option<RawOutputReceiver>>,
}

enum RunHandleKind {
    DirectProcess(Arc<OwnedProcess>, IsolationClass),
    MicroVmSession(Box<dyn MicroVmBackendHandle>),
}

pub trait MicroVmBackendHandle: Send + Sync {
    fn session_id(&self) -> MicroVmSessionId;
    fn isolation(&self) -> IsolationClass;
    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness>;
    fn probe_liveness(&self) -> AgentRunFuture<bool>;
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn recorded_exit(&self) -> Result<Option<GuestExit>> {
        Ok(None)
    }
    fn take_events(&self) -> Result<mpsc::Receiver<SessionEvent>>;
    fn cancel(&self);
    fn stop(&self) -> AgentRunFuture<TeardownReport>;
    fn open_host_mcp_channel(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<McpHostChannel> {
        let _ = (run_id, fence);
        Box::pin(async { Err(Error::AgentTooling { reason: AgentToolingRejection::Denied }) })
    }
    fn send_inbox_doorbell(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> AgentRunFuture<()> {
        let _ = (run_id, fence, revision);
        Box::pin(async { Err(Error::AgentTooling { reason: AgentToolingRejection::Denied }) })
    }
}

impl RunHandleKind {
    fn isolation(&self) -> IsolationClass {
        match self {
            Self::DirectProcess(_, isolation) => *isolation,
            Self::MicroVmSession(_) => IsolationClass::MicroVm,
        }
    }

    fn cancel(&self) {
        match self {
            Self::DirectProcess(process, _) => process.cancel(),
            Self::MicroVmSession(backend) => backend.cancel(),
        }
    }

    fn observed_liveness(&self, status: RunnerLiveness) -> RunnerLiveness {
        observed_liveness(self.isolation(), status)
    }
}

impl Drop for RunHandle {
    fn drop(&mut self) {
        self.runner.cancel();
    }
}

impl RunHandle {
    #[cfg(feature = "test-support")]
    pub fn cached_liveness_for_test(&self) -> RunnerLiveness {
        self.status.borrow().clone()
    }

    #[cfg(feature = "test-support")]
    pub fn fence_publication_after_stop_for_test(&mut self) {
        let (publication_sender, publication) = watch::channel(PublicationState::Active);
        let (stop_proven, mut stopped) = watch::channel(false);
        self.publication = publication;
        self.stop_proven = Some(stop_proven);
        tokio::spawn(async move {
            if stopped.changed().await.is_ok() && *stopped.borrow() {
                publication_sender.send_replace(PublicationState::Fenced);
            }
        });
    }
    pub fn run_id(&self) -> AgentRunId {
        self.run_id
    }

    pub fn open_host_mcp_channel(
        &self,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<McpHostChannel> {
        match self.runner.as_ref() {
            RunHandleKind::MicroVmSession(backend) => {
                backend.open_host_mcp_channel(self.run_id, fence)
            }
            RunHandleKind::DirectProcess(_, _) => Box::pin(async {
                Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })
            }),
        }
    }

    pub fn send_inbox_doorbell(
        &self,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> AgentRunFuture<()> {
        match self.runner.as_ref() {
            RunHandleKind::MicroVmSession(backend) => {
                backend.send_inbox_doorbell(self.run_id, fence, revision)
            }
            RunHandleKind::DirectProcess(_, _) => Box::pin(async {
                Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })
            }),
        }
    }

    pub fn micro_vm(
        run_id: AgentRunId,
        attempt: RunAttempt,
        backend: Box<dyn MicroVmBackendHandle>,
    ) -> Result<Self> {
        if backend.isolation() != IsolationClass::MicroVm {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: isolation_label(IsolationClass::MicroVm).to_owned(),
                micro_vm_refusal: None,
            }));
        }
        let status = backend.terminal_status();
        let (_publication_sender, publication) = watch::channel(PublicationState::Inactive);
        Ok(Self {
            run_id,
            attempt,
            runner: Arc::new(RunHandleKind::MicroVmSession(backend)),
            status,
            publication,
            checkpoint: None,
            stop_proven: None,
            settled_stop: Mutex::new(None),
            direct_output: StdMutex::new(None),
        })
    }

    pub fn isolation(&self) -> IsolationClass {
        self.runner.isolation()
    }

    pub fn take_output(&self) -> AgentRunFuture<RunnerOutputStream> {
        let source = match self.runner.as_ref() {
            RunHandleKind::DirectProcess(_, _) => {
                self.direct_output.lock().map_err(|_| runner_lost(self.run_id)).and_then(
                    |mut output| {
                        output.take().map(RunnerOutputSource::Direct).ok_or_else(|| {
                            run_error(AgentRunError::InvalidRequest {
                                site: InvalidRequestSite::DirectOutputUnavailable,
                            })
                        })
                    },
                )
            }
            RunHandleKind::MicroVmSession(backend) => backend
                .take_events()
                .map(|events| RunnerOutputSource::MicroVm(events, self.status.clone())),
        };
        let run_id = self.run_id;
        Box::pin(async move {
            Ok(RunnerOutputStream {
                source: source?,
                run_id,
                last_sequence: UNASSIGNED_EVENT_SEQUENCE,
                finished: false,
                #[cfg(feature = "test-support")]
                after_empty_poll: None,
            })
        })
    }

    pub fn take_micro_vm_events(&self) -> Result<mpsc::Receiver<SessionEvent>> {
        match self.runner.as_ref() {
            RunHandleKind::MicroVmSession(backend) => backend.take_events(),
            RunHandleKind::DirectProcess(_, _) => {
                Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(IsolationClass::MicroVm).to_owned(),
                    micro_vm_refusal: None,
                }))
            }
        }
    }

    pub fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        match self.runner.as_ref() {
            RunHandleKind::MicroVmSession(backend) => backend.console_tail(),
            RunHandleKind::DirectProcess(_, _) => Ok(None),
        }
    }

    pub fn inspect_micro_vm(&self) -> AgentRunFuture<RunnerLiveness> {
        let runner = Arc::clone(&self.runner);
        let status = self.status.clone();
        Box::pin(async move {
            let RunHandleKind::MicroVmSession(backend) = runner.as_ref() else {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(IsolationClass::MicroVm).to_owned(),
                    micro_vm_refusal: None,
                }));
            };
            let observed = settled_micro_vm_liveness(backend.as_ref(), &status)?;
            if observed != RunnerLiveness::Alive {
                return Ok(observed);
            }
            let live = backend.probe_liveness().await?;
            let observed = settled_micro_vm_liveness(backend.as_ref(), &status)?;
            if observed != RunnerLiveness::Alive {
                return Ok(observed);
            }
            if live { Ok(RunnerLiveness::Alive) } else { Ok(RunnerLiveness::Unknown) }
        })
    }

    pub fn stop_micro_vm(&self) -> AgentRunFuture<RunnerStopReport> {
        let run_id = self.run_id;
        let attempt = self.attempt;
        match self.runner.as_ref() {
            RunHandleKind::MicroVmSession(backend) => {
                let observed_before_stop = self.status.borrow().clone();
                let stop = backend.stop();
                let session_id = backend.session_id();
                let status = self.status.clone();
                Box::pin(async move {
                    let teardown = match stop.await {
                        Ok(teardown) => teardown,
                        Err(Error::MicroVmTeardown { residue, .. }) => {
                            return Ok(RunnerStopReport {
                                run_id,
                                attempt,
                                verdict: RunnerStopVerdict::NotConfirmed,
                                publication_settled: false,
                                teardown: None,
                                unconfirmed_residue: residue,
                            });
                        }
                        Err(error) => return Err(error),
                    };
                    if teardown.session_id != session_id {
                        return Err(Error::MicroVmFailed {
                            stage: MicroVmStage::Stop,
                            session_id,
                            cause: None,
                        });
                    }
                    let verdict = if teardown.guest_stopped
                        && teardown.sidecars_reaped
                        && teardown.mounts_released
                        && teardown.overlay_removed
                        && teardown.residue.is_empty()
                    {
                        let observed_after_stop = status.borrow().clone();
                        let observed = match observed_liveness(
                            IsolationClass::MicroVm,
                            observed_before_stop,
                        ) {
                            exited @ RunnerLiveness::Exited(_) => exited,
                            _ => observed_liveness(IsolationClass::MicroVm, observed_after_stop),
                        };
                        match observed {
                            RunnerLiveness::Exited(exit) => RunnerStopVerdict::Exited(exit),
                            RunnerLiveness::Alive
                            | RunnerLiveness::Fenced
                            | RunnerLiveness::Unknown => RunnerStopVerdict::Fenced,
                        }
                    } else {
                        RunnerStopVerdict::NotConfirmed
                    };
                    Ok(RunnerStopReport {
                        run_id,
                        attempt,
                        verdict,
                        publication_settled: false,
                        teardown: Some(teardown),
                        unconfirmed_residue: Vec::new(),
                    })
                })
            }
            RunHandleKind::DirectProcess(_, _) => Box::pin(async move {
                Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(IsolationClass::MicroVm).to_owned(),
                    micro_vm_refusal: None,
                }))
            }),
        }
    }

    pub fn terminal_waiter(&self) -> AgentRunFuture<()> {
        let mut status = self.status.clone();
        let run_id = self.run_id;
        let runner = Arc::clone(&self.runner);
        Box::pin(async move {
            loop {
                let current = status.borrow_and_update().clone();
                match runner.observed_liveness(current) {
                    RunnerLiveness::Exited(_) | RunnerLiveness::Fenced => return Ok(()),
                    RunnerLiveness::Unknown => return Err(stop_unconfirmed(run_id)),
                    RunnerLiveness::Alive => {
                        status.changed().await.map_err(|_| runner_lost(run_id))?
                    }
                }
            }
        })
    }

    fn stop_for_mismatch(&self) -> AgentRunFuture<RunnerStopReport> {
        match self.runner.as_ref() {
            RunHandleKind::DirectProcess(_, _) => stop_direct_process(self),
            RunHandleKind::MicroVmSession(_) => self.stop_micro_vm(),
        }
    }
}

fn settled_micro_vm_liveness(
    backend: &dyn MicroVmBackendHandle,
    status: &watch::Receiver<RunnerLiveness>,
) -> Result<RunnerLiveness> {
    let observed = observed_liveness(IsolationClass::MicroVm, status.borrow().clone());
    if observed != RunnerLiveness::Alive {
        return Ok(observed);
    }
    match backend.recorded_exit()? {
        Some(exit) => Ok(observed_liveness(
            IsolationClass::MicroVm,
            RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(exit)),
        )),
        None => Ok(observed),
    }
}

fn observed_liveness(isolation: IsolationClass, status: RunnerLiveness) -> RunnerLiveness {
    match (isolation, status) {
        (
            IsolationClass::MicroVm,
            RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Lost)),
        )
        | (IsolationClass::MicroVm, RunnerLiveness::Exited(RunnerExitEvidence::Process(_)))
        | (
            IsolationClass::DirectProcess | IsolationClass::OsSandbox,
            RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(_)),
        ) => RunnerLiveness::Unknown,
        (_, status) => status,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PublicationState {
    Inactive,
    Active,
    Fenced,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestLaunchProfile {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment_names: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct GuestRunLaunch {
    pub profile: GuestLaunchProfile,
    pub environment: Vec<(OsString, OsString)>,
    pub limits: WorkerProcessLimits,
}

pub enum RunLaunch {
    HostProcess(WorkerProcessLaunch),
    Guest(GuestRunLaunch),
}

impl RunLaunch {
    pub fn limits(&self) -> WorkerProcessLimits {
        match self {
            Self::HostProcess(launch) => launch.limits,
            Self::Guest(launch) => launch.limits,
        }
    }

    pub fn limits_mut(&mut self) -> &mut WorkerProcessLimits {
        match self {
            Self::HostProcess(launch) => &mut launch.limits,
            Self::Guest(launch) => &mut launch.limits,
        }
    }
}

pub struct RunContext {
    pub run_id: AgentRunId,
    pub attempt: RunAttempt,
    pub account_lease: Option<AccountLease>,
    pub egress_account_id: Option<shared_types::account_registry::AccountId>,
    pub worktree: AgentWorktreeIdentity,
    pub required_isolation: IsolationClass,
    pub lease_fence: RepositoryLeaseFence,
    pub launch_fence: Arc<dyn RunStartFence>,
    pub repository_path: String,
    pub worktree_handle: WorktreeHandle,
    pub owner: String,
    pub task: String,
    pub input: AgentRunInput,
    pub timing: WorkerTiming,
    pub launch: RunLaunch,
    pub lane_launch: Option<LaneLaunch>,
    pub guest_mcp: Option<GuestMcpAdmission>,
    pub environment: Option<AgentEnvironmentRun>,
    pub restored_environment_key: Option<store::SelectedAgentEnvironmentSnapshot>,
}

pub trait RunStartFence: Send + Sync {
    fn publish(&self, operation: &mut dyn FnMut() -> Result<()>) -> Result<()>;
}

pub struct AgentEnvironmentRun {
    pub snapshot_key: String,
    pub setup: Vec<AgentEnvironmentCommand>,
    pub setup_network: Vec<String>,
    pub agent_network: Vec<String>,
    pub toolchain_layers: Vec<String>,
    pub cli_layers: Vec<(String, String)>,
    pub prepared_key: Option<PreparedEnvironmentKey>,
    pub cache: Arc<store::AgentEnvironmentCache>,
    pub staged_inputs: Option<tempfile::TempDir>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedEnvironmentKey {
    pub architecture: shared_types::microvm::GuestArchitecture,
    pub base_image_digest: [u8; 32],
    pub mounted_layers: Vec<(String, [u8; 32])>,
}

impl PreparedEnvironmentKey {
    pub fn verify(
        &self,
        architecture: shared_types::microvm::GuestArchitecture,
        base_image_digest: [u8; 32],
        mounted_layers: &[(String, [u8; 32])],
    ) -> Result<()> {
        let mut expected = self.mounted_layers.clone();
        let mut actual = mounted_layers.to_vec();
        expected.sort();
        actual.sort();
        if self.architecture != architecture
            || self.base_image_digest != base_image_digest
            || expected != actual
        {
            return Err(run_error(AgentRunError::EnvironmentLayerUnavailable));
        }
        Ok(())
    }
}

impl AgentEnvironmentRun {
    pub fn ensure_setup_cache_capacity(&self, scratch_bytes: u64) -> Result<()> {
        let cache_bytes = self.cache.budget_bytes();
        if !self.setup.is_empty() && scratch_bytes > cache_bytes {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::ScratchCacheLimit {
                    requested_bytes: scratch_bytes,
                    cache_bytes,
                },
            });
        }
        Ok(())
    }

    pub fn scratch_snapshot_key(snapshot_key: &str, scratch_bytes: u64) -> String {
        use sha2::{Digest, Sha256};

        const SCRATCH_KEY_DOMAIN: &[u8] = b"gitvane-agent-environment-scratch-v1\0";
        let mut digest = Sha256::new();
        digest.update(SCRATCH_KEY_DOMAIN);
        digest.update(snapshot_key.as_bytes());
        digest.update(scratch_bytes.to_be_bytes());
        format!("{:x}", digest.finalize())
    }

    pub fn with_scratch_capacity(mut self, scratch_bytes: u64) -> Self {
        self.snapshot_key = Self::scratch_snapshot_key(&self.snapshot_key, scratch_bytes);
        self
    }

    pub fn staged_directory_name(&self) -> Result<&str> {
        const PREFIX: &str = ".gitvane-setup-";
        self.staged_inputs
            .as_ref()
            .and_then(|directory| directory.path().file_name())
            .and_then(|name| name.to_str())
            .filter(|name| name.starts_with(PREFIX))
            .ok_or_else(|| run_error(AgentRunError::EnvironmentConfigurationInvalid))
    }

    pub fn with_guest_artifacts(
        mut self,
        architecture: shared_types::microvm::GuestArchitecture,
        base_image_digest: [u8; 32],
        mounted_layers: &[(String, [u8; 32])],
    ) -> Result<Self> {
        use sha2::{Digest, Sha256};

        const KEY_DOMAIN: &[u8] = b"gitvane-agent-environment-guest-v1\0";
        const KEY_HEX_BYTES: usize = 64;
        if self.snapshot_key.len() != KEY_HEX_BYTES
            || !self.snapshot_key.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(run_error(AgentRunError::EnvironmentConfigurationInvalid));
        }
        for configured in &self.toolchain_layers {
            if !mounted_layers.iter().any(|(_, mounted)| {
                configured
                    == &format!(
                        "sha256:{}",
                        mounted.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
                    )
            }) {
                return Err(run_error(AgentRunError::EnvironmentLayerUnavailable));
            }
        }
        for (name, digest) in &self.cli_layers {
            if !mounted_layers.iter().any(|(mounted_name, mounted_digest)| {
                mounted_name == name
                    && digest
                        == &format!(
                            "sha256:{}",
                            mounted_digest
                                .iter()
                                .map(|byte| format!("{byte:02x}"))
                                .collect::<String>()
                        )
            }) {
                return Err(run_error(AgentRunError::EnvironmentLayerUnavailable));
            }
        }
        let mut digest = Sha256::new();
        digest.update(KEY_DOMAIN);
        digest.update(self.snapshot_key.as_bytes());
        digest.update(match architecture {
            shared_types::microvm::GuestArchitecture::Aarch64 => b"aarch64".as_slice(),
            shared_types::microvm::GuestArchitecture::X86_64 => b"x86_64".as_slice(),
        });
        digest.update(base_image_digest);
        let mut layers = mounted_layers.to_vec();
        layers.sort_by(|left, right| left.0.cmp(&right.0));
        for (name, mounted) in layers {
            digest.update((name.len() as u64).to_be_bytes());
            digest.update(name.as_bytes());
            digest.update(mounted);
        }
        self.snapshot_key = format!("{:x}", digest.finalize());
        Ok(self)
    }

    pub fn setup_required(
        &self,
        restored: Option<&store::SelectedAgentEnvironmentSnapshot>,
    ) -> Result<bool> {
        let Some(restored) = restored else {
            return Ok(true);
        };
        if restored.key() != self.snapshot_key.as_str() {
            return Ok(true);
        }
        Ok(!self.cache.selected_snapshot_available(restored)?)
    }
}

pub struct AgentEnvironmentCommand {
    pub executable: String,
    pub args: Vec<String>,
}

pub struct GuestMcpAdmission {
    pub effective: EffectiveConfiguration,
    pub activations: Vec<McpServerActivation>,
    pub grant: RunToolGrant,
}

pub trait AgentRunner: Send + Sync {
    fn isolation(&self) -> IsolationClass;
    fn supports_isolation(&self, isolation: IsolationClass) -> bool {
        self.isolation() == isolation
    }
    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle>;
    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness>;
    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport>;
    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>>;

    fn complete_recovery(&self, _proof: RunnerStopProof) -> AgentRunFuture<()> {
        Box::pin(async { Ok(()) })
    }
}

pub struct DirectProcessRunner {
    leases: Arc<LeaseService>,
    store: Arc<SqlStore>,
    isolation: IsolationClass,
    #[cfg(feature = "test-support")]
    fail_start_after_exit: bool,
    #[cfg(feature = "test-support")]
    fail_identity_recording: bool,
    #[cfg(feature = "test-support")]
    fail_first_exit_recording: bool,
}

impl DirectProcessRunner {
    pub fn new(leases: Arc<LeaseService>, store: Arc<SqlStore>) -> Self {
        Self {
            leases,
            store,
            isolation: IsolationClass::DirectProcess,
            #[cfg(feature = "test-support")]
            fail_start_after_exit: false,
            #[cfg(feature = "test-support")]
            fail_identity_recording: false,
            #[cfg(feature = "test-support")]
            fail_first_exit_recording: false,
        }
    }

    pub fn os_sandbox(leases: Arc<LeaseService>, store: Arc<SqlStore>) -> Result<Self> {
        if !crate::os_sandbox::available() {
            return Err(crate::os_sandbox::unavailable());
        }
        let mut runner = Self::new(leases, store);
        runner.isolation = IsolationClass::OsSandbox;
        Ok(runner)
    }

    #[cfg(feature = "test-support")]
    pub fn fail_start_after_exit_for_test(mut self) -> Self {
        self.fail_start_after_exit = true;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn fail_identity_recording_for_test(mut self) -> Self {
        self.fail_identity_recording = true;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn fail_first_exit_recording_for_test(mut self) -> Self {
        self.fail_first_exit_recording = true;
        self
    }

    #[cfg(feature = "test-support")]
    pub async fn observe_wait_for_test(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
        result: std::result::Result<WorkerOutcome, WorkerProcessWaitError<WorkerOutcome>>,
    ) -> RunnerLiveness {
        observe_direct_process_wait(self.store.as_ref(), run_id, attempt, fence, result).await
    }
}

async fn observe_direct_process_wait(
    store: &SqlStore,
    run_id: AgentRunId,
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
    result: std::result::Result<WorkerOutcome, WorkerProcessWaitError<WorkerOutcome>>,
) -> RunnerLiveness {
    let settled = match result {
        Ok(WorkerOutcome::Fenced {}) => RunnerLiveness::Fenced,
        Ok(outcome) => RunnerLiveness::Exited(RunnerExitEvidence::Process(outcome)),
        Err(WorkerProcessWaitError { outcome: Some(outcome), .. }) => {
            match direct_process_stopped(store, run_id, attempt, fence).await {
                Ok(true) => match outcome {
                    WorkerOutcome::Fenced {} => RunnerLiveness::Fenced,
                    outcome => RunnerLiveness::Exited(RunnerExitEvidence::Process(outcome)),
                },
                Ok(false) => RunnerLiveness::Unknown,
                Err(error) => {
                    eprintln!("agent run process stop proof unavailable: {error}");
                    RunnerLiveness::Unknown
                }
            }
        }
        Err(_) => RunnerLiveness::Unknown,
    };
    if matches!(settled, RunnerLiveness::Exited(_) | RunnerLiveness::Fenced)
        && let Err(error) = store.record_agent_run_process_exit(run_id, attempt, fence.get()).await
    {
        eprintln!("agent run exit proof unavailable: {error}");
    }
    settled
}

async fn direct_process_stopped(
    store: &SqlStore,
    run_id: AgentRunId,
    attempt: RunAttempt,
    fence: RepositoryLeaseFence,
) -> Result<bool> {
    let recorded = store.get_agent_run_process_identity(run_id, attempt, fence.get()).await?;
    let Some(recorded) = recorded else {
        return Ok(false);
    };
    let Some(identity_json) = recorded.identity_json else {
        return Ok(false);
    };
    let identity: ProcessIdentity =
        serde_json::from_str(&identity_json).map_err(|_| stop_unconfirmed(run_id))?;
    tokio::task::spawn_blocking(move || process_identity_stopped(&identity))
        .await
        .map_err(|_| stop_unconfirmed(run_id))?
        .map_err(|_| stop_unconfirmed(run_id))
}

impl AgentRunner for DirectProcessRunner {
    fn isolation(&self) -> IsolationClass {
        self.isolation
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let leases = Arc::clone(&self.leases);
        let store = Arc::clone(&self.store);
        let isolation = self.isolation;
        #[cfg(feature = "test-support")]
        let fail_start_after_exit = self.fail_start_after_exit;
        #[cfg(feature = "test-support")]
        let fail_identity_recording = self.fail_identity_recording;
        #[cfg(feature = "test-support")]
        let fail_first_exit_recording = self.fail_first_exit_recording;
        #[cfg(not(feature = "test-support"))]
        let fail_first_exit_recording = false;
        Box::pin(async move {
            let runtime =
                tokio::runtime::Handle::try_current().map_err(|_| runner_lost(context.run_id))?;
            context.input.validate()?;
            if context.required_isolation != isolation {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(context.required_isolation).to_owned(),
                    micro_vm_refusal: None,
                }));
            }
            if context.guest_mcp.is_some() {
                return Err(Error::AgentTooling {
                    reason: AgentToolingRejection::ServerActivationRejected,
                });
            }
            if context.environment.is_some() {
                return Err(run_error(AgentRunError::EnvironmentNetworkUnavailable));
            }
            if context.lane_launch.is_some() {
                return Err(Error::AgentTooling {
                    reason: AgentToolingRejection::ModelUnavailable,
                });
            }
            let run_id = context.run_id;
            let attempt = context.attempt;
            let fence = context.lease_fence;
            let RunLaunch::HostProcess(mut launch) = context.launch else {
                return Err(Error::invalid_agent_run(InvalidRequestSite::LaunchContextMismatch));
            };
            if isolation == IsolationClass::OsSandbox {
                let worktree = context.worktree.canonical_path.clone();
                tokio::task::spawn_blocking({
                    let worktree = worktree.clone();
                    move || crate::os_sandbox::probe(&worktree)
                })
                .await
                .map_err(|_| crate::os_sandbox::unavailable())??;
                let denied_paths = crate::os_sandbox::profile_lock_sidecars(store.database_path());
                launch.profile = Arc::new(
                    launch.profile.as_ref().clone().with_os_sandbox(worktree, denied_paths),
                );
            }
            let input = serde_json::to_string(&context.input).map_err(|_| {
                run_error(AgentRunError::InvalidRequest {
                    site: InvalidRequestSite::WorkerInputSerialization,
                })
            })?;
            launch.input = Some(WorkerTaskInput::try_from(input)?);
            let recording_store = Arc::clone(&store);
            let recording_runtime = runtime.clone();
            let recorder: ProcessIdentityRecorder = Arc::new(move |identity| {
                #[cfg(feature = "test-support")]
                if fail_identity_recording {
                    return Err(WorkerError::Operation(run_error(AgentRunError::Persistence)));
                }
                let identity_json = serde_json::to_string(&identity)
                    .map_err(|_| WorkerError::Operation(runner_lost(run_id)))?;
                recording_runtime
                    .block_on(recording_store.record_agent_run_process_identity(
                        run_id,
                        attempt,
                        fence.get(),
                        identity_json,
                    ))
                    .map_err(WorkerError::Operation)
            });
            let exit_store = Arc::clone(&store);
            let exit_runtime = runtime;
            let exit_recorder: ProcessExitRecorder = Arc::new(move || {
                let initial_write = if fail_first_exit_recording {
                    Err(run_error(AgentRunError::Persistence))
                } else {
                    exit_runtime.block_on(exit_store.record_agent_run_process_exit(
                        run_id,
                        attempt,
                        fence.get(),
                    ))
                };
                match initial_write {
                    Ok(()) => Ok(()),
                    Err(error @ Error::AgentRun { reason: AgentRunError::Persistence }) => {
                        let retry_store = Arc::clone(&exit_store);
                        exit_runtime.spawn(async move {
                            loop {
                                tokio::time::sleep(PROCESS_EXIT_RETRY_INTERVAL).await;
                                match retry_store
                                    .record_agent_run_process_exit(run_id, attempt, fence.get())
                                    .await
                                {
                                    Ok(()) => break,
                                    Err(Error::AgentRun { reason: AgentRunError::Persistence }) => {
                                    }
                                    Err(error) => {
                                        eprintln!(
                                            "agent run process exit proof unavailable: {error}"
                                        );
                                        break;
                                    }
                                }
                            }
                        });
                        Err(WorkerError::Operation(error))
                    }
                    Err(error) => Err(WorkerError::Operation(error)),
                }
            });
            let (process, output) = tokio::task::spawn_blocking(move || {
                start_owned_process_raw_recorded(
                    leases,
                    context.worktree_handle,
                    &context.owner,
                    &context.task,
                    context.timing,
                    launch,
                    crate::process::ProcessRecorders {
                        identity: Some(recorder),
                        exit: Some(exit_recorder),
                    },
                )
            })
            .await
            .map_err(|_| runner_lost(run_id))?
            .map_err(|error| match error {
                WorkerError::Lease(LeaseError::OccupiedByAgent { owner, task_id, .. })
                | WorkerError::Lease(LeaseError::RepositoryLeaseOccupied {
                    owner, task_id, ..
                }) => run_error(AgentRunError::LeaseOccupied { owner, task_id }),
                WorkerError::Lease(LeaseError::Capacity) => run_error(AgentRunError::Capacity),
                WorkerError::Lease(
                    LeaseError::Fenced | LeaseError::RepositoryLeaseFenced { .. },
                ) => run_error(AgentRunError::LeaseFenced {
                    run_id: run_id.to_hex(),
                    attempt: attempt.value(),
                }),
                WorkerError::Operation(
                    error @ Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } },
                ) => error,
                WorkerError::Spawn(_) if isolation == IsolationClass::OsSandbox => {
                    crate::os_sandbox::unavailable()
                }
                _ => runner_lost(run_id),
            })?;
            let process = Arc::new(process);
            #[cfg(feature = "test-support")]
            let mut output = output;
            #[cfg(feature = "test-support")]
            if fail_start_after_exit {
                loop {
                    match output.recv().await {
                        Some(RawOutputUpdate::Finished { .. }) => break,
                        Some(_) => {}
                        None => return Err(stop_unconfirmed(run_id)),
                    }
                }
                process.fail_readiness_for_test();
            }
            if process.wait_started().await.is_err() {
                process.cancel();
                return match process.wait().await {
                    Ok(_) => {
                        store.record_agent_run_process_exit(run_id, attempt, fence.get()).await?;
                        Err(runner_lost(run_id))
                    }
                    Err(_) if process.confirmed_failed_launch_stop() => Err(runner_lost(run_id)),
                    Err(_) => Err(stop_unconfirmed(run_id)),
                };
            }
            let (status, receiver) = watch::channel(RunnerLiveness::Alive);
            let (_publication_sender, publication) = watch::channel(PublicationState::Inactive);
            let monitored = Arc::clone(&process);
            tokio::spawn(async move {
                let settled = observe_direct_process_wait(
                    store.as_ref(),
                    run_id,
                    attempt,
                    fence,
                    monitored.wait().await,
                )
                .await;
                status.send_replace(settled);
            });
            Ok(RunHandle {
                run_id,
                attempt,
                runner: Arc::new(RunHandleKind::DirectProcess(process, isolation)),
                status: receiver,
                publication,
                checkpoint: None,
                stop_proven: None,
                settled_stop: Mutex::new(None),
                direct_output: StdMutex::new(Some(output)),
            })
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        let result = if handle.isolation() == self.isolation() {
            Ok(handle.status.borrow().clone())
        } else {
            Err(run_error(AgentRunError::IsolationUnavailable {
                required: isolation_label(self.isolation()).to_owned(),
                micro_vm_refusal: None,
            }))
        };
        Box::pin(async move { result })
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        if handle.isolation() != self.isolation() {
            let isolation = self.isolation();
            return Box::pin(async move {
                Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(isolation).to_owned(),
                    micro_vm_refusal: None,
                }))
            });
        }
        stop_direct_process(handle)
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            let recorded =
                store.get_agent_run_process_identity(run_id, attempt, fence.get()).await?;
            let Some(recorded) = recorded else {
                return Ok(None);
            };
            if recorded.observed_exit {
                return Ok(Some(RunnerStopProof::owned_process_exited(run_id, attempt, fence)));
            }
            let Some(identity_json) = recorded.identity_json else {
                return Ok(None);
            };
            let identity: ProcessIdentity =
                serde_json::from_str(&identity_json).map_err(|_| stop_unconfirmed(run_id))?;
            let stopped = tokio::task::spawn_blocking(move || process_identity_stopped(&identity))
                .await
                .map_err(|_| stop_unconfirmed(run_id))?
                .map_err(|_| stop_unconfirmed(run_id))?;
            Ok(stopped.then(|| RunnerStopProof::owned_process_exited(run_id, attempt, fence)))
        })
    }

    fn complete_recovery(&self, proof: RunnerStopProof) -> AgentRunFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            store
                .clear_agent_run_process_identity(proof.run_id, proof.attempt, proof.fence.get())
                .await
        })
    }
}

fn stop_direct_process(handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
    let process = match handle.runner.as_ref() {
        RunHandleKind::DirectProcess(process, _) => Arc::clone(process),
        RunHandleKind::MicroVmSession(_) => {
            return Box::pin(async {
                Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(IsolationClass::DirectProcess).to_owned(),
                    micro_vm_refusal: None,
                }))
            });
        }
    };
    let mut status = handle.status.clone();
    let run_id = handle.run_id;
    let attempt = handle.attempt;
    Box::pin(async move {
        process.cancel();
        while *status.borrow_and_update() == RunnerLiveness::Alive {
            if status.changed().await.is_err() {
                return Ok(RunnerStopReport {
                    run_id,
                    attempt,
                    verdict: RunnerStopVerdict::Unknown,
                    publication_settled: false,
                    teardown: None,
                    unconfirmed_residue: Vec::new(),
                });
            }
        }
        let verdict = match status.borrow().clone() {
            RunnerLiveness::Exited(outcome) => RunnerStopVerdict::Exited(outcome),
            RunnerLiveness::Fenced => RunnerStopVerdict::Fenced,
            RunnerLiveness::Alive | RunnerLiveness::Unknown => RunnerStopVerdict::Unknown,
        };
        Ok(RunnerStopReport {
            run_id,
            attempt,
            verdict,
            publication_settled: false,
            teardown: None,
            unconfirmed_residue: Vec::new(),
        })
    })
}

#[derive(Debug, Clone)]
pub enum RunTransition {
    Prepare {
        lease_id: String,
        fence: RepositoryLeaseFence,
        owner_instance_id: String,
    },
    WorktreeCreated(AgentWorktreeIdentity),
    WorktreeRecovered {
        identity: AgentWorktreeIdentity,
        lease_id: String,
        fence: RepositoryLeaseFence,
        owner_instance_id: String,
    },
    Started(IsolationClass),
    EgressDenied,
    PauseRequested,
    Paused,
    ResumeQueued,
    CancelRequested,
    Cancelled,
    Completed,
    Idle {
        session_id: CliSessionId,
    },
    Failed(RunFailure),
    ParentFlowEnded,
    RecoveryBlocked(RunFailure),
    Requeued,
    RetryAfterLimit {
        session_id: Option<CliSessionId>,
    },
    WaitForAccount {
        reset_at_ms: i64,
        session_id: CliSessionId,
    },
    CooldownElapsed,
    Cleanup(WorktreeDisposition),
}

impl RunTransition {
    pub fn unconfirmed_stop(run: &AgentRun) -> Self {
        match Self::confirmed_cancellation(run) {
            Self::Failed(failure) => Self::RecoveryBlocked(failure),
            _ => Self::RecoveryBlocked(RunFailure::StopUnconfirmed),
        }
    }

    pub fn confirmed_cancellation(run: &AgentRun) -> Self {
        match run.failure.as_ref() {
            Some(
                failure @ (RunFailure::RunnerLost
                | RunFailure::RunnerStageFailed { .. }
                | RunFailure::RunnerHostRejected { .. }
                | RunFailure::RunnerExitCode { .. }
                | RunFailure::RunnerFailed
                | RunFailure::EgressSocketStalled),
            ) => Self::Failed(failure.clone()),
            _ => Self::Cancelled,
        }
    }
}

pub const MAX_LIMIT_ATTEMPTS: u64 = 3;

pub fn apply_run_transition(
    current: &AgentRunRecord,
    transition: &RunTransition,
    now_ms: i64,
) -> Result<(AgentRunRecord, AgentRunStep)> {
    use RunState::*;
    let from = current.run.state;
    let (to, kind) = match (from, transition) {
        (Queued, RunTransition::Prepare { .. }) => (Preparing, RunStepKind::Admission),
        (Preparing, RunTransition::WorktreeCreated(_)) => (Preparing, RunStepKind::WorktreeCreate),
        (Preparing, RunTransition::WorktreeRecovered { .. }) => {
            (Preparing, RunStepKind::WorktreeCreate)
        }
        (RecoveryBlocked, RunTransition::WorktreeRecovered { .. }) => {
            (Preparing, RunStepKind::WorktreeCreate)
        }
        (Preparing, RunTransition::Started(_)) => (Running, RunStepKind::RunnerStart),
        (Running, RunTransition::EgressDenied) => (Running, RunStepKind::EgressDenied),
        (Running, RunTransition::PauseRequested) => (Pausing, RunStepKind::Pause),
        (Pausing, RunTransition::Paused) => (Paused, RunStepKind::Stop),
        (Paused | Idle, RunTransition::ResumeQueued) => (Queued, RunStepKind::Reconcile),
        (
            Queued | Preparing | Running | Idle | Paused | RecoveryBlocked | WaitingForAccount,
            RunTransition::CancelRequested,
        ) => (Cancelling, RunStepKind::Stop),
        (Cancelling, RunTransition::Cancelled) => (Cancelled, RunStepKind::Stop),
        (Queued, RunTransition::Cancelled) => (Cancelled, RunStepKind::Stop),
        (Running, RunTransition::Completed) => (Completed, RunStepKind::GuestExit),
        (Running, RunTransition::Idle { .. }) => (Idle, RunStepKind::GuestExit),
        (Idle, RunTransition::ParentFlowEnded) => (Failed, RunStepKind::Reconcile),
        (
            Running,
            RunTransition::Failed(
                RunFailure::RunnerExitCode { .. } | RunFailure::AgentCliExited { .. },
            ),
        ) => (Failed, RunStepKind::GuestExit),
        (Running, RunTransition::RecoveryBlocked(RunFailure::AgentCliExited { .. })) => {
            (RecoveryBlocked, RunStepKind::GuestExit)
        }
        (
            Queued | Preparing | Running | Idle | Pausing | Paused | Cancelling | RecoveryBlocked
            | WaitingForAccount,
            RunTransition::Failed(_),
        ) => (Failed, RunStepKind::Reconcile),
        (
            Queued | Preparing | Running | Idle | Pausing | Paused | Cancelling,
            RunTransition::RecoveryBlocked(_),
        ) => (RecoveryBlocked, RunStepKind::Reconcile),
        (RecoveryBlocked, RunTransition::RecoveryBlocked(_)) => {
            (RecoveryBlocked, RunStepKind::Reconcile)
        }
        (Queued | RecoveryBlocked, RunTransition::Requeued) => (Queued, RunStepKind::Reconcile),
        (Running, RunTransition::RetryAfterLimit { .. }) => (Queued, RunStepKind::Reconcile),
        (Running, RunTransition::WaitForAccount { .. }) => {
            (WaitingForAccount, RunStepKind::Reconcile)
        }
        (WaitingForAccount, RunTransition::CooldownElapsed) => (Queued, RunStepKind::Reconcile),
        (Completed | Failed | Cancelled, RunTransition::Cleanup(_)) => {
            (from, RunStepKind::WorktreeCleanup)
        }
        _ => return Err(invalid_transition(from, transition)),
    };
    if now_ms < current.run.updated_at_ms {
        return Err(run_error(AgentRunError::InvalidRequest {
            site: InvalidRequestSite::TransitionClockRegressed,
        }));
    }
    let mut next = current.clone();
    next.run.state = to;
    next.run.revision = current.run.revision.checked_add(1).ok_or_else(persistence)?;
    next.run.updated_at_ms = now_ms;
    match transition {
        RunTransition::Prepare { lease_id, fence, owner_instance_id } => {
            if lease_id.is_empty() || owner_instance_id.is_empty() {
                return Err(run_error(AgentRunError::InvalidRequest {
                    site: InvalidRequestSite::LeaseIdentityEmpty,
                }));
            }
            if next.run.attempt.value() == INITIAL_ATTEMPT {
                next.run.attempt = increment_attempt(next.run.attempt)?;
            }
            next.lease_id = Some(lease_id.clone());
            next.lease_fence = Some(fence.get());
            next.owner_instance_id = Some(owner_instance_id.clone());
        }
        RunTransition::WorktreeCreated(identity)
        | RunTransition::WorktreeRecovered { identity, .. } => {
            if identity.repository_id != next.run.repository_id || next.run.worktree_id.is_some() {
                return Err(run_error(AgentRunError::WorktreeChanged {
                    run_id: next.run.run_id.to_hex(),
                }));
            }
            next.run.worktree_id = Some(identity.worktree_id);
            next.run.worktree_path =
                Some(identity.canonical_path.to_str().ok_or_else(persistence)?.to_owned());
            next.worktree_admin_identity = Some(identity.admin_identity.clone());
            next.run.disposition = WorktreeDisposition::Active;
            if let RunTransition::WorktreeRecovered { lease_id, fence, owner_instance_id, .. } =
                transition
            {
                if lease_id.is_empty() || owner_instance_id.is_empty() {
                    return Err(run_error(AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::LeaseIdentityEmpty,
                    }));
                }
                if current.lease_fence.is_some_and(|previous| fence.get() <= previous) {
                    return Err(fenced(&current.run));
                }
                next.lease_id = Some(lease_id.clone());
                next.lease_fence = Some(fence.get());
                next.owner_instance_id = Some(owner_instance_id.clone());
                next.run.failure = None;
            }
        }
        RunTransition::Started(isolation) => {
            if *isolation != next.run.required_isolation || next.run.worktree_id.is_none() {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: isolation_label(next.run.required_isolation).to_owned(),
                    micro_vm_refusal: None,
                }));
            }
            next.run.actual_isolation = Some(*isolation);
        }
        RunTransition::ResumeQueued => {
            next.run.attempt = increment_attempt(next.run.attempt)?;
            next.lease_id = None;
            next.lease_fence = None;
            next.owner_instance_id = None;
            next.run.actual_isolation = None;
            next.run.failure = None;
        }
        RunTransition::Requeued => {
            if from == RecoveryBlocked {
                next.run.attempt = increment_attempt(next.run.attempt)?;
            }
            next.lease_id = None;
            next.lease_fence = None;
            next.owner_instance_id = None;
            next.run.failure = None;
            if next.run.worktree_id.is_some() {
                next.run.disposition = WorktreeDisposition::Active;
            }
        }
        RunTransition::RetryAfterLimit { session_id } => {
            if next.run.attempt.value() >= MAX_LIMIT_ATTEMPTS {
                return Err(run_error(AgentRunError::LimitAttemptsExhausted {
                    run_id: next.run.run_id.to_hex(),
                    attempts: next.run.attempt.value(),
                }));
            }
            next.run.attempt = increment_attempt(next.run.attempt)?;
            next.resume_session_id = session_id.clone();
            next.run.actual_isolation = None;
            next.lease_id = None;
            next.lease_fence = None;
            next.owner_instance_id = None;
            next.run.failure = None;
        }
        RunTransition::WaitForAccount { reset_at_ms, session_id } => {
            if *reset_at_ms <= 0 {
                return Err(run_error(AgentRunError::InvalidRequest {
                    site: InvalidRequestSite::WaitResetNotPositive,
                }));
            }
            next.run.waiting_reset_at_ms = Some(*reset_at_ms);
            next.resume_session_id = Some(session_id.clone());
            next.run.actual_isolation = None;
            next.lease_id = None;
            next.lease_fence = None;
            next.owner_instance_id = None;
            next.run.failure = None;
        }
        RunTransition::Idle { session_id } => {
            next.resume_session_id = Some(session_id.clone());
            next.run.actual_isolation = None;
            next.owner_instance_id = None;
            next.run.failure = None;
        }
        RunTransition::CooldownElapsed => {
            if current.run.waiting_reset_at_ms.is_none_or(|reset| reset > now_ms) {
                return Err(run_error(AgentRunError::InvalidRequest {
                    site: InvalidRequestSite::CooldownNotElapsed,
                }));
            }
            next.run.waiting_reset_at_ms = None;
            next.run.attempt = increment_attempt(next.run.attempt)?;
            next.run.actual_isolation = None;
            next.run.failure = None;
        }
        RunTransition::CancelRequested => {
            next.run.waiting_reset_at_ms = None;
            next.resume_session_id = None;
        }
        RunTransition::Paused | RunTransition::Cancelled | RunTransition::Completed => {
            next.run.failure = None;
            if matches!(
                transition,
                RunTransition::Paused | RunTransition::Cancelled | RunTransition::Completed
            ) {
                next.resume_session_id = None;
            }
        }
        RunTransition::ParentFlowEnded => {
            if current.run.kind != RunKind::LocalTask || current.owner_instance_id.is_some() {
                return Err(invalid_transition(from, transition));
            }
            next.run.failure = Some(RunFailure::ParentFlowEnded);
            next.resume_session_id = None;
            if next.run.worktree_id.is_some() {
                next.run.disposition = WorktreeDisposition::RetainedUnknown;
            }
        }
        RunTransition::Failed(reason) | RunTransition::RecoveryBlocked(reason) => {
            if !matches!(next.run.failure, Some(RunFailure::RunnerHostRejected { .. })) {
                next.run.failure = Some(reason.clone());
            }
            if matches!(transition, RunTransition::Failed(_)) {
                next.run.waiting_reset_at_ms = None;
                next.resume_session_id = None;
            }
            if matches!(transition, RunTransition::RecoveryBlocked(_))
                && next.run.worktree_id.is_some()
            {
                next.run.disposition = WorktreeDisposition::RetainedUnknown;
            }
        }
        RunTransition::Cleanup(disposition) => {
            let allowed = match next.run.disposition {
                WorktreeDisposition::Active => matches!(
                    disposition,
                    WorktreeDisposition::RetainedDirty
                        | WorktreeDisposition::RetainedUnknown
                        | WorktreeDisposition::CleanRemovable
                ),
                WorktreeDisposition::RetainedDirty
                | WorktreeDisposition::RetainedUnknown
                | WorktreeDisposition::CleanRemovable => matches!(
                    disposition,
                    WorktreeDisposition::RetainedDirty
                        | WorktreeDisposition::RetainedUnknown
                        | WorktreeDisposition::CleanRemovable
                        | WorktreeDisposition::Removed
                ),
                WorktreeDisposition::None | WorktreeDisposition::Removed => false,
            };
            if !allowed {
                return Err(invalid_transition(from, transition));
            }
            next.run.disposition = *disposition;
        }
        _ => {}
    }
    if matches!(to, Completed | Failed | Cancelled)
        && !matches!(from, Completed | Failed | Cancelled)
    {
        next.ended_at_ms = Some(now_ms);
    }
    next.run.validate()?;
    let step = AgentRunStep {
        run_id: next.run.run_id,
        sequence: next.run.revision.checked_add(STEP_SEQUENCE_OFFSET).ok_or_else(persistence)?,
        event_sequence: UNASSIGNED_EVENT_SEQUENCE,
        attempt: next.run.attempt,
        revision: next.run.revision,
        run_state: to,
        kind,
        state: match transition {
            RunTransition::Failed(_) | RunTransition::RecoveryBlocked(_) => RunStepState::Failed,
            _ => RunStepState::Succeeded,
        },
        started_at_ms: now_ms,
        finished_at_ms: Some(now_ms),
        failure: match transition {
            RunTransition::Cleanup(_) => None,
            RunTransition::Failed(reason) | RunTransition::RecoveryBlocked(reason) => {
                Some(reason.clone())
            }
            _ => next.run.failure.clone(),
        },
    };
    Ok((next, step))
}

fn increment_attempt(attempt: RunAttempt) -> Result<RunAttempt> {
    Ok(RunAttempt::new(attempt.value().checked_add(ATTEMPT_INCREMENT).ok_or_else(persistence)?))
}

fn invalid_transition(from: RunState, transition: &RunTransition) -> Error {
    run_error(AgentRunError::InvalidTransition {
        from: format!("{from:?}"),
        to: format!("{transition:?}"),
    })
}

fn run_error(reason: AgentRunError) -> Error {
    Error::AgentRun { reason }
}

fn persistence() -> Error {
    run_error(AgentRunError::Persistence)
}

fn runner_lost(run_id: AgentRunId) -> Error {
    run_error(AgentRunError::RunnerLost { run_id: run_id.to_hex() })
}

fn stop_unconfirmed(run_id: AgentRunId) -> Error {
    run_error(AgentRunError::StopUnconfirmed { run_id: run_id.to_hex() })
}

fn fenced(run: &AgentRun) -> Error {
    run_error(AgentRunError::LeaseFenced {
        run_id: run.run_id.to_hex(),
        attempt: run.attempt.value(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileObservation {
    LiveOwner,
    LostHandle,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileReport {
    pub examined: u64,
    pub blocked: u64,
    pub settled: u64,
}

pub struct RepositoryLeaseScope<'a, P> {
    pub repository_path: &'a str,
    pub permit: &'a Arc<P>,
}

pub struct RunLifecycle {
    store: Arc<SqlStore>,
    runner: Arc<dyn AgentRunner>,
}

pub const RETAINED_AUTHOR_WORKTREE_LIMIT: usize = 3;

impl RunLifecycle {
    pub fn new(store: Arc<SqlStore>, runner: Arc<dyn AgentRunner>) -> Self {
        Self { store, runner }
    }

    async fn transition(
        &self,
        run_id: AgentRunId,
        revision: u64,
        transition: RunTransition,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        let (next, step) = apply_run_transition(&current, &transition, now_ms)?;
        self.store.transition_agent_run(run_id, revision, next.clone(), step).await?;
        Ok(next)
    }

    async fn transition_with_failure_artifacts(
        &self,
        run_id: AgentRunId,
        revision: u64,
        transition: RunTransition,
        now_ms: i64,
        artifacts: Option<(PathBuf, Vec<AgentArtifactWriteInput>)>,
    ) -> Result<AgentRunRecord> {
        let Some((root, inputs)) = artifacts else {
            return self.transition(run_id, revision, transition, now_ms).await;
        };
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        let (next, step) = apply_run_transition(&current, &transition, now_ms)?;
        self.store
            .write_agent_failure_artifacts_with_transition(
                &root,
                run_id,
                revision,
                next.clone(),
                step,
                inputs,
            )
            .await?;
        Ok(next)
    }

    pub async fn prepare<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        now_ms: i64,
        capacity: usize,
        output_capacity: usize,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state != RunState::Queued {
            return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
        }
        self.check_permit(&current, permit)?;
        self.validate_permit(&current, permit)?;
        let holder = permit.grant().record().holder();
        if holder.task_id() != current.task_ref {
            return Err(fenced(&current.run));
        }
        let (next, step) = apply_run_transition(
            &current,
            &RunTransition::Prepare {
                lease_id: holder.lease_id().to_hex(),
                fence: permit.grant().record().fence(),
                owner_instance_id: holder.owner().to_owned(),
            },
            now_ms,
        )?;
        self.store
            .transition_agent_run_admitting(
                run_id,
                revision,
                next.clone(),
                step,
                capacity,
                output_capacity,
            )
            .await?;
        Ok(next)
    }

    pub async fn create_worktree<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        scope: RepositoryLeaseScope<'_, P>,
        worktree_id: shared_types::WorktreeId,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if now_ms < current.run.updated_at_ms {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::TransitionClockRegressed,
            }));
        }
        if current.run.state != RunState::Preparing {
            return Err(invalid_transition(
                current.run.state,
                &RunTransition::WorktreeCreated(AgentWorktreeIdentity {
                    repository_id: current.run.repository_id.clone(),
                    worktree_id,
                    canonical_path: PathBuf::new(),
                    admin_identity: String::new(),
                }),
            ));
        }
        self.check_permit(&current, scope.permit.as_ref())?;
        let repository_path_owned = scope.repository_path.to_owned();
        let repository =
            tokio::task::spawn_blocking(move || repository_identity(&repository_path_owned))
                .await
                .map_err(|_| persistence())?
                .map_err(|_| {
                    run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
                })?;
        if repository != Path::new(&current.run.repository_id) {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        if scope.permit.grant().record().worktree_path()
            != agent_worktree_path(scope.repository_path, run_id)?.as_path()
        {
            return Err(fenced(&current.run));
        }
        let repository_path = scope.repository_path.to_owned();
        let identity = self
            .with_publication(&current, scope.permit, move || {
                create_agent_worktree(&repository_path, run_id, worktree_id)
            })
            .await?;
        self.transition(run_id, revision, RunTransition::WorktreeCreated(identity), now_ms).await
    }

    pub async fn recover_orphan<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        scope: RepositoryLeaseScope<'_, P>,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if !matches!(current.run.state, RunState::Preparing | RunState::RecoveryBlocked)
            || current.run.worktree_id.is_some()
        {
            return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
        }
        self.check_reconcile_permit(&current, scope.permit.as_ref())?;
        let repository_path = scope.repository_path.to_owned();
        let identity = self
            .with_publication(&current, scope.permit, move || {
                identify_agent_worktree(&repository_path, run_id)
            })
            .await?;
        if identity.repository_id != current.run.repository_id
            || identity.canonical_path.parent()
                != Some(scope.permit.grant().record().worktree_path())
        {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        self.transition(
            run_id,
            revision,
            RunTransition::WorktreeRecovered {
                identity,
                lease_id: scope.permit.grant().record().holder().lease_id().to_hex(),
                fence: scope.permit.grant().record().fence(),
                owner_instance_id: scope.permit.grant().record().holder().owner().to_owned(),
            },
            now_ms,
        )
        .await
    }

    pub async fn start<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &Arc<P>,
        context: RunContext,
        now_ms: i64,
    ) -> Result<(AgentRunRecord, RunHandle)> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if now_ms < current.run.updated_at_ms {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::TransitionClockRegressed,
            }));
        }
        self.check_permit(&current, permit.as_ref())?;
        if !self.runner.supports_isolation(current.run.required_isolation) {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: isolation_label(current.run.required_isolation).to_owned(),
                micro_vm_refusal: None,
            }));
        }
        if current.run.state != RunState::Preparing
            || current.run.worktree_id != Some(context.worktree.worktree_id)
            || current.run.worktree_path.as_deref() != context.worktree.canonical_path.to_str()
            || current.worktree_admin_identity.as_deref()
                != Some(context.worktree.admin_identity.as_str())
            || current.run.run_id != context.run_id
            || current.run.attempt != context.attempt
            || current.owner_instance_id.as_deref() != Some(context.owner.as_str())
            || current.task_ref != context.task
            || permit.grant().record().fence() != context.lease_fence
            || context.worktree_handle.canonical_path() != context.worktree.canonical_path.as_path()
            || context.worktree_handle.common_repository_path()
                != permit.grant().common_repository_path()
        {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::LaunchContextMismatch,
            }));
        }
        if context.worktree.repository_id != current.run.repository_id {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        self.inspect_worktree(
            &current,
            &RepositoryLeaseScope { repository_path: &context.repository_path, permit },
        )
        .await?;
        let worktree_path = context.worktree.canonical_path.clone();
        let filter_check =
            tokio::task::spawn_blocking(move || refuse_filtered_agent_worktree(&worktree_path))
                .await
                .map_err(|_| persistence())?;
        match filter_check {
            Err(
                error @ Error::AgentRun {
                    reason: AgentRunError::FilteredWorktreeUnavailable { .. },
                },
            ) => {
                self.transition(
                    run_id,
                    revision,
                    RunTransition::Failed(RunFailure::IsolationUnavailable),
                    now_ms,
                )
                .await?;
                return Err(error);
            }
            result => result?,
        }
        let handle = Box::pin(self.start_with_fence(&current, permit, context)).await?;
        let actual_isolation = handle.isolation();
        if actual_isolation != current.run.required_isolation {
            let report = self.runner.stop(&handle).await?;
            if !report.confirmed() {
                return Err(stop_unconfirmed(run_id));
            }
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: isolation_label(current.run.required_isolation).to_owned(),
                micro_vm_refusal: None,
            }));
        }
        match self
            .transition(run_id, revision, RunTransition::Started(actual_isolation), now_ms)
            .await
        {
            Ok(record) => Ok((record, handle)),
            Err(error) => {
                let report = self.runner.stop(&handle).await?;
                if !report.confirmed() {
                    return Err(stop_unconfirmed(run_id));
                }
                Err(error)
            }
        }
    }

    pub async fn cancel<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: Option<&RunHandle>,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state == RunState::Cancelled {
            return Ok(current);
        }
        self.check_permit(&current, permit)?;
        if let Some(handle) = handle {
            self.check_handle(&current, handle)?;
        }
        match handle.map(|handle| *handle.publication.borrow()) {
            Some(PublicationState::Active) => {
                if let Some(handle) = handle {
                    self.checkpoint_handle(&current, handle).await?;
                }
            }
            Some(PublicationState::Fenced) => return Err(fenced(&current.run)),
            Some(PublicationState::Inactive) | None => self.validate_permit(&current, permit)?,
        }
        let needs_stop_proof = matches!(
            current.run.state,
            RunState::Running | RunState::Cancelling | RunState::RecoveryBlocked
        ) || current.run.state == RunState::Preparing
            && current.run.worktree_id.is_some();
        let attempt = current.run.attempt;
        let intent = if current.run.state == RunState::Cancelling {
            current
        } else {
            self.transition(run_id, revision, RunTransition::CancelRequested, now_ms).await?
        };
        if let Some(handle) = handle {
            let report = match self.stop_with_fence(&intent, permit, handle).await {
                Ok(report) => report,
                Err(Error::AgentRun {
                    reason: AgentRunError::StopUnconfirmed { .. } | AgentRunError::RunnerLost { .. },
                })
                | Err(
                    Error::MicroVmFailed { .. }
                    | Error::MicroVmHostRejected { .. }
                    | Error::MicroVmRefused { .. }
                    | Error::MicroVmTeardown { .. },
                ) => {
                    return self
                        .transition(
                            run_id,
                            intent.run.revision,
                            RunTransition::unconfirmed_stop(&intent.run),
                            now_ms,
                        )
                        .await;
                }
                Err(error) => return Err(error),
            };
            if !report.confirmed() {
                return self
                    .transition(
                        run_id,
                        intent.run.revision,
                        RunTransition::unconfirmed_stop(&intent.run),
                        now_ms,
                    )
                    .await;
            }
        } else if needs_stop_proof {
            return self
                .transition(
                    run_id,
                    intent.run.revision,
                    RunTransition::unconfirmed_stop(&intent.run),
                    now_ms,
                )
                .await;
        }
        let cancelled = self
            .transition(
                run_id,
                intent.run.revision,
                RunTransition::confirmed_cancellation(&intent.run),
                now_ms,
            )
            .await?;
        if handle.is_some_and(|handle| handle.isolation() != IsolationClass::MicroVm)
            && let Err(error) = self
                .runner
                .complete_recovery(RunnerStopProof::owned_process_exited(
                    run_id,
                    attempt,
                    permit.grant().record().fence(),
                ))
                .await
        {
            eprintln!("agent run cancel proof retirement unavailable: {error}");
        }
        Ok(cancelled)
    }

    pub async fn cancel_owned_after_admission_loss<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: &RunHandle,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        self.check_permit(&current, permit)?;
        self.check_handle(&current, handle)?;
        let intent = if current.run.state == RunState::Cancelling {
            current
        } else {
            self.transition(run_id, revision, RunTransition::CancelRequested, now_ms).await?
        };
        let publication_state = *handle.publication.borrow();
        let stopped = match publication_state {
            PublicationState::Active => {
                let mut report = self.runner.stop(handle).await;
                if let Ok(confirmed) = &mut report
                    && confirmed.confirmed()
                {
                    if let Some(stop_proven) = &handle.stop_proven {
                        stop_proven.send_replace(true);
                    }
                    if self.wait_publication(&intent, handle).await.is_err() {
                        return self
                            .transition(
                                run_id,
                                intent.run.revision,
                                RunTransition::unconfirmed_stop(&intent.run),
                                now_ms,
                            )
                            .await;
                    }
                    confirmed.publication_settled = true;
                    if handle.isolation() == IsolationClass::MicroVm {
                        *handle.settled_stop.lock().await = Some(confirmed.clone());
                    }
                }
                report
            }
            PublicationState::Inactive => self.runner.stop(handle).await.map(|mut report| {
                report.publication_settled = true;
                report
            }),
            PublicationState::Fenced => Err(fenced(&intent.run)),
        };
        if !matches!(stopped, Ok(report) if report.confirmed()) {
            return self
                .transition(
                    run_id,
                    intent.run.revision,
                    RunTransition::unconfirmed_stop(&intent.run),
                    now_ms,
                )
                .await;
        }
        let cancelled = self
            .transition(
                run_id,
                intent.run.revision,
                RunTransition::confirmed_cancellation(&intent.run),
                now_ms,
            )
            .await?;
        if cancelled.run.worktree_id.is_none() {
            return Ok(cancelled);
        }
        self.transition(
            run_id,
            cancelled.run.revision,
            RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
            now_ms,
        )
        .await
    }

    pub async fn pause<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: Option<&RunHandle>,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state == RunState::Paused {
            return Ok(current);
        }
        self.check_permit(&current, permit)?;
        if let Some(handle) = handle {
            self.check_handle(&current, handle)?;
        }
        match handle.map(|handle| *handle.publication.borrow()) {
            Some(PublicationState::Active) => {
                if let Some(handle) = handle {
                    self.checkpoint_handle(&current, handle).await?;
                }
            }
            Some(PublicationState::Fenced) => return Err(fenced(&current.run)),
            Some(PublicationState::Inactive) | None => self.validate_permit(&current, permit)?,
        }
        let attempt = current.run.attempt;
        let intent = if current.run.state == RunState::Pausing {
            current
        } else {
            self.transition(run_id, revision, RunTransition::PauseRequested, now_ms).await?
        };
        let Some(handle) = handle else {
            return self
                .transition(
                    run_id,
                    intent.run.revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await;
        };
        let report = match self.stop_with_fence(&intent, permit, handle).await {
            Ok(report) => report,
            Err(Error::AgentRun {
                reason: AgentRunError::StopUnconfirmed { .. } | AgentRunError::RunnerLost { .. },
            })
            | Err(
                Error::MicroVmFailed { .. }
                | Error::MicroVmHostRejected { .. }
                | Error::MicroVmRefused { .. }
                | Error::MicroVmTeardown { .. },
            ) => {
                return self
                    .transition(
                        run_id,
                        intent.run.revision,
                        RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                        now_ms,
                    )
                    .await;
            }
            Err(error) => return Err(error),
        };
        if !report.confirmed() {
            return self
                .transition(
                    run_id,
                    intent.run.revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await;
        }
        let paused =
            self.transition(run_id, intent.run.revision, RunTransition::Paused, now_ms).await?;
        if handle.isolation() != IsolationClass::MicroVm
            && let Err(error) = self
                .runner
                .complete_recovery(RunnerStopProof::owned_process_exited(
                    run_id,
                    attempt,
                    permit.grant().record().fence(),
                ))
                .await
        {
            eprintln!("agent run pause proof retirement unavailable: {error}");
        }
        Ok(paused)
    }

    pub async fn reconcile_one<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        current: AgentRunRecord,
        scope: RepositoryLeaseScope<'_, P>,
        observation: ReconcileObservation,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let stored = self.store.get_agent_run(current.run.run_id).await?;
        if stored.run.revision != current.run.revision {
            return Err(run_error(AgentRunError::RevisionConflict {
                run_id: current.run.run_id.to_hex(),
            }));
        }
        if matches!(current.run.state, RunState::Completed | RunState::Failed | RunState::Cancelled)
        {
            return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
        }
        if current.run.state == RunState::WaitingForAccount {
            return Ok(current);
        }
        let proof = match observation {
            ReconcileObservation::LiveOwner => {
                self.check_permit(&current, scope.permit.as_ref())?;
                return Ok(current);
            }
            ReconcileObservation::LostHandle => {
                self.check_reconcile_permit(&current, scope.permit.as_ref())?;
                let fence = match current.lease_fence {
                    Some(value) => match RepositoryLeaseFence::new(value) {
                        Ok(fence) => Some(fence),
                        Err(error) => {
                            eprintln!("agent run recovery fence invalid: {error}");
                            None
                        }
                    },
                    None => None,
                };
                match fence {
                    Some(fence) => match self
                        .runner
                        .recover_lost(current.run.run_id, current.run.attempt, fence)
                        .await
                    {
                        Ok(Some(proof))
                            if proof.confirms_fenced_attempt(
                                current.run.run_id,
                                current.run.attempt,
                                fence,
                                scope.permit.grant().record().fence(),
                            ) =>
                        {
                            Some(proof)
                        }
                        Ok(_) => None,
                        Err(error) => {
                            if current.run.state != RunState::RecoveryBlocked
                                && current.run.required_isolation != IsolationClass::MicroVm
                            {
                                eprintln!("agent run recovery proof unavailable: {error}");
                            }
                            None
                        }
                    },
                    None => None,
                }
            }
        };
        if proof.is_none() {
            if current.run.state == RunState::RecoveryBlocked {
                return Ok(current);
            }
            return self
                .transition(
                    current.run.run_id,
                    current.run.revision,
                    RunTransition::unconfirmed_stop(&current.run),
                    now_ms,
                )
                .await;
        }
        if current.run.worktree_id.is_some()
            && let Err(error) = self.inspect_worktree(&current, &scope).await
        {
            if matches!(error, Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) {
                let failed = self
                    .transition(
                        current.run.run_id,
                        current.run.revision,
                        RunTransition::Failed(RunFailure::WorktreeChanged),
                        now_ms,
                    )
                    .await?;
                if let Some(proof) = proof
                    && let Err(error) = self.runner.complete_recovery(proof).await
                {
                    eprintln!("agent run recovery completion unavailable: {error}");
                }
                let cleaned = self
                    .transition(
                        failed.run.run_id,
                        failed.run.revision,
                        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                        now_ms,
                    )
                    .await?;
                return Ok(cleaned);
            }
            return Err(error);
        }
        let transition = match current.run.state {
            RunState::Cancelling => RunTransition::confirmed_cancellation(&current.run),
            RunState::Queued | RunState::Idle | RunState::Paused | RunState::WaitingForAccount => {
                return Ok(current);
            }
            RunState::RecoveryBlocked
                if matches!(
                    current.run.failure,
                    Some(
                        RunFailure::RunnerStageFailed { .. }
                            | RunFailure::RunnerHostRejected { .. }
                    )
                ) =>
            {
                RunTransition::Failed(current.run.failure.ok_or_else(persistence)?)
            }
            RunState::Preparing
            | RunState::Running
            | RunState::Pausing
            | RunState::RecoveryBlocked => RunTransition::Failed(RunFailure::RunnerLost),
            RunState::Completed | RunState::Failed | RunState::Cancelled => {
                return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
            }
        };
        let settled =
            self.transition(current.run.run_id, current.run.revision, transition, now_ms).await?;
        if let Some(proof) = proof
            && let Err(error) = self.runner.complete_recovery(proof).await
        {
            eprintln!("agent run recovery completion unavailable: {error}");
        }
        if settled.run.state == RunState::Failed && settled.run.worktree_id.is_some() {
            self.transition(
                settled.run.run_id,
                settled.run.revision,
                RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                now_ms,
            )
            .await
        } else {
            Ok(settled)
        }
    }

    pub async fn reconcile<P, F>(&self, mut authority: F, now_ms: i64) -> Result<ReconcileReport>
    where
        P: RepositoryLeasePermit + Sync + 'static,
        F: FnMut(&AgentRunRecord) -> Result<Option<(String, Arc<P>, ReconcileObservation)>>,
    {
        let mut cursor = None;
        let mut report = ReconcileReport::default();
        loop {
            let page =
                self.store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
            for record in page.rows {
                report.examined = report.examined.checked_add(1).ok_or_else(persistence)?;
                let settled = match authority(&record)? {
                    Some((repository_path, permit, observation)) => {
                        let scope = RepositoryLeaseScope {
                            repository_path: &repository_path,
                            permit: &permit,
                        };
                        self.reconcile_one(record.clone(), scope, observation, now_ms).await?
                    }
                    None => {
                        if record.run.state == RunState::WaitingForAccount
                            || (record.run.state == RunState::RecoveryBlocked
                                && record.run.failure == Some(RunFailure::WorktreeChanged))
                        {
                            record.clone()
                        } else {
                            let transition = if matches!(
                                record.run.state,
                                RunState::Running
                                    | RunState::Pausing
                                    | RunState::Cancelling
                                    | RunState::RecoveryBlocked
                            ) || record.run.state == RunState::Preparing
                                && record.run.worktree_id.is_some()
                            {
                                RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged)
                            } else {
                                RunTransition::Failed(RunFailure::WorktreeChanged)
                            };
                            self.transition(
                                record.run.run_id,
                                record.run.revision,
                                transition,
                                now_ms,
                            )
                            .await?
                        }
                    }
                };
                if settled.run.state == RunState::RecoveryBlocked {
                    report.blocked = report.blocked.checked_add(1).ok_or_else(persistence)?;
                }
                if settled.run.revision != record.run.revision {
                    report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(report),
            }
        }
    }

    pub async fn cleanup<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        scope: RepositoryLeaseScope<'_, P>,
        stop: RunnerStopReport,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if !matches!(
            current.run.state,
            RunState::Completed | RunState::Failed | RunState::Cancelled
        ) {
            return Err(invalid_transition(
                current.run.state,
                &RunTransition::Cleanup(WorktreeDisposition::Removed),
            ));
        }
        if current.run.disposition == WorktreeDisposition::Removed
            || current.run.worktree_id.is_none()
        {
            return Ok(current);
        }
        if stop.run_id != run_id || stop.attempt != current.run.attempt {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::StopReportMismatch,
            }));
        }
        if !stop.confirmed() || !stop.publication_settled {
            return Err(stop_unconfirmed(run_id));
        }
        self.check_terminal_permit(&current, scope.permit.as_ref())?;
        if now_ms < current.run.updated_at_ms {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::TransitionClockRegressed,
            }));
        }
        let identity = self.worktree_identity(&current)?;
        let inspection = self
            .with_publication(&current, scope.permit, {
                let repository_path = scope.repository_path.to_owned();
                let identity = identity.clone();
                move || {
                    inspect_agent_worktree(&repository_path, &identity).map_err(|_| {
                        run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
                    })
                }
            })
            .await;
        match inspection {
            Ok(inspection) if inspection.locked => {
                self.transition(
                    run_id,
                    revision,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                    now_ms,
                )
                .await
            }
            Ok(inspection) if inspection.dirty => {
                self.transition(
                    run_id,
                    revision,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedDirty),
                    now_ms,
                )
                .await
            }
            Ok(_)
                if current.run.kind == RunKind::Author
                    && current.run.state == RunState::Completed =>
            {
                let retained = self
                    .transition(
                        run_id,
                        revision,
                        RunTransition::Cleanup(WorktreeDisposition::CleanRemovable),
                        now_ms,
                    )
                    .await?;
                self.prune_author_worktrees(&retained, scope.permit, scope.repository_path, now_ms)
                    .await?;
                Ok(retained)
            }
            Ok(_) => {
                let pending = self
                    .transition(
                        run_id,
                        revision,
                        RunTransition::Cleanup(WorktreeDisposition::CleanRemovable),
                        now_ms,
                    )
                    .await?;
                let repository_path = scope.repository_path.to_owned();
                self.with_publication(&pending, scope.permit, move || {
                    remove_clean_agent_worktree(&repository_path, &identity)
                })
                .await?;
                self.transition(
                    run_id,
                    pending.run.revision,
                    RunTransition::Cleanup(WorktreeDisposition::Removed),
                    now_ms,
                )
                .await
            }
            Err(Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }) => {
                self.transition(
                    run_id,
                    revision,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                    now_ms,
                )
                .await
            }
            Err(error) => Err(error),
        }
    }

    async fn prune_author_worktrees<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        current: &AgentRunRecord,
        permit: &Arc<P>,
        repository_path: &str,
        now_ms: i64,
    ) -> Result<()> {
        let mut cursor = None;
        let mut retained = 0;
        loop {
            let page = self
                .store
                .list_agent_runs(current.run.repository_id.clone(), cursor, AGENT_RUN_PAGE_LIMIT)
                .await?;
            let (rows, next_cursor) = page.into_parts();
            for run in rows {
                if run.kind != RunKind::Author
                    || run.state != RunState::Completed
                    || run.disposition != WorktreeDisposition::CleanRemovable
                {
                    continue;
                }
                let record = self.store.get_agent_run(run.run_id).await?;
                if record.run.repository_id != current.run.repository_id
                    || record.run.disposition != WorktreeDisposition::CleanRemovable
                {
                    continue;
                }
                retained += 1;
                if retained <= RETAINED_AUTHOR_WORKTREE_LIMIT {
                    continue;
                }
                let Ok(identity) = self.worktree_identity(&record) else {
                    self.transition(
                        run.run_id,
                        record.run.revision,
                        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                        now_ms.max(record.run.updated_at_ms),
                    )
                    .await?;
                    continue;
                };
                let repository_path = repository_path.to_owned();
                let outcome = self
                    .with_publication(current, permit, move || {
                        let inspection = inspect_agent_worktree(&repository_path, &identity);
                        match inspection {
                            Ok(inspection) if inspection.locked => {
                                Ok(WorktreeDisposition::RetainedUnknown)
                            }
                            Ok(inspection) if inspection.dirty => {
                                Ok(WorktreeDisposition::RetainedDirty)
                            }
                            Ok(inspection) if inspection.identity_matches => {
                                match remove_clean_agent_worktree(&repository_path, &identity) {
                                    Ok(()) => Ok(WorktreeDisposition::Removed),
                                    Err(Error::WorktreeRemoveDirty { .. }) => {
                                        Ok(WorktreeDisposition::RetainedDirty)
                                    }
                                    Err(_) => Ok(WorktreeDisposition::RetainedUnknown),
                                }
                            }
                            Ok(_) | Err(_) => Ok(WorktreeDisposition::RetainedUnknown),
                        }
                    })
                    .await?;
                self.transition(
                    run.run_id,
                    record.run.revision,
                    RunTransition::Cleanup(outcome),
                    now_ms.max(record.run.updated_at_ms),
                )
                .await?;
            }
            match next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(())
    }

    pub async fn stop<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: &RunHandle,
    ) -> Result<RunnerStopReport> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if !matches!(
            current.run.state,
            RunState::Pausing
                | RunState::Running
                | RunState::Idle
                | RunState::Paused
                | RunState::Cancelling
                | RunState::Completed
                | RunState::Failed
                | RunState::Cancelled
                | RunState::RecoveryBlocked
        ) {
            return Err(invalid_transition(current.run.state, &RunTransition::Cancelled));
        }
        self.check_permit(&current, permit)?;
        self.check_handle(&current, handle)?;
        let publication_state = *handle.publication.borrow();
        match publication_state {
            PublicationState::Active => self.checkpoint_handle(&current, handle).await?,
            PublicationState::Fenced => return Err(fenced(&current.run)),
            PublicationState::Inactive => self.validate_permit(&current, permit)?,
        }
        self.stop_with_fence(&current, permit, handle).await
    }

    pub async fn recover_unconfirmed_stop(
        &self,
        record: &AgentRunRecord,
        handle: &RunHandle,
    ) -> Result<Option<RunnerStopReport>> {
        if matches!(handle.inspect_micro_vm().await?, RunnerLiveness::Alive) {
            return Ok(None);
        }
        let fence = record.lease_fence.ok_or_else(persistence)?;
        let fence = RepositoryLeaseFence::new(fence).map_err(|_| persistence())?;
        let Some(proof) =
            self.runner.recover_lost(record.run.run_id, record.run.attempt, fence).await?.filter(
                |proof| proof.matches_attempt(record.run.run_id, record.run.attempt, fence),
            )
        else {
            return Ok(None);
        };
        self.runner.complete_recovery(proof).await?;
        if let Some(stop_proven) = &handle.stop_proven {
            stop_proven.send_replace(true);
        }
        self.wait_publication(record, handle).await?;
        let report = RunnerStopReport {
            run_id: record.run.run_id,
            attempt: record.run.attempt,
            verdict: RunnerStopVerdict::Fenced,
            publication_settled: true,
            teardown: None,
            unconfirmed_residue: Vec::new(),
        };
        *handle.settled_stop.lock().await = Some(report.clone());
        Ok(Some(report))
    }

    pub async fn settle<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: &RunHandle,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        self.settle_with_failure_artifacts(run_id, revision, permit, handle, now_ms, None).await
    }

    async fn block_failed_micro_vm_stop(
        &self,
        current: &AgentRunRecord,
        liveness: &Result<RunnerLiveness>,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = match liveness {
            Ok(RunnerLiveness::Exited(
                exit @ RunnerExitEvidence::MicroVm(GuestExit::HostRejected { .. }),
            )) => {
                self.transition(
                    current.run.run_id,
                    current.run.revision,
                    RunTransition::RecoveryBlocked(exit.run_failure()),
                    now_ms,
                )
                .await?
            }
            _ => current.clone(),
        };
        self.transition(
            current.run.run_id,
            current.run.revision,
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
            now_ms,
        )
        .await
    }

    pub async fn settle_with_failure_artifacts<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: &RunHandle,
        now_ms: i64,
        failure_artifacts: Option<(PathBuf, Vec<AgentArtifactWriteInput>)>,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state != RunState::Running {
            return Err(invalid_transition(current.run.state, &RunTransition::Completed));
        }
        self.check_permit(&current, permit)?;
        self.check_handle(&current, handle)?;
        let stopped = if handle.isolation() == IsolationClass::MicroVm {
            handle
                .settled_stop
                .lock()
                .await
                .as_ref()
                .filter(|report| report.confirmed() && report.publication_settled)
                .map(RunnerStopReport::verdict)
        } else {
            None
        };
        let liveness = match stopped {
            Some(RunnerStopVerdict::Exited(exit)) => Ok(RunnerLiveness::Exited(exit)),
            Some(RunnerStopVerdict::Fenced) => Ok(RunnerLiveness::Fenced),
            _ => self.runner.inspect(handle).await,
        };
        if matches!(&liveness, Ok(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(_)))) {
            let stop = match self.stop_with_fence(&current, permit, handle).await {
                Ok(stop) => stop,
                Err(Error::AgentRun {
                    reason: AgentRunError::StopUnconfirmed { .. } | AgentRunError::RunnerLost { .. },
                })
                | Err(
                    Error::MicroVmFailed { .. }
                    | Error::MicroVmHostRejected { .. }
                    | Error::MicroVmRefused { .. }
                    | Error::MicroVmTeardown { .. },
                ) => {
                    return self.block_failed_micro_vm_stop(&current, &liveness, now_ms).await;
                }
                Err(error) => return Err(error),
            };
            if !stop.confirmed() {
                return self.block_failed_micro_vm_stop(&current, &liveness, now_ms).await;
            }
        }
        let attempt = current.run.attempt;
        let settled = match liveness {
            Ok(RunnerLiveness::Alive) => {
                let publication_state = *handle.publication.borrow();
                match publication_state {
                    PublicationState::Active => self.checkpoint_handle(&current, handle).await?,
                    PublicationState::Inactive => self.validate_permit(&current, permit)?,
                    PublicationState::Fenced => return Err(fenced(&current.run)),
                }
                Ok(current)
            }
            Ok(RunnerLiveness::Unknown) => {
                self.transition(
                    run_id,
                    revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await
            }
            Ok(RunnerLiveness::Exited(RunnerExitEvidence::Process(WorkerOutcome::Exited {
                code: SUCCESS_EXIT_CODE,
            }))) => {
                self.wait_publication(&current, handle).await?;
                self.validate_permit(&current, permit)?;
                self.transition(run_id, revision, RunTransition::Completed, now_ms).await
            }
            Ok(RunnerLiveness::Exited(RunnerExitEvidence::MicroVm(GuestExit::Code { code })))
                if code == i32::from(SUCCESS_EXIT_CODE) =>
            {
                self.wait_publication(&current, handle).await?;
                self.validate_permit(&current, permit)?;
                self.transition(run_id, revision, RunTransition::Completed, now_ms).await
            }
            Ok(liveness @ (RunnerLiveness::Exited(_) | RunnerLiveness::Fenced)) => {
                let failure = if let RunnerLiveness::Exited(exit) = liveness {
                    exit.run_failure()
                } else {
                    RunFailure::RunnerLost
                };
                self.wait_publication(&current, handle).await?;
                self.validate_permit(&current, permit)?;
                let failed = self
                    .transition_with_failure_artifacts(
                        run_id,
                        revision,
                        RunTransition::Failed(failure),
                        now_ms,
                        failure_artifacts,
                    )
                    .await?;
                if failed.run.worktree_id.is_some() {
                    self.transition(
                        run_id,
                        failed.run.revision,
                        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                        now_ms,
                    )
                    .await
                } else {
                    Ok(failed)
                }
            }
            Err(Error::AgentRun { reason: AgentRunError::RunnerLost { .. } }) => {
                self.transition(
                    run_id,
                    revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await
            }
            Err(error) => Err(error),
        }?;
        if handle.isolation() != IsolationClass::MicroVm
            && matches!(settled.run.state, RunState::Completed | RunState::Failed)
        {
            self.runner
                .complete_recovery(RunnerStopProof::owned_process_exited(
                    run_id,
                    attempt,
                    permit.grant().record().fence(),
                ))
                .await?;
        }
        Ok(settled)
    }

    pub async fn block_terminal_observation<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        handle: &RunHandle,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state != RunState::Running {
            return Err(invalid_transition(
                current.run.state,
                &RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
            ));
        }
        self.check_permit(&current, permit)?;
        self.check_handle(&current, handle)?;
        self.transition(
            run_id,
            revision,
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
            now_ms,
        )
        .await
    }

    async fn stop_with_fence<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
        handle: &RunHandle,
    ) -> Result<RunnerStopReport> {
        let publication_state = *handle.publication.borrow();
        if publication_state == PublicationState::Fenced {
            return Err(fenced(&record.run));
        }
        if handle.isolation() == IsolationClass::MicroVm
            && let Some(report) = handle.settled_stop.lock().await.as_ref()
            && report.confirmed()
            && report.publication_settled
        {
            return Ok(report.clone());
        }
        if publication_state == PublicationState::Active {
            let mut report = self.runner.stop(handle).await?;
            if report.confirmed() {
                if let Some(stop_proven) = &handle.stop_proven {
                    stop_proven.send_replace(true);
                }
                self.wait_publication(record, handle).await?;
                report.publication_settled = true;
                if handle.isolation() == IsolationClass::MicroVm {
                    *handle.settled_stop.lock().await = Some(report.clone());
                }
            }
            return Ok(report);
        }
        let publication = permit.enter_publication().map_err(|_| fenced(&record.run))?;
        let first = publication.checkpoint();
        let stopped = match first {
            Ok(()) => self.runner.stop(handle).await,
            Err(_) => Err(fenced(&record.run)),
        };
        let checked = publication.checkpoint();
        let released = publication.release();
        let mut report = stopped?;
        checked.map_err(|_| fenced(&record.run))?;
        released.map_err(|_| fenced(&record.run))?;
        report.publication_settled = true;
        if handle.isolation() == IsolationClass::MicroVm && report.confirmed() {
            *handle.settled_stop.lock().await = Some(report.clone());
        }
        Ok(report)
    }

    async fn checkpoint_handle(&self, record: &AgentRunRecord, handle: &RunHandle) -> Result<()> {
        let sender = handle.checkpoint.as_ref().ok_or_else(|| fenced(&record.run))?;
        let (reply, result) = oneshot::channel();
        sender.send(reply).await.map_err(|_| fenced(&record.run))?;
        result.await.map_err(|_| fenced(&record.run))?
    }

    async fn wait_publication(&self, record: &AgentRunRecord, handle: &RunHandle) -> Result<()> {
        let mut publication = handle.publication.clone();
        loop {
            let state = *publication.borrow_and_update();
            match state {
                PublicationState::Inactive => return Ok(()),
                PublicationState::Fenced => return Err(fenced(&record.run)),
                PublicationState::Active => {
                    publication.changed().await.map_err(|_| fenced(&record.run))?;
                }
            }
        }
    }

    async fn start_with_fence<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        record: &AgentRunRecord,
        permit: &Arc<P>,
        context: RunContext,
    ) -> Result<RunHandle> {
        let permit = Arc::clone(permit);
        let runner = Arc::clone(&self.runner);
        let run = record.run.clone();
        let (sender, receiver) = oneshot::channel();
        tokio::spawn(async move {
            let Ok(publication) = permit.enter_publication() else {
                let _sent = sender.send(Err(fenced(&run)));
                return;
            };
            if publication.checkpoint().is_err() {
                let _released = publication.release();
                let _sent = sender.send(Err(fenced(&run)));
                return;
            }
            let handle = match runner.start(context).await {
                Ok(handle) => handle,
                Err(error) => {
                    let unconfirmed = matches!(
                        error,
                        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } }
                    );
                    if unconfirmed {
                        let fence = permit.grant().record().fence();
                        let mut response = Some((sender, error));
                        loop {
                            let proof = runner.recover_lost(run.run_id, run.attempt, fence).await;
                            if matches!(
                                proof,
                                Ok(Some(proof)) if proof.matches_attempt(run.run_id, run.attempt, fence)
                            ) {
                                if let Err(release_error) = publication.release() {
                                    eprintln!(
                                        "agent run proven stop publication release failed: {release_error}"
                                    );
                                }
                                if let Some((sender, error)) = response.take() {
                                    let _sent = sender.send(Err(error));
                                }
                                return;
                            }
                            if let Some((sender, error)) = response.take() {
                                let _sent = sender.send(Err(error));
                            }
                            tokio::time::sleep(PROCESS_EXIT_RETRY_INTERVAL).await;
                        }
                    }
                    let settled = if publication.release().is_ok() { error } else { fenced(&run) };
                    let _sent = sender.send(Err(settled));
                    return;
                }
            };
            if handle.isolation() != runner.isolation()
                || handle.run_id != run.run_id
                || handle.attempt != run.attempt
            {
                let stopped = handle.stop_for_mismatch().await;
                let confirmed = matches!(stopped, Ok(report) if report.confirmed());
                let error = if !confirmed {
                    stop_unconfirmed(run.run_id)
                } else if handle.isolation() != runner.isolation() {
                    run_error(AgentRunError::IsolationUnavailable {
                        required: isolation_label(runner.isolation()).to_owned(),
                        micro_vm_refusal: None,
                    })
                } else {
                    run_error(AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::RunHandleMismatch,
                    })
                };
                let _sent = sender.send(Err(error));
                if !confirmed {
                    std::future::pending::<()>().await;
                }
                let _released = publication.release();
                return;
            }
            if publication.checkpoint().is_err() {
                let stopped = runner.stop(&handle).await;
                let error = match stopped {
                    Ok(report) if report.confirmed() => fenced(&run),
                    Ok(_) | Err(_) => stop_unconfirmed(run.run_id),
                };
                let unconfirmed = matches!(
                    error,
                    Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } }
                );
                let _sent = sender.send(Err(error));
                if unconfirmed {
                    std::future::pending::<()>().await;
                }
                let _released = publication.release();
                return;
            }
            let (publication_sender, publication_receiver) =
                watch::channel(PublicationState::Active);
            let (checkpoint_sender, mut checkpoints) =
                mpsc::channel(FENCE_CHECKPOINT_QUEUE_CAPACITY);
            let (stop_proven_sender, mut stop_proven) = watch::channel(false);
            let mut handle = handle;
            handle.publication = publication_receiver;
            handle.checkpoint = Some(checkpoint_sender);
            handle.stop_proven = Some(stop_proven_sender);
            let mut status = handle.status.clone();
            let runner_handle = Arc::clone(&handle.runner);
            let isolation = runner_handle.isolation();
            let _sent = sender.send(Ok(handle));
            let mut checkpoint_open = true;
            let mut status_open = true;
            let mut stop_open = true;
            loop {
                let liveness = runner_handle.observed_liveness(status.borrow_and_update().clone());
                let terminal =
                    matches!(liveness, RunnerLiveness::Exited(_) | RunnerLiveness::Fenced);
                let micro_vm_stopped =
                    isolation == IsolationClass::MicroVm && *stop_proven.borrow();
                if terminal || micro_vm_stopped {
                    break;
                }
                if isolation != IsolationClass::MicroVm
                    && (!status_open || liveness == RunnerLiveness::Unknown)
                    || isolation == IsolationClass::MicroVm && !status_open && !stop_open
                {
                    publication_sender.send_replace(PublicationState::Fenced);
                    runner_handle.cancel();
                    std::future::pending::<()>().await;
                }
                tokio::select! {
                    changed = status.changed(), if status_open => {
                        status_open = changed.is_ok();
                    }
                    changed = stop_proven.changed(), if isolation == IsolationClass::MicroVm && stop_open => {
                        stop_open = changed.is_ok();
                    }
                    request = checkpoints.recv(), if checkpoint_open => {
                        match request {
                            Some(reply) => {
                                let result = publication.checkpoint().map_err(|_| fenced(&run));
                                if result.is_err() {
                                    publication_sender.send_replace(PublicationState::Fenced);
                                    runner_handle.cancel();
                                }
                                let _sent = reply.send(result);
                            }
                            None => checkpoint_open = false,
                        }
                    }
                }
            }
            if publication.checkpoint().is_err() {
                publication_sender.send_replace(PublicationState::Fenced);
                std::future::pending::<()>().await;
            }
            let state = if publication.release().is_ok() {
                PublicationState::Inactive
            } else {
                PublicationState::Fenced
            };
            publication_sender.send_replace(state);
        });
        receiver.await.map_err(|_| runner_lost(record.run.run_id))?
    }

    async fn with_publication<P: RepositoryLeasePermit + Sync + 'static, T: Send + 'static>(
        &self,
        record: &AgentRunRecord,
        permit: &Arc<P>,
        operation: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = Arc::clone(permit);
        let run = record.run.clone();
        tokio::task::spawn_blocking(move || {
            let publication = permit.enter_publication().map_err(|_| fenced(&run))?;
            let first = publication.checkpoint();
            let result = match first {
                Ok(()) => operation(),
                Err(_) => Err(fenced(&run)),
            };
            let checked = publication.checkpoint();
            let released = publication.release();
            let value = result?;
            checked.map_err(|_| fenced(&run))?;
            released.map_err(|_| fenced(&run))?;
            Ok(value)
        })
        .await
        .map_err(|_| persistence())?
    }

    fn check_handle(&self, record: &AgentRunRecord, handle: &RunHandle) -> Result<()> {
        if record.run.run_id != handle.run_id
            || record.run.attempt != handle.attempt
            || !self.runner.supports_isolation(handle.isolation())
        {
            return Err(run_error(AgentRunError::InvalidRequest {
                site: InvalidRequestSite::RunHandleMismatch,
            }));
        }
        Ok(())
    }

    fn check_permit<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
    ) -> Result<()> {
        let grant = permit.grant();
        let grant_lease_id = grant.record().holder().lease_id().to_hex();
        if grant.common_repository_path() != Path::new(&record.run.repository_id)
            || record.lease_fence.is_some_and(|fence| fence != grant.record().fence().get())
            || record.lease_id.as_deref().is_some_and(|id| id != grant_lease_id.as_str())
            || record.run.worktree_path.as_deref().is_some_and(|path| {
                Path::new(path).parent() != Some(grant.record().worktree_path())
            })
        {
            return Err(fenced(&record.run));
        }
        Ok(())
    }

    fn check_reconcile_permit<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
    ) -> Result<()> {
        let grant = permit.grant();
        if grant.common_repository_path() != Path::new(&record.run.repository_id)
            || record.lease_fence.is_some_and(|fence| grant.record().fence().get() <= fence)
            || record.run.worktree_path.as_deref().is_some_and(|path| {
                Path::new(path).parent() != Some(grant.record().worktree_path())
            })
        {
            return Err(fenced(&record.run));
        }
        self.validate_permit(record, permit)
    }

    fn check_terminal_permit<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
    ) -> Result<()> {
        let grant = permit.grant();
        let grant_lease_id = grant.record().holder().lease_id().to_hex();
        let fence = record.lease_fence.ok_or_else(|| fenced(&record.run))?;
        if grant.common_repository_path() != Path::new(&record.run.repository_id)
            || grant.record().fence().get() < fence
            || grant.record().fence().get() == fence
                && record.lease_id.as_deref() != Some(grant_lease_id.as_str())
            || record.run.worktree_path.as_deref().is_some_and(|path| {
                Path::new(path).parent() != Some(grant.record().worktree_path())
            })
        {
            return Err(fenced(&record.run));
        }
        self.validate_permit(record, permit)
    }

    fn validate_permit<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
    ) -> Result<()> {
        let publication = permit.enter_publication().map_err(|_| fenced(&record.run))?;
        let checked = publication.checkpoint();
        let released = publication.release();
        checked.map_err(|_| fenced(&record.run))?;
        released.map_err(|_| fenced(&record.run))?;
        Ok(())
    }

    fn worktree_identity(&self, record: &AgentRunRecord) -> Result<AgentWorktreeIdentity> {
        match (
            record.run.worktree_id,
            record.run.worktree_path.as_deref(),
            record.worktree_admin_identity.as_deref(),
        ) {
            (Some(worktree_id), Some(path), Some(admin_identity)) => Ok(AgentWorktreeIdentity {
                repository_id: record.run.repository_id.clone(),
                worktree_id,
                canonical_path: PathBuf::from(path),
                admin_identity: admin_identity.to_owned(),
            }),
            _ => Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            })),
        }
    }

    async fn inspect_worktree<P: RepositoryLeasePermit + Sync + 'static>(
        &self,
        record: &AgentRunRecord,
        scope: &RepositoryLeaseScope<'_, P>,
    ) -> Result<()> {
        let identity = self.worktree_identity(record)?;
        let repository_path = scope.repository_path.to_owned();
        let run_id = record.run.run_id;
        let inspection = self
            .with_publication(record, scope.permit, move || {
                inspect_agent_worktree(&repository_path, &identity).map_err(|_| {
                    run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() })
                })
            })
            .await?;
        if !inspection.identity_matches {
            return Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        Ok(())
    }
}

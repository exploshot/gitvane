use std::future::{Future, poll_fn};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Instant;

use agents::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession, GuestTask,
    RepositoryLeaseBackend,
};
use tokio::sync::watch;

use shared_errors::{AgentRunError, BisectRejection, Error, MicroVmSessionId, WorkerResult};
use shared_types::bisect::{BisectPhase, BisectState, BisectVerdict};
use shared_types::microvm::{SessionEvent, TeardownReport};
use shared_types::{LocalCheckDefinition, LocalCheckResult, LocalCheckStatus};

use crate::flow_execution::FlowProgress;
use crate::lease_gate::{
    MUTATION_LEASE_RETRY, MUTATION_LEASE_WAIT, lease_error, map_lease_error,
    repository_lease_request, retry_runtime_lease,
};
use crate::local_checks::{
    BackendGuest, LocalCheckGuest, WorktreeDirectoryIdentity, execute_in_worktree,
};
use crate::repository_leases::{RepositoryLocalLeaseBackend, RepositoryLocalLeasePermit};
use crate::repository_scope::{GrantSource, RepositoryScope, repository_identity_from_directory};

pub const BISECT_RUN_CHECK_NAME: &str = "bisect-run";
const BISECT_RUN_PROGRAM: &str = "sh";
const BISECT_RUN_SCRIPT_OPTION: &str = "-c";
const SKIP_EXIT_CODE: i32 = 125;
const LAST_BAD_EXIT_CODE: i32 = 124;
const COMMAND_NOT_RUNNABLE_CODES: [i32; 2] = [126, 127];
const STEP_OPERATION: &str = "bisect_run_step";
const PROGRAM_UNAVAILABLE: &str = "the run guest has no shell program";

#[derive(Debug)]
pub enum BisectRunAdmission {
    Admitted,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BisectRunStop {
    CommandNotRunnable { exit_code: i32 },
    ExitCode { exit_code: i32 },
    Signal { signal: i32 },
    TimedOut,
    StartFailed { reason: String },
}

impl BisectRunStop {
    pub fn message(&self) -> String {
        match self {
            Self::CommandNotRunnable { exit_code } => {
                format!("the command cannot be run (exit {exit_code})")
            }
            Self::ExitCode { exit_code } => format!("the command exited {exit_code}"),
            Self::Signal { signal } => format!("the command was killed by signal {signal}"),
            Self::TimedOut => "the command timed out".to_owned(),
            Self::StartFailed { reason } => {
                format!(
                    "the command could not start: {}",
                    shared_types::text_safety::sanitize(reason)
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum BisectRunClassification {
    Mark(BisectVerdict),
    Stop(BisectRunStop),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BisectRunOutcome {
    pub classification: BisectRunClassification,
    pub output_excerpt: String,
}

#[derive(Debug)]
pub enum BisectRunStepResult {
    Paused,
    Cancelled,
    Ran(BisectRunOutcome),
}

fn run_unconfirmed() -> Error {
    Error::Bisect { reason: BisectRejection::RunUnconfirmed }
}

pub fn admit_run_commit(
    guest: &dyn LocalCheckGuest,
    repository_path: &str,
    commit_oid: &str,
) -> Result<BisectRunAdmission, Error> {
    match guest.admit_commit(repository_path, commit_oid) {
        Ok(()) => Ok(BisectRunAdmission::Admitted),
        Err(Error::AgentRun { reason: AgentRunError::ForkConfirmationRequired { .. } }) => {
            Ok(BisectRunAdmission::Paused)
        }
        Err(error) => Err(error),
    }
}

pub async fn step(
    guest: &dyn LocalCheckGuest,
    repository_path: &str,
    worktree_path: &str,
    current_commit_oid: &str,
    command: &str,
    timeout_secs: u64,
    progress: Option<Arc<dyn FlowProgress>>,
) -> Result<BisectRunStepResult, Error> {
    git_engine::validate_bisect_run_worktree(repository_path, worktree_path, None)?;
    if progress.as_ref().is_some_and(|progress| progress.cancel_requested()) {
        return Ok(BisectRunStepResult::Cancelled);
    }
    let scope = Arc::new(RepositoryScope::default());
    let canonical = std::fs::canonicalize(repository_path).map_err(|error| Error::Repo {
        operation: STEP_OPERATION,
        path: Some(repository_path.into()),
        detail: error.to_string(),
    })?;
    scope.grant_repository_identity(
        repository_identity_from_directory(&canonical)?,
        &canonical,
        GrantSource::HostConfiguration,
    )?;
    let admission = Arc::new(scope.admit(&canonical)?);
    let backend = RepositoryLocalLeaseBackend::new(Arc::clone(&scope), Arc::clone(&admission))?;
    let waiting = Instant::now();
    let permit = loop {
        let request = repository_lease_request(&admission, BISECT_RUN_CHECK_NAME, STEP_OPERATION)?;
        match backend.try_acquire(request) {
            Ok(permit) => break permit,
            Err(error)
                if retry_runtime_lease(&error) && waiting.elapsed() < MUTATION_LEASE_WAIT =>
            {
                tokio::time::sleep(MUTATION_LEASE_RETRY).await;
            }
            Err(error) => return Err(map_lease_error(&admission, error)),
        }
    };
    if let BisectRunAdmission::Paused =
        admit_run_commit(guest, repository_path, current_commit_oid)?
    {
        return Ok(BisectRunStepResult::Paused);
    }
    let definition = LocalCheckDefinition {
        name: BISECT_RUN_CHECK_NAME.to_owned(),
        program: BISECT_RUN_PROGRAM.to_owned(),
        args: vec![BISECT_RUN_SCRIPT_OPTION.to_owned(), command.to_owned()],
        timeout_secs,
    };
    store::validate_local_check_definition(&definition)?;
    let program = guest
        .program_path(BISECT_RUN_PROGRAM)
        .ok_or_else(|| Error::Validation { reason: PROGRAM_UNAVAILABLE.to_owned() })?;
    let path = Path::new(worktree_path);
    let common = git_engine::repository_identity(repository_path)?;
    let identity =
        WorktreeDirectoryIdentity::capture(path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                Error::RepositoryPathUnavailable { path: path.to_path_buf() }
            }
            _ => Error::Repo {
                operation: STEP_OPERATION,
                path: Some(path.to_path_buf()),
                detail: error.to_string(),
            },
        })?;
    let launch = Arc::new(RunLaunch {
        repository_path: repository_path.to_owned(),
        worktree_path: worktree_path.to_owned(),
        commit_oid: current_commit_oid.to_owned(),
        permit: Mutex::new(Some(permit)),
        admission,
        progress,
    });
    let guest = BackendGuest::new(Arc::new(RunBackend {
        backend: guest.backend(identity.directory())?,
        launch: Arc::clone(&launch),
    }));
    let (result, safe) = execute_in_worktree(
        &definition,
        program,
        &guest,
        path,
        &common,
        identity,
        launch.progress.as_deref(),
    )
    .await;
    if !safe {
        return Err(run_unconfirmed());
    }
    let result = match result {
        Ok(result) => result,
        Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged }) => {
            return Ok(BisectRunStepResult::Cancelled);
        }
        Err(error) => return Err(error),
    };
    let LocalCheckResult { status, output_excerpt, .. } = result;
    Ok(BisectRunStepResult::Ran(BisectRunOutcome {
        classification: classify(status),
        output_excerpt: shared_types::text_safety::sanitize_lines(&output_excerpt),
    }))
}

struct RunLaunch {
    repository_path: String,
    worktree_path: String,
    commit_oid: String,
    permit: Mutex<Option<RepositoryLocalLeasePermit>>,
    admission: Arc<crate::repository_scope::RepositoryAdmission>,
    progress: Option<Arc<dyn FlowProgress>>,
}

impl RunLaunch {
    fn validate(&self) -> Result<(), Error> {
        if self.progress.as_ref().is_some_and(|progress| progress.cancel_requested()) {
            return Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged });
        }
        self.admission.with_binding(|| {
            git_engine::validate_bisect_run_worktree(
                &self.repository_path,
                &self.worktree_path,
                Some(&self.commit_oid),
            )
        })
    }

    fn release(&self) -> Result<(), Error> {
        let permit = self.permit.lock().map_err(|_| Error::RepositoryLeaseStateUnavailable)?.take();
        if let Some(permit) = permit {
            agents::RepositoryLeasePermit::release(permit).map_err(lease_error(&self.admission))?;
        }
        Ok(())
    }
}

struct RunBackend {
    backend: Arc<dyn ContainedWorkerBackend>,
    launch: Arc<RunLaunch>,
}

impl ContainedWorkerBackend for RunBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        self.backend.preflight(task)
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        self.backend.session_id()
    }

    fn start(
        &self,
        id: MicroVmSessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async move {
            self.launch.validate()?;
            let session = self.backend.start(id, launch).await?;
            Ok(Box::new(RunSession { session, launch: Arc::clone(&self.launch) })
                as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        self.backend.stop_start(id)
    }

    fn force_stop(&self, id: &MicroVmSessionId) -> Result<(), Error> {
        self.backend.force_stop(id)
    }
}

struct RunSession {
    session: Box<dyn ContainedWorkerSession>,
    launch: Arc<RunLaunch>,
}

impl ContainedWorkerSession for RunSession {
    fn session_id(&self) -> MicroVmSessionId {
        self.session.session_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let launch = Arc::clone(&self.launch);
        let mut acknowledgement = self.session.acknowledge(task);
        Box::pin(poll_fn(move |context| {
            if let Err(error) = launch.validate() {
                return Poll::Ready(Err(error));
            }
            match acknowledgement.as_mut().poll(context) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
                Poll::Ready(Ok(())) => Poll::Ready(launch.release()),
            }
        }))
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        self.session.next_event()
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move {
            let report = self.session.stop().await?;
            self.launch.release()?;
            Ok(report)
        })
    }
}

fn classify(status: LocalCheckStatus) -> BisectRunClassification {
    match status {
        LocalCheckStatus::Passed => BisectRunClassification::Mark(BisectVerdict::Good),
        LocalCheckStatus::Failed { exit_code } if exit_code == SKIP_EXIT_CODE => {
            BisectRunClassification::Mark(BisectVerdict::Skip)
        }
        LocalCheckStatus::Failed { exit_code } if (1..=LAST_BAD_EXIT_CODE).contains(&exit_code) => {
            BisectRunClassification::Mark(BisectVerdict::Bad)
        }
        LocalCheckStatus::Failed { exit_code } if exit_code < 0 => {
            BisectRunClassification::Stop(BisectRunStop::Signal { signal: -exit_code })
        }
        LocalCheckStatus::Failed { exit_code }
            if COMMAND_NOT_RUNNABLE_CODES.contains(&exit_code) =>
        {
            BisectRunClassification::Stop(BisectRunStop::CommandNotRunnable { exit_code })
        }
        LocalCheckStatus::Failed { exit_code } => {
            BisectRunClassification::Stop(BisectRunStop::ExitCode { exit_code })
        }
        LocalCheckStatus::TimedOut => BisectRunClassification::Stop(BisectRunStop::TimedOut),
        LocalCheckStatus::LaunchFailed { reason } | LocalCheckStatus::Unavailable { reason } => {
            BisectRunClassification::Stop(BisectRunStop::StartFailed { reason })
        }
        LocalCheckStatus::TeardownFailed { session_id, residue, .. } => {
            BisectRunClassification::Stop(BisectRunStop::StartFailed {
                reason: Error::MicroVmTeardown { session_id, residue }.to_string(),
            })
        }
    }
}

pub struct BisectRunCancellation {
    cancellation: watch::Receiver<bool>,
    ending: Option<watch::Receiver<bool>>,
}

impl BisectRunCancellation {
    pub fn channel() -> (watch::Sender<bool>, Arc<Self>) {
        let (sender, receiver) = watch::channel(false);
        (sender, Arc::new(Self { cancellation: receiver, ending: None }))
    }

    pub fn channel_until(ending: watch::Receiver<bool>) -> (watch::Sender<bool>, Arc<Self>) {
        let (sender, receiver) = watch::channel(false);
        (sender, Arc::new(Self { cancellation: receiver, ending: Some(ending) }))
    }
}

impl FlowProgress for BisectRunCancellation {
    fn cancel_requested(&self) -> bool {
        *self.cancellation.borrow()
            || self.cancellation.has_changed().is_err()
            || self.ending.as_ref().is_some_and(|ending| *ending.borrow())
    }

    fn cancelled<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let mut cancellation = self.cancellation.clone();
            let ending = self.ending.clone();
            let ended = async move {
                match ending {
                    Some(mut ending) => drop(ending.wait_for(|ending| *ending).await),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = async { drop(cancellation.wait_for(|cancelled| *cancelled).await) } => {}
                () = ended => {}
            }
        })
    }

    fn persist<'a>(
        &'a self,
        _execution: &'a shared_types::flow::FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

pub trait BisectRunProgress: Send + Sync {
    fn step_started(&self, _commit_oid: &str, _steps_left: Option<u32>) -> Result<(), Error> {
        Ok(())
    }

    fn step_finished(&self, _outcome: &BisectRunOutcome) -> Result<(), Error> {
        Ok(())
    }
}

pub struct NoopBisectRunProgress;

impl BisectRunProgress for NoopBisectRunProgress {}

pub struct BisectRunSetup<'a> {
    pub guest: &'a dyn LocalCheckGuest,
    pub repository_path: &'a str,
    pub command: &'a str,
    pub timeout_secs: u64,
    pub cancellation: Arc<dyn FlowProgress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BisectRunEnd {
    Finished(BisectState),
    Paused { state: BisectState, commit_oid: String },
    Cancelled(BisectState),
    Stopped { state: BisectState, reason: BisectRunStop, output_excerpt: String },
}

pub async fn run<Mutate, MutateFut, E>(
    setup: &BisectRunSetup<'_>,
    mut state: BisectState,
    progress: &dyn BisectRunProgress,
    mut mutate_step: Mutate,
) -> Result<BisectRunEnd, E>
where
    Mutate: FnMut(String, String, BisectVerdict) -> MutateFut,
    MutateFut: Future<Output = Result<BisectState, E>>,
    E: From<Error>,
{
    for bad in state.bad.clone() {
        if let BisectRunAdmission::Paused =
            admit_run_commit(setup.guest, setup.repository_path, &bad)?
        {
            return Ok(BisectRunEnd::Paused { state, commit_oid: bad });
        }
    }
    while matches!(state.phase, BisectPhase::Testing) {
        if setup.cancellation.cancel_requested() {
            return Ok(BisectRunEnd::Cancelled(state));
        }
        let Some(current) = state.current.clone() else {
            return Err(Error::Bisect { reason: BisectRejection::CommitMoved }.into());
        };
        progress.step_started(&current, state.steps_left)?;
        let outcome = step(
            setup.guest,
            setup.repository_path,
            &state.worktree_path,
            &current,
            setup.command,
            setup.timeout_secs,
            Some(Arc::clone(&setup.cancellation)),
        )
        .await?;
        if setup.cancellation.cancel_requested() {
            return Ok(BisectRunEnd::Cancelled(state));
        }
        match outcome {
            BisectRunStepResult::Paused => {
                return Ok(BisectRunEnd::Paused { state, commit_oid: current });
            }
            BisectRunStepResult::Cancelled => return Ok(BisectRunEnd::Cancelled(state)),
            BisectRunStepResult::Ran(step_outcome) => {
                progress.step_finished(&step_outcome)?;
                let BisectRunOutcome { classification, output_excerpt } = step_outcome;
                match classification {
                    BisectRunClassification::Stop(reason) => {
                        return Ok(BisectRunEnd::Stopped { state, reason, output_excerpt });
                    }
                    BisectRunClassification::Mark(verdict) => {
                        state = mutate_step(state.worktree_path.clone(), current, verdict).await?;
                    }
                }
            }
        }
    }
    if setup.cancellation.cancel_requested() {
        return Ok(BisectRunEnd::Cancelled(state));
    }
    Ok(BisectRunEnd::Finished(state))
}

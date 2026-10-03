use crate::{
    LeaseService, OwnedProcess, PublicationPermit, RepositoryLeaseFence, RepositoryLeasePermit,
    WorkerOutputReceiver, WorkerProcessLaunch, WorkerTiming, WorktreeHandle, start_owned_process,
};
use git_engine::{
    AgentWorktreeIdentity, create_agent_worktree, identify_agent_worktree, inspect_agent_worktree,
    remove_clean_agent_worktree, repository_identity,
};
use shared_errors::{AgentRunError, Error, LeaseError, Result, WorkerError};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunFailure, RunState,
    RunStepKind, RunStepState, WorktreeDisposition,
};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use store::{AGENT_RUN_PAGE_LIMIT, AgentRunRecord, SqlStore};
use tokio::sync::watch;

pub type AgentRunFuture<T> = Pin<Box<dyn Future<Output = Result<T>> + Send>>;

const INITIAL_ATTEMPT: u64 = 0;
const ATTEMPT_INCREMENT: u64 = 1;
const STEP_SEQUENCE_OFFSET: u64 = 1;
const UNASSIGNED_EVENT_SEQUENCE: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerLiveness {
    Alive,
    Exited,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunnerStopReport {
    pub confirmed: bool,
}

#[derive(Clone)]
pub struct RunHandle {
    pub run_id: AgentRunId,
    pub attempt: RunAttempt,
    process: Arc<OwnedProcess>,
    status: watch::Receiver<ProcessStatus>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcessStatus {
    Running,
    Stopped,
    Unconfirmed,
}

pub struct RunContext {
    pub run_id: AgentRunId,
    pub attempt: RunAttempt,
    pub worktree: AgentWorktreeIdentity,
    pub required_isolation: IsolationClass,
    pub lease_fence: RepositoryLeaseFence,
    pub repository_path: String,
    pub leased_root: PathBuf,
    pub worktree_handle: WorktreeHandle,
    pub owner: String,
    pub task: String,
    pub timing: WorkerTiming,
    pub launch: WorkerProcessLaunch,
}

pub trait AgentRunner: Send + Sync {
    fn isolation(&self) -> IsolationClass;
    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle>;
    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness>;
    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport>;
}

pub struct DirectProcessRunner {
    leases: Arc<LeaseService>,
}

impl DirectProcessRunner {
    pub fn new(leases: Arc<LeaseService>) -> Self {
        Self { leases }
    }
}

impl AgentRunner for DirectProcessRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::DirectProcess
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let leases = Arc::clone(&self.leases);
        Box::pin(async move {
            tokio::runtime::Handle::try_current().map_err(|_| runner_lost(context.run_id))?;
            if context.required_isolation != IsolationClass::DirectProcess {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: format!("{:?}", context.required_isolation),
                }));
            }
            let (process, output) = start_owned_process(
                leases,
                context.worktree_handle,
                &context.owner,
                &context.task,
                context.timing,
                context.launch,
            )
            .map_err(|error| match error {
                WorkerError::Lease(LeaseError::OccupiedByAgent { owner, task_id, .. })
                | WorkerError::Lease(LeaseError::RepositoryLeaseOccupied { owner, task_id }) => {
                    run_error(AgentRunError::LeaseOccupied { owner, task_id })
                }
                WorkerError::Lease(LeaseError::Capacity) => run_error(AgentRunError::Capacity),
                WorkerError::Lease(
                    LeaseError::Fenced | LeaseError::RepositoryLeaseFenced { .. },
                ) => run_error(AgentRunError::LeaseFenced {
                    run_id: context.run_id.to_hex(),
                    attempt: context.attempt.value(),
                }),
                _ => runner_lost(context.run_id),
            })?;
            let process = Arc::new(process);
            let (status, receiver) = watch::channel(ProcessStatus::Running);
            tokio::spawn(drain_output(output));
            let monitored = Arc::clone(&process);
            tokio::spawn(async move {
                let settled = if monitored.wait().await.is_ok() {
                    ProcessStatus::Stopped
                } else {
                    ProcessStatus::Unconfirmed
                };
                status.send_replace(settled);
            });
            Ok(RunHandle {
                run_id: context.run_id,
                attempt: context.attempt,
                process,
                status: receiver,
            })
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        let status = *handle.status.borrow();
        Box::pin(async move {
            Ok(match status {
                ProcessStatus::Running => RunnerLiveness::Alive,
                ProcessStatus::Stopped => RunnerLiveness::Exited,
                ProcessStatus::Unconfirmed => RunnerLiveness::Unknown,
            })
        })
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        let process = Arc::clone(&handle.process);
        let mut status = handle.status.clone();
        let run_id = handle.run_id;
        Box::pin(async move {
            process.cancel();
            while *status.borrow_and_update() == ProcessStatus::Running {
                status.changed().await.map_err(|_| stop_unconfirmed(run_id))?;
            }
            Ok(RunnerStopReport { confirmed: *status.borrow() == ProcessStatus::Stopped })
        })
    }
}

async fn drain_output(mut output: WorkerOutputReceiver) {
    while output.recv().await.is_some() {}
}

#[derive(Debug, Clone)]
pub enum RunTransition {
    Prepare { lease_id: String, fence: RepositoryLeaseFence, owner_instance_id: String },
    WorktreeCreated(AgentWorktreeIdentity),
    Started(IsolationClass),
    PauseRequested,
    Paused,
    Resume { lease_id: String, fence: RepositoryLeaseFence, owner_instance_id: String },
    CancelRequested,
    Cancelled,
    Completed,
    Failed(RunFailure),
    RecoveryBlocked(RunFailure),
    Requeued,
    Cleanup(WorktreeDisposition),
}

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
        (Preparing, RunTransition::Started(_)) => (Running, RunStepKind::RunnerStart),
        (Running, RunTransition::PauseRequested) => (Pausing, RunStepKind::Pause),
        (Pausing, RunTransition::Paused) => (Paused, RunStepKind::Stop),
        (Paused, RunTransition::Resume { .. }) => (Queued, RunStepKind::Admission),
        (
            Queued | Preparing | Running | Paused | RecoveryBlocked,
            RunTransition::CancelRequested,
        ) => (Cancelling, RunStepKind::Stop),
        (Cancelling, RunTransition::Cancelled) => (Cancelled, RunStepKind::Stop),
        (Running, RunTransition::Completed) => (Completed, RunStepKind::GuestExit),
        (
            Queued | Preparing | Running | Pausing | Paused | Cancelling | RecoveryBlocked,
            RunTransition::Failed(_),
        ) => (Failed, RunStepKind::Reconcile),
        (
            Queued | Preparing | Running | Pausing | Paused | Cancelling,
            RunTransition::RecoveryBlocked(_),
        ) => (RecoveryBlocked, RunStepKind::Reconcile),
        (RecoveryBlocked, RunTransition::RecoveryBlocked(_)) => {
            (RecoveryBlocked, RunStepKind::Reconcile)
        }
        (RecoveryBlocked, RunTransition::Requeued) => (Queued, RunStepKind::Reconcile),
        (Completed | Failed | Cancelled, RunTransition::Cleanup(_)) => {
            (from, RunStepKind::WorktreeCleanup)
        }
        _ => return Err(invalid_transition(from, transition)),
    };
    if now_ms < current.run.updated_at_ms {
        return Err(run_error(AgentRunError::InvalidRequest));
    }
    let mut next = current.clone();
    next.run.state = to;
    next.run.revision = current.run.revision.checked_add(1).ok_or_else(persistence)?;
    next.run.updated_at_ms = now_ms;
    match transition {
        RunTransition::Prepare { lease_id, fence, owner_instance_id } => {
            if lease_id.is_empty() || owner_instance_id.is_empty() {
                return Err(run_error(AgentRunError::InvalidRequest));
            }
            if next.run.attempt.value() == INITIAL_ATTEMPT {
                next.run.attempt = increment_attempt(next.run.attempt)?;
            }
            next.lease_id = Some(lease_id.clone());
            next.lease_fence = Some(fence.get());
            next.owner_instance_id = Some(owner_instance_id.clone());
        }
        RunTransition::WorktreeCreated(identity) => {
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
        }
        RunTransition::Started(isolation) => {
            if *isolation != next.run.required_isolation || next.run.worktree_id.is_none() {
                return Err(run_error(AgentRunError::IsolationUnavailable {
                    required: format!("{:?}", next.run.required_isolation),
                }));
            }
            next.run.actual_isolation = Some(*isolation);
        }
        RunTransition::Resume { lease_id, fence, owner_instance_id } => {
            if lease_id.is_empty() || owner_instance_id.is_empty() {
                return Err(run_error(AgentRunError::InvalidRequest));
            }
            next.run.attempt = increment_attempt(next.run.attempt)?;
            next.lease_id = Some(lease_id.clone());
            next.lease_fence = Some(fence.get());
            next.owner_instance_id = Some(owner_instance_id.clone());
            next.run.actual_isolation = None;
            next.run.failure = None;
        }
        RunTransition::Requeued => {
            next.run.attempt = increment_attempt(next.run.attempt)?;
            next.lease_id = None;
            next.lease_fence = None;
            next.owner_instance_id = None;
            next.run.failure = None;
        }
        RunTransition::Paused | RunTransition::Cancelled | RunTransition::Completed => {
            next.run.failure = None;
        }
        RunTransition::Failed(reason) | RunTransition::RecoveryBlocked(reason) => {
            next.run.failure = Some(*reason);
        }
        RunTransition::Cleanup(disposition) => {
            if !matches!(
                disposition,
                WorktreeDisposition::RetainedDirty
                    | WorktreeDisposition::RetainedUnknown
                    | WorktreeDisposition::CleanRemovable
                    | WorktreeDisposition::Removed
            ) {
                return Err(run_error(AgentRunError::InvalidRequest));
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
        state: if matches!(to, Failed | RecoveryBlocked) {
            RunStepState::Failed
        } else {
            RunStepState::Succeeded
        },
        started_at_ms: now_ms,
        finished_at_ms: Some(now_ms),
        failure: next.run.failure,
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
    StoppedAndFenced,
    Unknown,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileReport {
    pub examined: u64,
    pub blocked: u64,
    pub settled: u64,
}

pub struct RunLifecycle {
    store: Arc<SqlStore>,
    runner: Arc<dyn AgentRunner>,
}

impl RunLifecycle {
    pub fn new(store: Arc<SqlStore>, runner: Arc<dyn AgentRunner>) -> Self {
        Self { store, runner }
    }

    pub async fn transition(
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

    pub async fn create_worktree<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        repository_path: &str,
        leased_root: &Path,
        worktree_id: shared_types::WorktreeId,
        permit: &P,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if now_ms < current.run.updated_at_ms {
            return Err(run_error(AgentRunError::InvalidRequest));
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
        self.check_permit(&current, permit)?;
        let repository = repository_identity(repository_path)
            .map_err(|_| run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }))?;
        if repository != Path::new(&current.run.repository_id) {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        if permit.grant().record().worktree_path() != leased_root.join(run_id.to_hex()).as_path() {
            return Err(fenced(&current.run));
        }
        let identity = self.with_publication(&current, permit, || {
            create_agent_worktree(repository_path, leased_root, run_id, worktree_id)
        })?;
        self.transition(run_id, revision, RunTransition::WorktreeCreated(identity), now_ms).await
    }

    pub async fn recover_orphan<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        repository_path: &str,
        leased_root: &Path,
        permit: &P,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state != RunState::Preparing || current.run.worktree_id.is_some() {
            return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
        }
        self.check_reconcile_permit(&current, permit)?;
        let identity = self.with_publication(&current, permit, || {
            identify_agent_worktree(repository_path, leased_root, run_id)
        })?;
        if identity.repository_id != current.run.repository_id
            || permit.grant().record().worktree_path() != identity.canonical_path.as_path()
        {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        self.transition(run_id, revision, RunTransition::WorktreeCreated(identity), now_ms).await
    }

    pub async fn start<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        permit: &P,
        context: RunContext,
        now_ms: i64,
    ) -> Result<(AgentRunRecord, RunHandle)> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if now_ms < current.run.updated_at_ms {
            return Err(run_error(AgentRunError::InvalidRequest));
        }
        self.check_permit(&current, permit)?;
        if current.run.required_isolation != self.runner.isolation() {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: format!("{:?}", current.run.required_isolation),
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
            return Err(run_error(AgentRunError::InvalidRequest));
        }
        if context.worktree.repository_id != current.run.repository_id {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        self.inspect_worktree(&current, &context.repository_path, &context.leased_root, permit)?;
        let publication = permit.enter_publication().map_err(|_| fenced(&current.run))?;
        let first = publication.checkpoint();
        let started = match first {
            Ok(()) => self.runner.start(context).await,
            Err(_) => Err(fenced(&current.run)),
        };
        let checked = publication.checkpoint();
        let released = publication.release();
        let handle = started?;
        if checked.is_err() || released.is_err() {
            let report = self.runner.stop(&handle).await?;
            if !report.confirmed {
                return Err(stop_unconfirmed(run_id));
            }
            return Err(fenced(&current.run));
        }
        match self
            .transition(run_id, revision, RunTransition::Started(self.runner.isolation()), now_ms)
            .await
        {
            Ok(record) => Ok((record, handle)),
            Err(error) => {
                let report = self.stop_with_fence(&current, permit, &handle).await?;
                if !report.confirmed {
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
        let needs_stop_proof = matches!(
            current.run.state,
            RunState::Running | RunState::Cancelling | RunState::RecoveryBlocked
        ) || current.run.state == RunState::Preparing
            && current.run.worktree_id.is_some();
        let intent = if current.run.state == RunState::Cancelling {
            current
        } else {
            self.transition(run_id, revision, RunTransition::CancelRequested, now_ms).await?
        };
        if let Some(handle) = handle {
            self.check_handle(&intent, handle)?;
            let report = self.stop_with_fence(&intent, permit, handle).await?;
            if !report.confirmed {
                return self
                    .transition(
                        run_id,
                        intent.run.revision,
                        RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                        now_ms,
                    )
                    .await;
            }
        } else if needs_stop_proof {
            return self
                .transition(
                    run_id,
                    intent.run.revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await;
        }
        self.transition(run_id, intent.run.revision, RunTransition::Cancelled, now_ms).await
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
        let intent = if current.run.state == RunState::Pausing {
            current
        } else {
            self.transition(run_id, revision, RunTransition::PauseRequested, now_ms).await?
        };
        let handle = match handle {
            Some(handle) => handle,
            None => {
                return self
                    .transition(
                        run_id,
                        intent.run.revision,
                        RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                        now_ms,
                    )
                    .await;
            }
        };
        self.check_handle(&intent, handle)?;
        let report = self.stop_with_fence(&intent, permit, handle).await?;
        if !report.confirmed {
            return self
                .transition(
                    run_id,
                    intent.run.revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await;
        }
        self.transition(run_id, intent.run.revision, RunTransition::Paused, now_ms).await
    }

    pub async fn resume<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        repository_path: &str,
        leased_root: &Path,
        permit: &P,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        let current = self.store.get_agent_run(run_id).await?;
        if current.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if current.run.state != RunState::Paused {
            return Err(invalid_transition(
                current.run.state,
                &RunTransition::Resume {
                    lease_id: String::new(),
                    fence: permit.grant().record().fence(),
                    owner_instance_id: String::new(),
                },
            ));
        }
        self.check_reconcile_permit(&current, permit)?;
        self.inspect_worktree(&current, repository_path, leased_root, permit)?;
        self.transition(
            run_id,
            revision,
            RunTransition::Resume {
                lease_id: permit.grant().record().holder().lease_id().to_hex(),
                fence: permit.grant().record().fence(),
                owner_instance_id: permit.grant().record().holder().owner().to_owned(),
            },
            now_ms,
        )
        .await
    }

    pub async fn reconcile_one<P: RepositoryLeasePermit>(
        &self,
        current: AgentRunRecord,
        repository_path: &str,
        leased_root: &Path,
        permit: &P,
        observation: ReconcileObservation,
        now_ms: i64,
    ) -> Result<AgentRunRecord> {
        if matches!(current.run.state, RunState::Completed | RunState::Failed | RunState::Cancelled)
        {
            return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
        }
        if observation == ReconcileObservation::LiveOwner {
            return Ok(current);
        }
        self.check_reconcile_permit(&current, permit)?;
        if observation == ReconcileObservation::Unknown {
            if current.run.state == RunState::RecoveryBlocked {
                return Ok(current);
            }
            return self
                .transition(
                    current.run.run_id,
                    current.run.revision,
                    RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
                    now_ms,
                )
                .await;
        }
        if current.run.worktree_id.is_some() {
            if let Err(error) =
                self.inspect_worktree(&current, repository_path, leased_root, permit)
            {
                if matches!(
                    error,
                    Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } }
                ) {
                    let failed = self
                        .transition(
                            current.run.run_id,
                            current.run.revision,
                            RunTransition::Failed(RunFailure::WorktreeChanged),
                            now_ms,
                        )
                        .await?;
                    return self
                        .transition(
                            failed.run.run_id,
                            failed.run.revision,
                            RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                            now_ms,
                        )
                        .await;
                }
                return Err(error);
            }
        }
        let transition = match current.run.state {
            RunState::Cancelling => RunTransition::Cancelled,
            RunState::Queued | RunState::Paused | RunState::RecoveryBlocked => return Ok(current),
            RunState::Preparing | RunState::Running | RunState::Pausing => {
                RunTransition::Failed(RunFailure::RunnerLost)
            }
            RunState::Completed | RunState::Failed | RunState::Cancelled => {
                return Err(invalid_transition(current.run.state, &RunTransition::Requeued));
            }
        };
        self.transition(current.run.run_id, current.run.revision, transition, now_ms).await
    }

    pub async fn reconcile<P, F>(&self, mut authority: F, now_ms: i64) -> Result<ReconcileReport>
    where
        P: RepositoryLeasePermit,
        F: FnMut(
            &AgentRunRecord,
        ) -> Result<Option<(String, PathBuf, Arc<P>, ReconcileObservation)>>,
    {
        let mut cursor = None;
        let mut report = ReconcileReport::default();
        loop {
            let page =
                self.store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
            for record in page.rows {
                report.examined = report.examined.checked_add(1).ok_or_else(persistence)?;
                let settled = match authority(&record)? {
                    Some((repository_path, leased_root, permit, observation)) => {
                        self.reconcile_one(
                            record.clone(),
                            &repository_path,
                            &leased_root,
                            permit.as_ref(),
                            observation,
                            now_ms,
                        )
                        .await?
                    }
                    None => record.clone(),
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

    pub async fn cleanup<P: RepositoryLeasePermit>(
        &self,
        run_id: AgentRunId,
        revision: u64,
        repository_path: &str,
        leased_root: &Path,
        permit: &P,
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
        if !stop.confirmed {
            return Err(stop_unconfirmed(run_id));
        }
        self.check_terminal_permit(&current, permit)?;
        if now_ms < current.run.updated_at_ms {
            return Err(run_error(AgentRunError::InvalidRequest));
        }
        let identity = self.worktree_identity(&current)?;
        let inspection = self.with_publication(&current, permit, || {
            inspect_agent_worktree(repository_path, leased_root, &identity)
        });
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
            Ok(_) => {
                let pending = self
                    .transition(
                        run_id,
                        revision,
                        RunTransition::Cleanup(WorktreeDisposition::CleanRemovable),
                        now_ms,
                    )
                    .await?;
                self.with_publication(&pending, permit, || {
                    remove_clean_agent_worktree(repository_path, leased_root, &identity)
                })?;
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

    async fn stop_with_fence<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
        handle: &RunHandle,
    ) -> Result<RunnerStopReport> {
        let publication = permit.enter_publication().map_err(|_| fenced(&record.run))?;
        let first = publication.checkpoint();
        let stopped = match first {
            Ok(()) => self.runner.stop(handle).await,
            Err(_) => Err(fenced(&record.run)),
        };
        let checked = publication.checkpoint();
        let released = publication.release();
        let report = stopped?;
        checked.map_err(|_| fenced(&record.run))?;
        released.map_err(|_| fenced(&record.run))?;
        Ok(report)
    }

    fn with_publication<P: RepositoryLeasePermit, T>(
        &self,
        record: &AgentRunRecord,
        permit: &P,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let publication = permit.enter_publication().map_err(|_| fenced(&record.run))?;
        let first = publication.checkpoint();
        let result = match first {
            Ok(()) => operation(),
            Err(_) => Err(fenced(&record.run)),
        };
        let checked = publication.checkpoint();
        let released = publication.release();
        let value = result?;
        checked.map_err(|_| fenced(&record.run))?;
        released.map_err(|_| fenced(&record.run))?;
        Ok(value)
    }

    fn check_handle(&self, record: &AgentRunRecord, handle: &RunHandle) -> Result<()> {
        if record.run.run_id != handle.run_id || record.run.attempt != handle.attempt {
            return Err(run_error(AgentRunError::InvalidRequest));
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
            || record
                .run
                .worktree_path
                .as_deref()
                .is_some_and(|path| Path::new(path) != grant.record().worktree_path())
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
            || record
                .run
                .worktree_path
                .as_deref()
                .is_some_and(|path| Path::new(path) != grant.record().worktree_path())
        {
            return Err(fenced(&record.run));
        }
        Ok(())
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
            || record
                .run
                .worktree_path
                .as_deref()
                .is_some_and(|path| Path::new(path) != grant.record().worktree_path())
        {
            return Err(fenced(&record.run));
        }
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

    fn inspect_worktree<P: RepositoryLeasePermit>(
        &self,
        record: &AgentRunRecord,
        repository_path: &str,
        leased_root: &Path,
        permit: &P,
    ) -> Result<()> {
        let identity = self.worktree_identity(record)?;
        let inspection = self.with_publication(record, permit, || {
            inspect_agent_worktree(repository_path, leased_root, &identity)
        })?;
        if !inspection.identity_matches {
            return Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        Ok(())
    }
}

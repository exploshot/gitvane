use crate::jobs::{GitScheduler, MutationInterruption};
use crate::lease_gate::LeaseMutationAdmission;
use crate::mutations::MutationAdmission;
use crate::repository_lease_admin::{RepositoryLeaseState, inspect_live_repository_lease};
use crate::repository_scope::RepositoryScope;
use agents::{LeaseService, RunTransition, apply_run_transition};
use git_engine::{AgentWorktreeIdentity, inspect_agent_worktree};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunEvent, AgentRunId, AgentRunPage, AgentRunRequest, IsolationClass, RunAttempt,
    RunFailure, RunGroupId, RunKind, RunState, WorktreeDisposition,
    validate_agent_run_repository_path,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use store::{AGENT_RUN_PAGE_LIMIT, AgentRunRecord, SqlStore};

pub const DEFAULT_RUN_CAPACITY: usize = 4;
const FIRST_REVISION: u64 = 0;
const FIRST_ATTEMPT: u64 = 0;
const SCHEDULER_RESULT_MISSING: &str = "agent run scheduler returned no result";

pub struct RunServices {
    scope: Arc<RepositoryScope>,
    store: Arc<SqlStore>,
    scheduler: GitScheduler,
    leases: Arc<LeaseService>,
    capacity: usize,
    admission: Arc<Mutex<()>>,
    reconciled: AtomicBool,
}

impl RunServices {
    pub fn new(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
    ) -> Result<Self> {
        if capacity == 0 {
            return Err(run_error(AgentRunError::InvalidRequest));
        }
        Ok(Self {
            scope,
            store,
            scheduler,
            leases,
            capacity,
            admission: Arc::new(Mutex::new(())),
            reconciled: AtomicBool::new(false),
        })
    }

    pub async fn submit(&self, request: AgentRunRequest) -> Result<AgentRun> {
        if !self.reconciled.load(Ordering::Acquire) {
            return Err(persistence());
        }
        let request = AgentRunRequest::new(
            request.run_id,
            request.repository_path,
            request.kind,
            request.task_ref,
            request.required_isolation,
        )?;
        let required = match request.kind {
            RunKind::LocalTask => request.required_isolation,
            RunKind::Author | RunKind::Reviewer | RunKind::Conflict => IsolationClass::MicroVm,
        };
        if required != IsolationClass::DirectProcess {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: format!("{required:?}"),
            }));
        }
        let path = PathBuf::from(&request.repository_path);
        let admission = self.scope.admit(&path)?;
        let common = admission.common().to_path_buf();
        let repository_id = repository_id(admission.common())?;
        let scope = Arc::clone(&self.scope);
        let store = Arc::clone(&self.store);
        let leases = Arc::clone(&self.leases);
        let serial = Arc::clone(&self.admission);
        let capacity = self.capacity;
        self.scheduler
            .run_mutation(MutationInterruption::Unsupported, Some(common), None, move |job| {
                let _serial = serial.lock().map_err(|_| persistence())?;
                if let Some(existing) = existing_run(store.as_ref(), &request, &repository_id)? {
                    job.checkpoint()?;
                    scope.admit(&path)?;
                    return Ok(existing);
                }
                let admission = Arc::new(scope.admit(&path)?);
                let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
                let guard = gate.acquire(Arc::clone(&admission)).map_err(map_lease_conflict)?;
                let mut outcome = None;
                guard
                    .execute_with_publication(&mut |checkpoint| {
                        job.checkpoint()?;
                        checkpoint()?;
                        if has_unresolved_owner(store.as_ref(), &repository_id)? {
                            return Err(run_error(AgentRunError::LeaseFenced {
                                run_id: request.run_id.to_hex(),
                                attempt: FIRST_ATTEMPT,
                            }));
                        }
                        let active = count_active(store.as_ref())?;
                        if active >= capacity {
                            return Err(run_error(AgentRunError::Capacity));
                        }
                        let run_id = request.run_id;
                        let now = now_ms()?;
                        let record = AgentRunRecord {
                            run: AgentRun {
                                run_id,
                                run_group_id: RunGroupId::new(run_id.to_hex())?,
                                repository_id: repository_id.clone(),
                                worktree_id: None,
                                worktree_path: None,
                                kind: request.kind,
                                state: RunState::Queued,
                                required_isolation: required,
                                actual_isolation: None,
                                attempt: RunAttempt::new(FIRST_ATTEMPT),
                                revision: FIRST_REVISION,
                                disposition: WorktreeDisposition::None,
                                failure: None,
                                created_at_ms: now,
                                updated_at_ms: now,
                            },
                            task_ref: request.task_ref.clone(),
                            worktree_admin_identity: None,
                            lease_id: None,
                            lease_fence: None,
                            owner_instance_id: None,
                            ended_at_ms: None,
                        };
                        record.run.validate()?;
                        match block_on(store.insert_agent_run(record.clone())) {
                            Ok(()) => outcome = Some(record.run),
                            Err(error) => {
                                outcome = Some(
                                    match existing_run(store.as_ref(), &request, &repository_id)? {
                                        Some(existing) => existing,
                                        None => return Err(error),
                                    },
                                );
                            }
                        }
                        checkpoint()
                    })
                    .map_err(map_lease_conflict)?;
                outcome.ok_or_else(missing_result)
            })
            .await
    }

    pub async fn get(&self, run_id: AgentRunId) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        Ok(record.run)
    }

    pub async fn list(
        &self,
        repository_path: String,
        cursor: Option<String>,
        limit: u32,
    ) -> Result<AgentRunPage> {
        let repository_id = self.admit_path(&repository_path)?;
        self.store.list_agent_runs(repository_id, cursor, limit).await
    }

    pub async fn cancel(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        self.control(run_id, revision, Control::Cancel).await
    }

    pub async fn pause(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        self.control(run_id, revision, Control::Pause).await
    }

    pub async fn resume(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if record.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if record.run.state != RunState::Paused {
            return Err(invalid_transition(record.run.state, RunState::Queued));
        }
        if self.worktree_changed(&record) {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run_id.to_hex() }));
        }
        if record.owner_instance_id.is_some() {
            return Err(self.owner_conflict(&record)?);
        }
        Err(run_error(AgentRunError::IsolationUnavailable {
            required: format!("{:?}", record.run.required_isolation),
        }))
    }

    pub async fn events_since(
        &self,
        repository_path: String,
        sequence: u64,
    ) -> Result<Vec<AgentRunEvent>> {
        let repository_id = self.admit_path(&repository_path)?;
        self.store.agent_run_events_since(repository_id, sequence, AGENT_RUN_PAGE_LIMIT).await
    }

    pub async fn reconcile(&self) -> Result<agents::ReconcileReport> {
        let mut cursor = None;
        let mut report = agents::ReconcileReport::default();
        loop {
            let page =
                self.store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT).await?;
            for record in page.rows {
                report.examined = report.examined.checked_add(1).ok_or_else(persistence)?;
                let unavailable =
                    self.admit_record(&record).is_err() || self.worktree_changed(&record);
                let owner_live = if unavailable
                    || matches!(
                        record.run.state,
                        RunState::Queued | RunState::Paused | RunState::RecoveryBlocked
                    ) {
                    false
                } else {
                    self.owner_live(&record)?
                };
                let transition = if unavailable {
                    match record.run.state {
                        RunState::RecoveryBlocked
                            if record.run.failure == Some(RunFailure::WorktreeChanged) =>
                        {
                            None
                        }
                        RunState::RecoveryBlocked => {
                            Some(RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged))
                        }
                        RunState::Paused if record.owner_instance_id.is_some() => {
                            Some(RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged))
                        }
                        RunState::Queued | RunState::Paused => {
                            Some(RunTransition::Failed(RunFailure::WorktreeChanged))
                        }
                        _ => Some(RunTransition::RecoveryBlocked(RunFailure::WorktreeChanged)),
                    }
                } else {
                    match record.run.state {
                        RunState::Queued | RunState::Paused | RunState::RecoveryBlocked => None,
                        _ if owner_live => None,
                        _ => Some(RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed)),
                    }
                };
                let mut settled = match transition {
                    Some(transition) => {
                        let next =
                            transition_record_async(self.store.as_ref(), &record, transition)
                                .await?;
                        report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                        next
                    }
                    None => record.run,
                };
                if unavailable && settled.state == RunState::Failed && settled.worktree_id.is_some()
                {
                    let current = self.store.get_agent_run(settled.run_id).await?;
                    settled = transition_record_async(
                        self.store.as_ref(),
                        &current,
                        RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                    )
                    .await?;
                    report.settled = report.settled.checked_add(1).ok_or_else(persistence)?;
                }
                if settled.state == RunState::RecoveryBlocked {
                    report.blocked = report.blocked.checked_add(1).ok_or_else(persistence)?;
                }
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => {
                    self.reconciled.store(true, Ordering::Release);
                    return Ok(report);
                }
            }
        }
    }

    fn admit_path(&self, path: &str) -> Result<String> {
        validate_agent_run_repository_path(path)?;
        let admission = self.scope.admit(Path::new(path))?;
        repository_id(admission.common())
    }

    fn admit_record(&self, record: &AgentRunRecord) -> Result<()> {
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let admission = self.scope.admit(&path)?;
        if admission.common() != Path::new(&record.run.repository_id) {
            return Err(run_error(AgentRunError::WorktreeChanged {
                run_id: record.run.run_id.to_hex(),
            }));
        }
        Ok(())
    }

    fn worktree_changed(&self, record: &AgentRunRecord) -> bool {
        let (Some(worktree_id), Some(path), Some(admin)) = (
            record.run.worktree_id,
            record.run.worktree_path.as_deref(),
            record.worktree_admin_identity.as_deref(),
        ) else {
            return record.run.worktree_id.is_some();
        };
        let worktree = Path::new(path);
        let Some(root) = worktree.parent() else {
            return true;
        };
        let Ok(repository_path) =
            self.scope.admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))
        else {
            return true;
        };
        let Some(repository_path) = repository_path.to_str() else {
            return true;
        };
        let identity = AgentWorktreeIdentity {
            repository_id: record.run.repository_id.clone(),
            worktree_id,
            canonical_path: worktree.to_path_buf(),
            admin_identity: admin.to_owned(),
        };
        inspect_agent_worktree(repository_path, root, &identity).is_err()
    }

    fn owner_live(&self, record: &AgentRunRecord) -> Result<bool> {
        let (Some(lease_id), Some(fence), Some(owner)) =
            (record.lease_id.as_deref(), record.lease_fence, record.owner_instance_id.as_deref())
        else {
            return Ok(false);
        };
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let admission = Arc::new(self.scope.admit(&path)?);
        let lease = inspect_live_repository_lease(Arc::clone(&self.scope), admission)?;
        Ok(lease.is_some_and(|lease| {
            lease.lease_id == lease_id
                && lease.fence == fence
                && lease.owner == owner
                && lease.state == RepositoryLeaseState::Active
        }))
    }

    fn owner_conflict(&self, record: &AgentRunRecord) -> Result<Error> {
        if self.owner_live(record)? {
            return Ok(run_error(AgentRunError::LeaseOccupied {
                owner: record.owner_instance_id.clone().ok_or_else(persistence)?,
                task_id: record.task_ref.clone(),
            }));
        }
        Ok(run_error(AgentRunError::LeaseFenced {
            run_id: record.run.run_id.to_hex(),
            attempt: record.run.attempt.value(),
        }))
    }

    async fn control(
        &self,
        run_id: AgentRunId,
        revision: u64,
        action: Control,
    ) -> Result<AgentRun> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_record(&record)?;
        if record.run.revision != revision {
            return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
        }
        if matches!(
            (action, record.run.state),
            (Control::Cancel, RunState::Cancelled) | (Control::Pause, RunState::Paused)
        ) {
            return Ok(record.run);
        }
        if matches!(action, Control::Pause)
            && !matches!(record.run.state, RunState::Running | RunState::Pausing)
        {
            return Err(invalid_transition(record.run.state, RunState::Pausing));
        }
        if matches!(action, Control::Cancel)
            && matches!(record.run.state, RunState::Completed | RunState::Failed)
        {
            return Err(invalid_transition(record.run.state, RunState::Cancelling));
        }
        if !matches!(record.run.state, RunState::Queued | RunState::Paused) {
            return Err(self.owner_conflict(&record)?);
        }
        let path = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let common = PathBuf::from(&record.run.repository_id);
        let scope = Arc::clone(&self.scope);
        let store = Arc::clone(&self.store);
        let leases = Arc::clone(&self.leases);
        self.scheduler
            .run_mutation(MutationInterruption::Unsupported, Some(common), None, move |job| {
                let admission = Arc::new(scope.admit(&path)?);
                job.checkpoint()?;
                let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
                let guard = gate.acquire(admission).map_err(map_lease_conflict)?;
                let mut outcome = None;
                guard
                    .execute_with_publication(&mut |checkpoint| {
                        checkpoint()?;
                        outcome = Some(apply_control(store.as_ref(), run_id, revision, action)?);
                        checkpoint()
                    })
                    .map_err(map_lease_conflict)?;
                outcome.ok_or_else(missing_result)
            })
            .await
    }
}

#[derive(Clone, Copy)]
enum Control {
    Cancel,
    Pause,
}

fn apply_control(
    store: &SqlStore,
    run_id: AgentRunId,
    revision: u64,
    action: Control,
) -> Result<AgentRun> {
    let current = block_on(store.get_agent_run(run_id))?;
    if current.run.revision != revision {
        return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
    }
    if matches!(
        (action, current.run.state),
        (Control::Cancel, RunState::Cancelling) | (Control::Pause, RunState::Pausing)
    ) {
        return transition_record(
            store,
            &current,
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed),
        );
    }
    let intent = transition_record(
        store,
        &current,
        match action {
            Control::Cancel => RunTransition::CancelRequested,
            Control::Pause => RunTransition::PauseRequested,
        },
    )?;
    let intent_record = block_on(store.get_agent_run(run_id))?;
    if intent_record.run.revision != intent.revision {
        return Err(run_error(AgentRunError::RevisionConflict { run_id: run_id.to_hex() }));
    }
    let final_transition = match action {
        Control::Cancel if matches!(current.run.state, RunState::Queued | RunState::Paused) => {
            RunTransition::Cancelled
        }
        Control::Cancel | Control::Pause => {
            RunTransition::RecoveryBlocked(RunFailure::StopUnconfirmed)
        }
    };
    transition_record(store, &intent_record, final_transition)
}

fn transition_record(
    store: &SqlStore,
    record: &AgentRunRecord,
    transition: RunTransition,
) -> Result<AgentRun> {
    let now = now_ms()?.max(record.run.updated_at_ms);
    let (next, step) = apply_run_transition(record, &transition, now)?;
    block_on(store.transition_agent_run(record.run.run_id, record.run.revision, next, step))
}

async fn transition_record_async(
    store: &SqlStore,
    record: &AgentRunRecord,
    transition: RunTransition,
) -> Result<AgentRun> {
    let now = now_ms()?.max(record.run.updated_at_ms);
    let (next, step) = apply_run_transition(record, &transition, now)?;
    store.transition_agent_run(record.run.run_id, record.run.revision, next, step).await
}

fn count_active(store: &SqlStore) -> Result<usize> {
    let mut cursor = None;
    let mut count = 0usize;
    loop {
        let page = block_on(store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT))?;
        count = count.checked_add(page.rows.len()).ok_or_else(persistence)?;
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(count),
        }
    }
}

fn has_unresolved_owner(store: &SqlStore, repository_id: &str) -> Result<bool> {
    let mut cursor = None;
    loop {
        let page = block_on(store.list_agent_runs_for_reconcile(cursor, AGENT_RUN_PAGE_LIMIT))?;
        if page.rows.iter().any(|record| {
            record.run.repository_id == repository_id && record.owner_instance_id.is_some()
        }) {
            return Ok(true);
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(false),
        }
    }
}

fn existing_run(
    store: &SqlStore,
    request: &AgentRunRequest,
    repository_id: &str,
) -> Result<Option<AgentRun>> {
    match block_on(store.get_agent_run(request.run_id)) {
        Ok(record) => {
            if record.run.repository_id != repository_id
                || record.run.kind != request.kind
                || record.task_ref != request.task_ref
                || record.run.required_isolation != request.required_isolation
            {
                return Err(run_error(AgentRunError::InvalidRequest));
            }
            Ok(Some(record.run))
        }
        Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn repository_id(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| run_error(AgentRunError::InvalidRequest))
}

fn now_ms() -> Result<i64> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| persistence())?;
    i64::try_from(elapsed.as_millis()).map_err(|_| persistence())
}

fn block_on<T>(future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Handle::try_current().map_err(|_| persistence())?.block_on(future)
}

fn run_error(reason: AgentRunError) -> Error {
    Error::AgentRun { reason }
}

fn invalid_transition(from: RunState, to: RunState) -> Error {
    run_error(AgentRunError::InvalidTransition { from: format!("{from:?}"), to: format!("{to:?}") })
}

fn persistence() -> Error {
    run_error(AgentRunError::Persistence)
}

fn missing_result() -> Error {
    Error::Ipc { detail: SCHEDULER_RESULT_MISSING.to_owned() }
}

fn map_lease_conflict(error: Error) -> Error {
    match error {
        Error::WorktreeOccupiedByAgent { owner, task_id, .. } => {
            run_error(AgentRunError::LeaseOccupied { owner, task_id })
        }
        other => other,
    }
}

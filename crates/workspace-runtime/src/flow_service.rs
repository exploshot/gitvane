use shared_errors::{Error, FlowRejection, MultiplanRejection, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowNodeState, FlowNodeType, FlowPackage,
};
use shared_types::multiplan::{MultiplanApprovalState, MultiplanPrStatus};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
#[cfg(feature = "test-support")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
#[cfg(feature = "test-support")]
use tokio::sync::Notify;
use tokio::sync::{oneshot, watch};

use crate::flow_execution::{self, FlowNodeRunner, FlowProgress};
use crate::flow_remote::FlowOperation;
use crate::flows;

const REMOTE_FLOW_DISCONNECTED: &str = "remote flow admission receiver disconnected";
const REMOTE_FLOW_FAILED: &str = "remote flow execution failed";

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn now_ms() -> Result<i64> {
    crate::unix_millis::now().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))
}

fn successful_multiplan_build(execution: &FlowExecution) -> bool {
    let latest_stage_event = |kind| {
        execution.events.iter().rev().find(|event| {
            execution
                .definition
                .nodes
                .iter()
                .any(|node| node.id == event.node_id && node.kind == kind)
        })
    };
    let Some(author) = latest_stage_event(FlowNodeType::AgentsRun) else {
        return false;
    };
    if author.state != FlowNodeState::Completed
        || author.outcome.as_deref() != Some(flow_execution::OUTCOME_COMPLETED)
    {
        return false;
    }
    for (kind, outcome) in [
        (FlowNodeType::AgentsReview, flow_execution::OUTCOME_ACCEPTED),
        (FlowNodeType::DeliveryHarvest, flow_execution::OUTCOME_COMPLETED),
        (FlowNodeType::DeliveryIntegrate, flow_execution::OUTCOME_PASSED),
    ] {
        let Some(event) = latest_stage_event(kind) else {
            continue;
        };
        if event.sequence < author.sequence {
            continue;
        }
        if kind == FlowNodeType::DeliveryIntegrate
            && event.node_id == execution.current_node_id
            && flow_execution::delivery_approved(execution)
        {
            continue;
        }
        if !matches!(event.state, FlowNodeState::Completed | FlowNodeState::Waiting)
            || event.outcome.as_deref() != Some(outcome)
        {
            return false;
        }
    }
    true
}

fn multiplan_status(execution: &FlowExecution) -> MultiplanPrStatus {
    let integrated = execution.definition.nodes.iter().any(|node| {
        node.kind == FlowNodeType::DeliveryIntegrate
            && execution
                .nodes
                .iter()
                .any(|entry| entry.node_id == node.id && entry.state == FlowNodeState::Completed)
    });
    if integrated {
        return MultiplanPrStatus::Merged;
    }
    match execution.state {
        FlowExecutionState::WaitingDelivery | FlowExecutionState::Completed
            if successful_multiplan_build(execution) =>
        {
            MultiplanPrStatus::ReadyMerge
        }
        FlowExecutionState::WaitingDelivery | FlowExecutionState::Completed => {
            MultiplanPrStatus::NeedsFix
        }
        FlowExecutionState::Running
        | FlowExecutionState::WaitingReview
        | FlowExecutionState::WaitingGateRetry => MultiplanPrStatus::InProgress,
        FlowExecutionState::Interrupted
        | FlowExecutionState::Rejected
        | FlowExecutionState::Stopped
        | FlowExecutionState::NeedsAttention
        | FlowExecutionState::Unavailable => MultiplanPrStatus::NotStarted,
    }
}

async fn persist_execution(
    store: &store::SqlStore,
    execution: FlowExecution,
    expected_revision: u64,
) -> Result<FlowExecution> {
    let driver = active_driver(&execution.id)?;
    let _publication = match &driver {
        Some(driver) => Some(driver.publication.lock().await),
        None => None,
    };
    if driver.as_ref().is_some_and(|driver| *driver.cancellation.borrow())
        && !matches!(execution.state, FlowExecutionState::Stopped | FlowExecutionState::Unavailable)
    {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    let saved = if execution.package.multiplan_approval.is_some() {
        let status = multiplan_status(&execution);
        store.update_multiplan_flow_execution(execution, expected_revision, status).await?
    } else {
        store.update_flow_execution(execution, expected_revision).await?
    };
    if let Some(driver) = &driver {
        driver.publish(&saved)?;
    }
    Ok(saved)
}

fn multiplan_revision(store: &store::SqlStore, package: &FlowPackage) -> Result<Option<i64>> {
    let Some(gate) = &package.multiplan_approval else {
        return Ok(None);
    };
    let snapshot = store::load_multiplan(store, &gate.multiplan_id)?
        .ok_or(Error::Multiplan { reason: MultiplanRejection::NotFound })?;
    crate::multiplan::approval_gate(&snapshot, gate)?;
    Ok(Some(snapshot.multiplan.revision))
}

pub struct FlowService {
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    admission: Option<Arc<RemoteAdmission>>,
    #[cfg(feature = "test-support")]
    checkpoint_barrier: Option<Arc<FlowCheckpointBarrier>>,
}

struct RemoteAdmission {
    sender: Mutex<Option<oneshot::Sender<Result<FlowExecution>>>>,
}

impl RemoteAdmission {
    fn complete(&self, result: Result<FlowExecution>) -> Result<()> {
        let sender =
            self.sender.lock().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?.take();
        if let Some(sender) = sender
            && sender.send(result).is_err()
        {
            tracing::debug!("{REMOTE_FLOW_DISCONNECTED}");
        }
        Ok(())
    }
}

#[cfg(feature = "test-support")]
pub struct FlowCheckpointBarrier {
    pub published: Notify,
    pub release: Notify,
    pub decision_waiting: Notify,
    pub pause_published: AtomicBool,
    pub decision_registered: Notify,
    pub release_decision: Notify,
    pub pause_registered_decision: AtomicBool,
    pub decision_blocked: Notify,
}

struct Driver {
    cancellation: watch::Sender<bool>,
    finished: watch::Sender<Option<bool>>,
    publication: Arc<tokio::sync::Mutex<()>>,
    lock: Mutex<Option<store::FlowExecutionDriverLock>>,
    persisted: Mutex<Option<(u64, FlowExecutionState)>>,
}

impl Driver {
    fn publish(&self, execution: &FlowExecution) -> Result<()> {
        *self.persisted.lock().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))? =
            Some((execution.revision, execution.state));
        Ok(())
    }
}

struct DriverGuard {
    driver: Arc<Driver>,
    acknowledged: bool,
}

impl DriverGuard {
    fn acknowledge<T>(&mut self, result: &Result<T>) {
        self.acknowledged = result.is_ok()
            || matches!(result, Err(Error::Flow { reason: FlowRejection::ExecutionChanged }));
    }
}

impl Drop for DriverGuard {
    fn drop(&mut self) {
        self.driver.finished.send_replace(Some(self.acknowledged));
    }
}

fn drivers() -> &'static Mutex<HashMap<String, Weak<Driver>>> {
    static DRIVERS: OnceLock<Mutex<HashMap<String, Weak<Driver>>>> = OnceLock::new();
    DRIVERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_driver(id: &str, lock: store::FlowExecutionDriverLock) -> Result<DriverGuard> {
    let mut entries =
        drivers().lock().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?;
    entries.retain(|_, driver| driver.strong_count() > 0);
    if entries.get(id).and_then(Weak::upgrade).is_some() {
        return Err(rejected(FlowRejection::ExecutionUnavailable));
    }
    let (cancellation, _) = watch::channel(false);
    let (finished, _) = watch::channel(None);
    let driver = Arc::new(Driver {
        cancellation,
        finished,
        publication: Arc::new(tokio::sync::Mutex::new(())),
        lock: Mutex::new(Some(lock)),
        persisted: Mutex::new(None),
    });
    entries.insert(id.to_owned(), Arc::downgrade(&driver));
    Ok(DriverGuard { driver, acknowledged: false })
}

fn active_driver(id: &str) -> Result<Option<Arc<Driver>>> {
    let entries = drivers().lock().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?;
    Ok(entries.get(id).and_then(Weak::upgrade))
}

struct StoreProgress {
    store: Arc<store::SqlStore>,
    revision: tokio::sync::Mutex<u64>,
    cancellation: watch::Receiver<bool>,
    runner: Arc<dyn FlowNodeRunner>,
    repository_path: String,
    admission: Option<Arc<RemoteAdmission>>,
}

impl StoreProgress {
    fn new(
        store: Arc<store::SqlStore>,
        revision: u64,
        driver: &DriverGuard,
        runner: Arc<dyn FlowNodeRunner>,
        repository_path: String,
        admission: Option<Arc<RemoteAdmission>>,
    ) -> Self {
        Self {
            store,
            revision: tokio::sync::Mutex::new(revision),
            cancellation: driver.driver.cancellation.subscribe(),
            runner,
            repository_path,
            admission,
        }
    }
}

impl FlowProgress for StoreProgress {
    fn cancel_requested(&self) -> bool {
        *self.cancellation.borrow() || self.runner.cancel_requested()
    }

    fn ensure_active(&self) -> Result<()> {
        if *self.cancellation.borrow() {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        self.runner.admit_repository(&self.repository_path)
    }

    fn cancelled<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let mut cancellation = self.cancellation.clone();
            tokio::select! {
                _ = self.runner.revoked() => {}
                _ = async {
                    loop {
                        let requested = *cancellation.borrow_and_update();
                        if requested {
                            break;
                        }
                        if cancellation.changed().await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
        })
    }

    fn persist<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let mut revision = self.revision.lock().await;
            self.ensure_active()?;
            persist_execution(&self.store, execution.clone(), *revision).await?;
            *revision = execution.revision;
            if let Some(admission) = &self.admission {
                admission.complete(Ok(execution.clone()))?;
            }
            Ok(())
        })
    }
}

impl FlowService {
    pub fn new(store: Arc<store::SqlStore>, runner: Arc<dyn FlowNodeRunner>) -> Self {
        Self {
            store,
            runner,
            admission: None,
            #[cfg(feature = "test-support")]
            checkpoint_barrier: None,
        }
    }

    async fn detached(&self, operation: FlowOperation) -> Result<FlowExecution> {
        let (sender, receiver) = oneshot::channel();
        let admission = Arc::new(RemoteAdmission { sender: Mutex::new(Some(sender)) });
        let service = Self {
            store: Arc::clone(&self.store),
            runner: Arc::clone(&self.runner),
            admission: Some(Arc::clone(&admission)),
            #[cfg(feature = "test-support")]
            checkpoint_barrier: self.checkpoint_barrier.clone(),
        };
        tokio::spawn(async move {
            let result = match operation {
                FlowOperation::Start { flow_id, version, package, definition } => {
                    service.start_with_definition(flow_id, version, package, definition).await
                }
                FlowOperation::Approve { id, expected_revision } => {
                    service.approve(id, expected_revision).await
                }
                FlowOperation::Reject { id, expected_revision } => {
                    service.reject(id, expected_revision).await
                }
                FlowOperation::Resume { id, expected_revision } => {
                    service.resume(id, expected_revision).await
                }
                FlowOperation::Stop { id, expected_revision } => {
                    service.stop(id, expected_revision).await
                }
                _ => Err(rejected(FlowRejection::Checkpoint)),
            };
            if let Err(error) = &result {
                tracing::error!(%error, "{REMOTE_FLOW_FAILED}");
            }
            if let Err(error) = admission.complete(result) {
                tracing::error!(%error, "{REMOTE_FLOW_FAILED}");
            }
        });
        receiver.await.map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?
    }

    pub async fn start_remote(
        &self,
        flow_id: String,
        version: u32,
        package: FlowPackage,
        definition: Option<Box<FlowDefinition>>,
    ) -> Result<FlowExecution> {
        self.detached(FlowOperation::Start { flow_id, version, package, definition }).await
    }

    pub async fn approve_remote(
        &self,
        id: String,
        expected_revision: u64,
    ) -> Result<FlowExecution> {
        self.detached(FlowOperation::Approve { id, expected_revision }).await
    }

    pub async fn reject_remote(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        self.detached(FlowOperation::Reject { id, expected_revision }).await
    }

    pub async fn resume_remote(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        self.detached(FlowOperation::Resume { id, expected_revision }).await
    }

    pub async fn stop_remote(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        self.detached(FlowOperation::Stop { id, expected_revision }).await
    }

    fn publish_admission(&self, execution: &FlowExecution) -> Result<()> {
        if let Some(admission) = &self.admission {
            admission.complete(Ok(execution.clone()))?;
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn with_checkpoint_barrier_for_test(mut self, barrier: Arc<FlowCheckpointBarrier>) -> Self {
        self.checkpoint_barrier = Some(barrier);
        self
    }

    #[cfg(all(feature = "test-support", unix))]
    pub fn duplicate_active_driver_descriptor_for_test(id: &str) -> Result<std::os::fd::OwnedFd> {
        let driver =
            active_driver(id)?.ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
        let held = driver.lock.lock().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?;
        held.as_ref()
            .ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?
            .duplicate_descriptor_for_test()
    }

    #[cfg(feature = "test-support")]
    async fn pause_published_checkpoint(&self, execution: &FlowExecution, driven: &Result<()>) {
        if driven.is_ok()
            && matches!(
                execution.state,
                FlowExecutionState::WaitingReview
                    | FlowExecutionState::WaitingDelivery
                    | FlowExecutionState::WaitingGateRetry
            )
            && let Some(barrier) = &self.checkpoint_barrier
            && barrier.pause_published.swap(false, Ordering::AcqRel)
        {
            barrier.published.notify_one();
            barrier.release.notified().await;
        }
    }

    #[cfg(feature = "test-support")]
    async fn pause_registered_decision(&self) {
        if let Some(barrier) = &self.checkpoint_barrier
            && barrier.pause_registered_decision.swap(false, Ordering::AcqRel)
        {
            barrier.decision_registered.notify_one();
            barrier.release_decision.notified().await;
        }
    }

    async fn unavailable_execution(&self, id: String, cause: &Error) -> Result<FlowExecution> {
        let mut execution = self.store.get_flow_execution(id).await?;
        if execution.state == FlowExecutionState::Unavailable {
            return Ok(execution);
        }
        let expected_revision = execution.revision;
        flow_execution::unavailable_because(&mut execution, cause, now_ms()?)?;
        persist_execution(&self.store, execution, expected_revision).await
    }

    async fn settle_drive(
        &self,
        execution: FlowExecution,
        driven: Result<()>,
    ) -> Result<FlowExecution> {
        let execution = match driven {
            Ok(()) => execution,
            Err(
                error
                @ (Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotFound { .. }),
            ) => self.unavailable_execution(execution.id, &error).await?,
            Err(error @ Error::Flow { reason: FlowRejection::ExecutionChanged }) => {
                if self.runner.cancel_requested() {
                    self.unavailable_execution(execution.id, &error).await?
                } else {
                    match self.runner.admit_repository(&execution.package.repository_path) {
                        Ok(()) => return Err(rejected(FlowRejection::ExecutionChanged)),
                        Err(
                            cause @ (Error::RepositoryPathUnavailable { .. }
                            | Error::RepositoryNotFound { .. }
                            | Error::RepositoryNotInSession { .. }
                            | Error::RemoteGrantRevoked),
                        ) => self.unavailable_execution(execution.id, &cause).await?,
                        Err(error) => return Err(error),
                    }
                }
            }
            Err(error) if self.admission.is_some() => {
                tracing::error!(%error, execution_id = %execution.id, "{REMOTE_FLOW_FAILED}");
                let persisted = self.store.get_flow_execution(execution.id).await?;
                if persisted.state == FlowExecutionState::Running {
                    self.unavailable_execution(persisted.id, &error).await?
                } else {
                    return Err(error);
                }
            }
            Err(error) => {
                let unavailable = self.unavailable_execution(execution.id, &error).await?;
                self.runner.settle_local_tasks(&unavailable).await?;
                return Err(error);
            }
        };
        self.runner.settle_local_tasks(&execution).await?;
        Ok(execution)
    }

    pub async fn start(
        &self,
        flow_id: String,
        version: u32,
        package: FlowPackage,
    ) -> Result<FlowExecution> {
        self.start_with_definition(flow_id, version, package, None).await
    }

    async fn start_with_definition(
        &self,
        flow_id: String,
        version: u32,
        package: FlowPackage,
        definition: Option<Box<FlowDefinition>>,
    ) -> Result<FlowExecution> {
        if definition.as_ref().is_some_and(|definition| definition.id != flow_id) {
            return Err(rejected(FlowRejection::Identity));
        }
        if version == flows::BUILTIN_FLOW_VERSION
            && definition.as_ref().is_some_and(|definition| {
                definition.id == flows::BUILTIN_FLOW_ID
                    && definition.as_ref() != &flows::built_in_definition()
            })
        {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        self.store.ensure_schema_compatible().await?;
        reconcile_running(self.store.as_ref()).await?;
        if let Some(gate) = &package.multiplan_approval {
            reconcile_multiplan_builds(self.store.as_ref(), &gate.multiplan_id).await?;
        }
        let expected_multiplan_revision = multiplan_revision(self.store.as_ref(), &package)?;
        crate::multiplan::require_flow_package(self.store.as_ref(), &package).await?;
        let repository_missing = match self.runner.admit_repository(&package.repository_path) {
            Ok(()) => false,
            Err(Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotFound { .. }) => true,
            Err(error) => return Err(error),
        };
        let synchronize = definition.is_some();
        let definition = match definition {
            Some(definition) => *definition,
            None => {
                flows::ensure_builtin(self.store.as_ref()).await?;
                let record = self.store.get_flow(flow_id).await?;
                if record.summary.archived {
                    return Err(rejected(FlowRejection::Checkpoint));
                }
                record
                    .versions
                    .into_iter()
                    .find(|entry| entry.number == version)
                    .ok_or_else(|| rejected(FlowRejection::VersionNotFound))?
                    .definition
            }
        };
        let id = AgentRunId::generate()?.to_hex();
        let lock = self
            .store
            .try_lock_flow_execution_driver(&id)?
            .ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
        let mut driver = register_driver(&id, lock)?;
        let mut execution = flow_execution::start(id, version, definition, package, now_ms()?)?;
        if repository_missing {
            flow_execution::unavailable(&mut execution, now_ms()?)?;
        }
        execution = match expected_multiplan_revision {
            Some(revision) => {
                self.store
                    .admit_multiplan_flow_execution(
                        execution,
                        revision,
                        synchronize,
                        flows::validate,
                    )
                    .await?
            }
            None => {
                self.store.admit_flow_execution(execution, synchronize, flows::validate).await?
            }
        };
        driver.driver.publish(&execution)?;
        self.publish_admission(&execution)?;
        if repository_missing {
            driver.acknowledge(&Ok(()));
            return Ok(execution);
        }
        let progress = StoreProgress::new(
            Arc::clone(&self.store),
            execution.revision,
            &driver,
            Arc::clone(&self.runner),
            execution.package.repository_path.clone(),
            self.admission.clone(),
        );
        let driven = flow_execution::drive_with_progress(
            self.runner.as_ref(),
            &progress,
            &mut execution,
            now_ms()?,
        )
        .await;
        #[cfg(feature = "test-support")]
        self.pause_published_checkpoint(&execution, &driven).await;
        let settled = self.settle_drive(execution, driven).await;
        driver.acknowledge(&settled);
        drop(driver);
        settled
    }

    pub async fn get(&self, id: String) -> Result<FlowExecution> {
        reconcile_execution(self.store.as_ref(), id).await
    }

    pub async fn list(&self, flow_id: String) -> Result<Vec<FlowExecution>> {
        list_flow_executions(self.store.as_ref(), flow_id).await
    }

    async fn claim(
        &self,
        id: String,
        expected_revision: u64,
        approved: bool,
    ) -> Result<(FlowExecution, bool)> {
        let execution = self.store.get_flow_execution(id).await?;
        if execution.revision != expected_revision {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        if !matches!(
            execution.state,
            FlowExecutionState::WaitingReview
                | FlowExecutionState::WaitingDelivery
                | FlowExecutionState::WaitingGateRetry
        ) {
            return Err(rejected(FlowRejection::Checkpoint));
        }
        let previous_state = execution.state;
        let mut claimed = execution;
        let review_decided = claimed.state == FlowExecutionState::WaitingReview;
        if review_decided {
            flow_execution::decide_review(&mut claimed, approved, now_ms()?)?;
        } else if !approved {
            flow_execution::reject_delivery(&mut claimed, now_ms()?)?;
        } else {
            if claimed.state == FlowExecutionState::WaitingDelivery {
                flow_execution::record_delivery_approval(&mut claimed, now_ms()?)?;
            }
            claimed.state = FlowExecutionState::Running;
            if previous_state == FlowExecutionState::WaitingGateRetry {
                claimed.revision = claimed
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| rejected(FlowRejection::ExecutionChanged))?;
            }
            claimed.updated_at_ms = now_ms()?;
        }
        persist_execution(&self.store, claimed.clone(), expected_revision).await?;
        self.publish_admission(&claimed)?;
        if !review_decided && claimed.state != FlowExecutionState::Rejected {
            claimed.state = previous_state;
        }
        Ok((claimed, review_decided))
    }

    async fn lock_checkpoint_driver(
        &self,
        id: &str,
        current: &FlowExecution,
    ) -> Result<store::FlowExecutionDriverLock> {
        let waiting = matches!(
            current.state,
            FlowExecutionState::WaitingReview
                | FlowExecutionState::WaitingDelivery
                | FlowExecutionState::WaitingGateRetry
        );
        let active = if waiting { active_driver(id)? } else { None };
        match self.store.try_lock_flow_execution_driver(id)? {
            Some(lock) => {
                drop(active);
                Ok(lock)
            }
            None if waiting => {
                #[cfg(feature = "test-support")]
                if let Some(barrier) = &self.checkpoint_barrier {
                    barrier.decision_waiting.notify_one();
                    barrier.decision_blocked.notify_one();
                }
                if let Some(driver) = active {
                    let mut finished = driver.finished.subscribe();
                    drop(driver);
                    loop {
                        match *finished.borrow_and_update() {
                            Some(true) => break,
                            Some(false) => {
                                return Err(rejected(FlowRejection::ExecutionUnavailable));
                            }
                            None => {}
                        }
                        finished
                            .changed()
                            .await
                            .map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?;
                    }
                }
                self.store.wait_for_flow_execution_driver_lock(id.to_owned()).await
            }
            None => Err(rejected(FlowRejection::Checkpoint)),
        }
    }

    async fn lock_checkpoint_decision(&self, id: &str) -> Result<store::FlowExecutionDecisionLock> {
        match self.store.try_lock_flow_execution_decision(id)? {
            Some(lock) => Ok(lock),
            None => {
                #[cfg(feature = "test-support")]
                if let Some(barrier) = &self.checkpoint_barrier {
                    barrier.decision_blocked.notify_one();
                }
                self.store.wait_for_flow_execution_decision_lock(id.to_owned()).await
            }
        }
    }

    pub async fn approve(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        let decision = self.lock_checkpoint_decision(&id).await?;
        let current = self.get(id.clone()).await?;
        if matches!(
            current.state,
            FlowExecutionState::Interrupted | FlowExecutionState::Unavailable
        ) {
            drop(decision);
            return self.resume(id, expected_revision).await;
        }
        let lock = self.lock_checkpoint_driver(&id, &current).await?;
        self.approve_with_driver_lock(id, expected_revision, lock, Some(decision)).await
    }

    #[cfg(feature = "test-support")]
    pub async fn approve_with_driver_lock_for_test(
        &self,
        id: String,
        expected_revision: u64,
        lock: store::FlowExecutionDriverLock,
    ) -> Result<FlowExecution> {
        self.approve_with_driver_lock(id, expected_revision, lock, None).await
    }

    async fn approve_with_driver_lock(
        &self,
        id: String,
        expected_revision: u64,
        lock: store::FlowExecutionDriverLock,
        decision: Option<store::FlowExecutionDecisionLock>,
    ) -> Result<FlowExecution> {
        let mut driver = register_driver(&id, lock)?;
        #[cfg(feature = "test-support")]
        self.pause_registered_decision().await;
        let pending = self.store.get_flow_execution(id.clone()).await?;
        if pending.revision != expected_revision {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        driver.driver.publish(&pending)?;
        if !matches!(
            pending.state,
            FlowExecutionState::WaitingReview
                | FlowExecutionState::WaitingDelivery
                | FlowExecutionState::WaitingGateRetry
        ) {
            return Err(rejected(FlowRejection::Checkpoint));
        }
        if pending.package.multiplan_approval.is_some() {
            crate::multiplan::require_bound_flow_package(self.store.as_ref(), &pending.package)
                .await?;
        }
        match self.runner.admit_repository(&pending.package.repository_path) {
            Ok(()) => {}
            Err(
                error
                @ (Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotFound { .. }),
            ) => {
                return self.unavailable_execution(id, &error).await;
            }
            Err(error) => return Err(error),
        }
        let (mut execution, review_decided) = self.claim(id, expected_revision, true).await?;
        drop(decision);
        let progress = StoreProgress::new(
            Arc::clone(&self.store),
            execution.revision,
            &driver,
            Arc::clone(&self.runner),
            execution.package.repository_path.clone(),
            self.admission.clone(),
        );
        let driven = if review_decided {
            flow_execution::drive_with_progress(
                self.runner.as_ref(),
                &progress,
                &mut execution,
                now_ms()?,
            )
            .await
        } else {
            flow_execution::approve_with_progress(
                self.runner.as_ref(),
                &progress,
                &mut execution,
                now_ms()?,
            )
            .await
        };
        #[cfg(feature = "test-support")]
        self.pause_published_checkpoint(&execution, &driven).await;
        let settled = self.settle_drive(execution, driven).await;
        driver.acknowledge(&settled);
        settled
    }

    pub async fn reject(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        let decision = self.lock_checkpoint_decision(&id).await?;
        let current = self.store.get_flow_execution(id.clone()).await?;
        let lock = self.lock_checkpoint_driver(&id, &current).await?;
        let mut driver = register_driver(&id, lock)?;
        let (mut execution, _) = self.claim(id, expected_revision, false).await?;
        drop(decision);
        let progress = StoreProgress::new(
            Arc::clone(&self.store),
            execution.revision,
            &driver,
            Arc::clone(&self.runner),
            execution.package.repository_path.clone(),
            self.admission.clone(),
        );
        let driven = if execution.state == FlowExecutionState::Rejected {
            Ok(())
        } else {
            flow_execution::drive_with_progress(
                self.runner.as_ref(),
                &progress,
                &mut execution,
                now_ms()?,
            )
            .await
        };
        let settled = self.settle_drive(execution, driven).await;
        driver.acknowledge(&settled);
        settled
    }

    pub async fn stop(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        let (mut execution, acknowledged, _lock) = if let Some(driver) = active_driver(&id)? {
            let mut finished = driver.finished.subscribe();
            {
                let _publication = driver.publication.lock().await;
                let (revision, state) = driver
                    .persisted
                    .lock()
                    .map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?
                    .ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
                if revision != expected_revision {
                    return Err(rejected(FlowRejection::ExecutionChanged));
                }
                if matches!(
                    state,
                    FlowExecutionState::Completed
                        | FlowExecutionState::Rejected
                        | FlowExecutionState::Stopped
                ) {
                    return Err(rejected(FlowRejection::Checkpoint));
                }
                if *driver.cancellation.borrow() {
                    return Err(rejected(FlowRejection::ExecutionChanged));
                }
                driver.cancellation.send_replace(true);
            }
            let acknowledged = loop {
                let outcome = *finished.borrow_and_update();
                if let Some(acknowledged) = outcome {
                    break acknowledged;
                }
                finished
                    .changed()
                    .await
                    .map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?;
            };
            let lock = driver
                .lock
                .lock()
                .map_err(|_| rejected(FlowRejection::ExecutionUnavailable))?
                .take()
                .ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
            (self.store.get_flow_execution(id).await?, acknowledged, lock)
        } else {
            let execution = self.store.get_flow_execution(id).await?;
            if execution.revision != expected_revision {
                return Err(rejected(FlowRejection::ExecutionChanged));
            }
            if matches!(
                execution.state,
                FlowExecutionState::Completed
                    | FlowExecutionState::Rejected
                    | FlowExecutionState::Stopped
            ) {
                return Err(rejected(FlowRejection::Checkpoint));
            }
            let lock = self
                .store
                .try_lock_flow_execution_driver(&execution.id)?
                .ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
            (execution, true, lock)
        };
        let current_revision = execution.revision;
        if !acknowledged || self.runner.cleanup_stopped(&execution).await.is_err() {
            if execution.state == FlowExecutionState::Unavailable {
                self.runner.settle_local_tasks(&execution).await?;
                return Ok(execution);
            }
            flow_execution::unavailable(&mut execution, now_ms()?)?;
            let execution = persist_execution(&self.store, execution, current_revision).await?;
            self.runner.settle_local_tasks(&execution).await?;
            return Ok(execution);
        }
        if execution.state == FlowExecutionState::Unavailable {
            self.runner.settle_local_tasks(&execution).await?;
            return Ok(execution);
        }
        flow_execution::stop(&mut execution, now_ms()?)?;
        let execution = persist_execution(&self.store, execution, current_revision).await?;
        self.runner.settle_local_tasks(&execution).await?;
        Ok(execution)
    }

    pub async fn resume(&self, id: String, expected_revision: u64) -> Result<FlowExecution> {
        let lock = self
            .store
            .try_lock_flow_execution_driver(&id)?
            .ok_or_else(|| rejected(FlowRejection::Checkpoint))?;
        let mut driver = register_driver(&id, lock)?;
        let mut execution = self.store.get_flow_execution(id).await?;
        if execution.revision != expected_revision {
            return Err(rejected(FlowRejection::ExecutionChanged));
        }
        driver.driver.publish(&execution)?;
        if !matches!(
            execution.state,
            FlowExecutionState::Interrupted | FlowExecutionState::Unavailable
        ) {
            return Err(rejected(FlowRejection::Checkpoint));
        }
        match self.runner.admit_repository(&execution.package.repository_path) {
            Ok(()) => {}
            Err(
                error
                @ (Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotFound { .. }),
            ) => {
                return self.unavailable_execution(execution.id, &error).await;
            }
            Err(error) => return Err(error),
        }
        crate::multiplan::require_resumable_flow_execution(self.store.as_ref(), &execution).await?;
        let progress = StoreProgress::new(
            Arc::clone(&self.store),
            expected_revision,
            &driver,
            Arc::clone(&self.runner),
            execution.package.repository_path.clone(),
            self.admission.clone(),
        );
        let driven = flow_execution::resume_with_progress(
            self.runner.as_ref(),
            &progress,
            &mut execution,
            now_ms()?,
        )
        .await;
        let settled = self.settle_drive(execution, driven).await;
        driver.acknowledge(&settled);
        settled
    }
}

pub async fn reconcile_execution(store: &store::SqlStore, id: String) -> Result<FlowExecution> {
    let mut execution = store.get_flow_execution(id.clone()).await?;
    if execution.state != FlowExecutionState::Running {
        return Ok(execution);
    }
    let Some(_driver) = store.try_lock_flow_execution_driver(&id)? else {
        return Ok(execution);
    };
    let expected_revision = execution.revision;
    flow_execution::interrupt(&mut execution, now_ms()?)?;
    match persist_execution(store, execution, expected_revision).await {
        Ok(updated) => Ok(updated),
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged }) => {
            store.get_flow_execution(id).await
        }
        Err(error) => Err(error),
    }
}

pub async fn reconcile_multiplan_builds(store: &store::SqlStore, multiplan_id: &str) -> Result<()> {
    let snapshot = store::load_multiplan(store, multiplan_id)?
        .ok_or(Error::Multiplan { reason: MultiplanRejection::NotFound })?;
    for pr in &snapshot.prs {
        let executions =
            store.list_multiplan_flow_executions(multiplan_id.to_owned(), pr.id.clone()).await?;
        let Some(latest) = executions.into_iter().next() else {
            continue;
        };
        let Some(_driver) = store.try_lock_flow_execution_driver(&latest.id)? else {
            continue;
        };
        let mut execution = store.get_flow_execution(latest.id).await?;
        if crate::multiplan::reconcile_merged_artifact(store, &execution).await? {
            continue;
        }
        let snapshot = store::load_multiplan(store, multiplan_id)?
            .ok_or(Error::Multiplan { reason: MultiplanRejection::NotFound })?;
        let pr = snapshot
            .prs
            .iter()
            .find(|current| current.id == pr.id)
            .ok_or(Error::Multiplan { reason: MultiplanRejection::PullRequestNotFound })?;
        let gate = execution
            .package
            .multiplan_approval
            .as_ref()
            .ok_or(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })?;
        let stale = gate.approved_content_hash != pr.content_hash
            || crate::multiplan::approval_state(&snapshot, &pr.id)?
                != MultiplanApprovalState::Approved;
        if stale
            && matches!(
                execution.state,
                FlowExecutionState::Running
                    | FlowExecutionState::WaitingReview
                    | FlowExecutionState::WaitingDelivery
                    | FlowExecutionState::WaitingGateRetry
            )
        {
            let revision = execution.revision;
            flow_execution::unavailable(&mut execution, now_ms()?)?;
            store
                .retire_stale_multiplan_flow_execution(
                    execution,
                    revision,
                    snapshot.multiplan.revision,
                )
                .await?;
        } else if execution.state == FlowExecutionState::Running {
            let revision = execution.revision;
            flow_execution::interrupt(&mut execution, now_ms()?)?;
            persist_execution(store, execution, revision).await?;
        } else {
            let status = multiplan_status(&execution);
            store.reconcile_multiplan_flow_status(execution, status).await?;
        }
    }
    Ok(())
}

pub async fn reconcile_running(store: &store::SqlStore) -> Result<()> {
    let running = store.list_running_flow_executions().await?;
    for execution in running {
        reconcile_execution(store, execution.id).await?;
    }
    Ok(())
}

pub async fn list_flow_executions(
    store: &store::SqlStore,
    flow_id: String,
) -> Result<Vec<FlowExecution>> {
    store.get_flow(flow_id.clone()).await?;
    reconcile_running(store).await?;
    store.list_flow_executions(flow_id).await
}

pub async fn get_flow_execution_for_run(
    store: &store::SqlStore,
    run_id: String,
) -> Result<Option<FlowExecution>> {
    AgentRunId::try_from(run_id.clone())?;
    match store.get_flow_execution_for_run(run_id).await? {
        Some(execution) => reconcile_execution(store, execution.id).await.map(Some),
        None => Ok(None),
    }
}

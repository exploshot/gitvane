use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;

use shared_errors::{AgentRunError, Error, FlowRejection};
use shared_types::AgentCli;
use shared_types::account_registry::AccountId;
use shared_types::agent_tooling::ModelField;
use shared_types::flow::{FlowEdge, FlowNode, FlowNodeType};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowNodeState, FlowPackage};
use workspace_runtime::flow_execution::{self, FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flows::{
    BUILTIN_FLOW_VERSION, FLOW_AGENT_CHOICES, FlowAgent, MAX_FLOW_AGENTS, MAX_FLOW_NODES,
    MAX_FLOW_YAML_BYTES, built_in_definition, ensure_builtin, export_yaml, import_yaml, simulate,
    validate,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

fn assert_flow_rejection<T: std::fmt::Debug>(result: Result<T, Error>, reason: FlowRejection) {
    match result {
        Err(Error::Flow { reason: actual }) => assert_eq!(actual, reason),
        other => panic!("expected flow rejection {reason:?}, got {other:?}"),
    }
}

fn rejects(definition: &shared_types::flow::FlowDefinition, reason: FlowRejection) {
    assert_flow_rejection(validate(definition), reason);
}

const STUB_OUTCOME_COMPLETED: &str = "completed";
const STUB_OUTCOME_ACCEPTED: &str = "accepted";
const STUB_OUTCOME_PASSED: &str = "passed";
const STUB_OUTCOME_FAILED: &str = "failed";
const STUB_OUTCOME_CLEANUP: &str = "cleanup";

struct StubFlowRunner {
    outcomes: Mutex<VecDeque<&'static str>>,
    integrations: Mutex<u32>,
    cleanup_fails: bool,
}

impl StubFlowRunner {
    fn new(outcomes: &[&'static str]) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.iter().copied().collect()),
            integrations: Mutex::new(0),
            cleanup_fails: false,
        }
    }

    fn with_cleanup_failure(mut self) -> Self {
        self.cleanup_fails = true;
        self
    }
}

impl FlowNodeRunner for StubFlowRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let outcome =
                self.outcomes.lock().expect("stub outcome lock").pop_front().expect("stub outcome");
            if node.kind == FlowNodeType::DeliveryCleanup {
                assert_eq!(outcome, "cleanup");
            }
            Ok(FlowNodeResult::new(outcome))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            *self.integrations.lock().expect("integration lock") += 1;
            Ok(())
        })
    }

    fn cleanup_stopped<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if self.cleanup_fails {
                return Err(Error::RepositoryPathUnavailable { path: "/tmp/missing".into() });
            }
            Ok(())
        })
    }
}

struct ScopedStubFlowRunner {
    inner: StubFlowRunner,
    scope: Arc<RepositoryScope>,
    identity: String,
}

impl FlowNodeRunner for ScopedStubFlowRunner {
    fn admit_repository(&self, repository_path: &str) -> shared_errors::Result<()> {
        let path = std::path::Path::new(repository_path);
        self.scope.require_granted_repository_path(path)?;
        let admission = self.scope.admit(path)?;
        self.scope.with_valid_admission(&admission, || admission.with_binding(|| Ok(())))
    }

    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        self.inner.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.inner.integrate(execution, progress)
    }
}

fn scoped_flow_fixture()
-> (tempfile::TempDir, Arc<store::SqlStore>, Arc<ScopedStubFlowRunner>, FlowPackage) {
    let directory = tempfile::tempdir().expect("flow data directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&repository).expect("repository identity");
    scope
        .grant_repository_identity(identity.clone(), &repository, GrantSource::UserDialog)
        .expect("repository grant");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(ScopedStubFlowRunner {
        inner: StubFlowRunner::new(&[
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "cleanup",
        ]),
        scope,
        identity: identity.as_str().to_owned(),
    });
    let mut package = package();
    package.repository_path = repository.to_str().expect("repository path").to_owned();
    (directory, store, runner, package)
}

#[tokio::test]
async fn vanished_repository_before_flow_start_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture();
    std::fs::remove_dir_all(&package.repository_path).expect("remove repository");
    let service = FlowService::new(Arc::clone(&store), runner);
    let unavailable =
        service.start(built_in_definition().id, 1, package).await.expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(
        store.get_flow_execution(unavailable.id.clone()).await.expect("persisted execution"),
        unavailable
    );
}

#[tokio::test]
async fn ungranted_repository_before_flow_start_remains_authorization_error() {
    let (_directory, store, runner, package) = scoped_flow_fixture();
    assert!(runner.scope.remove_repository_grant(&runner.identity).expect("revoke grant"));
    let service = FlowService::new(Arc::clone(&store), runner);
    ensure_builtin(&store).await.expect("built-in flow");
    let error = service
        .start(built_in_definition().id, 1, package)
        .await
        .expect_err("ungranted repository");
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert_eq!(
        store
            .list_flow_executions(built_in_definition().id)
            .await
            .expect("stored executions")
            .len(),
        0
    );
}

#[tokio::test]
async fn revoked_grant_after_start_refuses_flow_approval_before_merge() {
    let (_directory, store, runner, package) = scoped_flow_fixture();
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let started =
        service.start(built_in_definition().id, 1, package).await.expect("review checkpoint");
    assert_eq!(started.state, FlowExecutionState::WaitingReview);
    let delivery =
        service.approve(started.id, started.revision).await.expect("delivery checkpoint");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    assert!(runner.scope.remove_repository_grant(&runner.identity).expect("revoke grant"));
    let error =
        service.approve(delivery.id.clone(), delivery.revision).await.expect_err("revoked grant");
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert_eq!(
        store.get_flow_execution(delivery.id).await.expect("persisted execution").state,
        FlowExecutionState::WaitingDelivery
    );
    assert_eq!(*runner.inner.integrations.lock().expect("integrations"), 0);
}

#[tokio::test]
async fn vanished_repository_before_resume_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture();
    let repository = std::path::PathBuf::from(&package.repository_path);
    let service = FlowService::new(Arc::clone(&store), runner);
    ensure_builtin(&store).await.expect("built-in flow");
    let execution = flow_execution::start(
        shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex(),
        BUILTIN_FLOW_VERSION,
        built_in_definition(),
        package,
        10,
    )
    .expect("execution");
    store.admit_flow_execution(execution.clone(), false, |_| Ok(())).await.expect("save execution");
    let interrupted = service.get(execution.id.clone()).await.expect("interrupted execution");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    std::fs::remove_dir_all(repository).expect("remove repository");
    let unavailable = service
        .resume(interrupted.id.clone(), interrupted.revision)
        .await
        .expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(
        store.get_flow_execution(interrupted.id).await.expect("persisted execution"),
        unavailable
    );
}

fn package() -> FlowPackage {
    FlowPackage {
        repository_path: "/tmp/flow-fixture".to_owned(),
        title: "Implement issue".to_owned(),
        brief: "Build and review this change".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Implement change".to_owned()]),
        multiplan_approval: None,
    }
}

struct UntrustedPlanRunner {
    plan: Vec<String>,
}

impl FlowNodeRunner for UntrustedPlanRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let mut result = FlowNodeResult::new("completed");
            if node.kind == FlowNodeType::AgentsPlan {
                result.plan = Some(self.plan.clone());
            }
            Ok(result)
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn execution_rejects_untrusted_plan_that_exceeds_task_and_text_caps() {
    let plans = [
        vec!["task".to_owned(); MAX_FLOW_AGENTS as usize + 1],
        vec!["x".repeat(flow_execution::MAX_PACKAGE_TEXT_BYTES + 1)],
    ];
    assert_eq!(plans.len(), 2);
    for (index, plan) in plans.into_iter().enumerate() {
        let runner = UntrustedPlanRunner { plan };
        let mut execution = flow_execution::start(
            format!("invalid-plan-{index}"),
            BUILTIN_FLOW_VERSION,
            built_in_definition(),
            package(),
            10,
        )
        .expect("start execution");
        assert_flow_rejection(
            flow_execution::drive(&runner, &mut execution, 11).await,
            FlowRejection::Package,
        );
        assert_eq!(Some(&execution.plan), execution.package.plan.as_ref());
    }
}

#[tokio::test]
async fn execution_retries_review_then_waits_for_explicit_delivery_approval() {
    let runner = StubFlowRunner::new(&[
        "completed",
        "completed",
        "changes_needed",
        "completed",
        "accepted",
        "completed",
        "passed",
        "cleanup",
    ]);
    let queued_outcomes = runner.outcomes.lock().expect("stub outcome lock").len();
    assert!(queued_outcomes > 0);
    let mut execution = flow_execution::start(
        "execution-1".to_owned(),
        BUILTIN_FLOW_VERSION,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    flow_execution::drive(&runner, &mut execution, 11).await.expect("first drive");
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    assert_eq!(runner.integrations.lock().expect("integration lock").to_owned(), 0);
    assert_eq!(execution.nodes.len(), execution.definition.nodes.len());
    let run = execution.nodes.iter().find(|node| node.node_id == "implement").expect("run node");
    assert_eq!(run.attempts, 2);
    flow_execution::approve(&runner, &mut execution, 12).await.expect("approve review");
    assert_eq!(execution.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(runner.integrations.lock().expect("integration lock").to_owned(), 0);
    flow_execution::approve(&runner, &mut execution, 13).await.expect("approve delivery");
    assert_eq!(execution.state, FlowExecutionState::Completed);
    assert_eq!(runner.integrations.lock().expect("integration lock").to_owned(), 1);
    assert!(runner.outcomes.lock().expect("stub outcome lock").is_empty());
    assert!(execution.events.len() >= execution.definition.nodes.len());
    assert!(execution.events.iter().any(|event| {
        event.node_id == "review" && event.outcome.as_deref() == Some("changes_needed")
    }));
}

#[tokio::test]
async fn execution_review_rejection_reaches_attention_after_retry_limit() {
    let runner = StubFlowRunner::new(&[
        "completed",
        "completed",
        "accepted",
        "completed",
        "accepted",
        "completed",
        "accepted",
    ]);
    let mut execution = flow_execution::start(
        "execution-2".to_owned(),
        BUILTIN_FLOW_VERSION,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    flow_execution::drive(&runner, &mut execution, 11).await.expect("initial drive");
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    for attempt in 0..3 {
        flow_execution::reject(&runner, &mut execution, 12 + attempt).await.expect("reject review");
    }
    assert_eq!(execution.state, FlowExecutionState::NeedsAttention);
    let retry = execution.nodes.iter().find(|node| node.node_id == "repair").expect("retry node");
    assert_eq!(retry.attempts, 3);
}

#[tokio::test]
async fn execution_history_survives_flow_archive_and_rejects_rewritten_events() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_peer_sql_store(directory.path()).expect("open flow store");
    ensure_builtin(&sql).await.expect("seed flow");
    let execution = flow_execution::start(
        "execution-3".to_owned(),
        BUILTIN_FLOW_VERSION,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    sql.admit_flow_execution(execution.clone(), false, |_| Ok(())).await.expect("save execution");
    sql.set_flow_archived(execution.flow_id.clone(), true).await.expect("archive flow");
    let listed =
        sql.list_flow_executions(execution.flow_id.clone()).await.expect("list archived history");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].definition, execution.definition);
    let mut changed = execution.clone();
    changed.revision = 1;
    changed.events.push(shared_types::flow::FlowExecutionEvent {
        sequence: 1,
        node_id: "package".to_owned(),
        state: shared_types::flow::FlowNodeState::Completed,
        outcome: Some("received".to_owned()),
        refusal: None,
        attempt: 1,
        at_ms: 11,
    });
    let run_id = "00000000000000000000000000000001".to_owned();
    let worker =
        changed.nodes.iter_mut().find(|node| node.node_id == "implement").expect("worker node");
    worker.runs.push(shared_types::flow::FlowNodeRun::new(
        run_id.clone(),
        shared_types::flow::FlowNodeRunRole::Author,
    ));
    sql.update_flow_execution(changed.clone(), 0).await.expect("append event");
    let linked = sql
        .get_flow_execution_for_run(run_id)
        .await
        .expect("linked execution")
        .expect("execution link");
    assert_eq!(linked.id, execution.id);
    changed.events.clear();
    changed.revision = 2;
    assert!(sql.update_flow_execution(changed, 1).await.is_err());
}

struct UnavailableFlowRunner;

impl FlowNodeRunner for UnavailableFlowRunner {
    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async { Err(Error::RepositoryPathUnavailable { path: "/tmp/missing".into() }) })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Err(Error::RepositoryPathUnavailable { path: "/tmp/missing".into() }) })
    }

    fn cleanup_stopped<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Err(Error::RepositoryPathUnavailable { path: "/tmp/missing".into() }) })
    }
}

struct EndedSignInRunner {
    signed_in: AtomicBool,
    inner: StubFlowRunner,
}

impl FlowNodeRunner for EndedSignInRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        if self.signed_in.load(Ordering::SeqCst) {
            return self.inner.execute(node, execution, progress);
        }
        Box::pin(async {
            Err(Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed })
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.inner.integrate(execution, progress)
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.inner.cleanup_stopped(execution)
    }
}

#[tokio::test]
async fn a_flow_waits_at_the_step_whose_sign_in_ended_and_goes_on_after_a_new_one() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(EndedSignInRunner {
        signed_in: AtomicBool::new(false),
        inner: StubFlowRunner::new(&["completed", "completed", "accepted"]),
    });
    ensure_builtin(&store).await.expect("built-in flow");
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let waiting = service
        .start(built_in_definition().id, BUILTIN_FLOW_VERSION, package())
        .await
        .expect("waits for a sign-in");
    assert_eq!(waiting.state, FlowExecutionState::Interrupted);
    assert!(waiting.events.last().is_some_and(|event| event.refusal.is_some()));

    runner.signed_in.store(true, Ordering::SeqCst);
    let resumed = service.resume(waiting.id, waiting.revision).await.expect("goes on");
    assert_eq!(resumed.state, FlowExecutionState::WaitingReview);
    assert!(resumed.nodes.iter().all(|node| node.attempts <= 1));
}

#[test]
fn flow_event_without_refusal_still_deserializes() {
    let stored = serde_json::json!({
        "sequence": 1,
        "nodeId": "plan",
        "state": "failed",
        "outcome": "recorded failure from an earlier build",
        "attempt": 1,
        "atMs": 11,
    });
    let event: shared_types::flow::FlowExecutionEvent =
        serde_json::from_value(stored.clone()).expect("read older event");
    assert_eq!(event.refusal, None);
    assert_eq!(serde_json::to_value(event).expect("write older event"), stored);
}

#[tokio::test]
async fn saved_execution_with_stub_runner_requires_current_checkpoint_revision() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(StubFlowRunner::new(&[
        "completed",
        "completed",
        "accepted",
        "completed",
        "passed",
        "cleanup",
    ]));
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let started =
        service.start(built_in_definition().id, 1, package()).await.expect("start saved flow");
    assert_eq!(started.state, FlowExecutionState::WaitingReview);
    assert_eq!(runner.integrations.lock().expect("integration lock").to_owned(), 0);
    let stale = service.approve(started.id.clone(), started.revision + 1).await;
    assert!(matches!(stale, Err(Error::Flow { reason: FlowRejection::ExecutionChanged })));
    let review =
        service.approve(started.id.clone(), started.revision).await.expect("approve review");
    assert_eq!(review.state, FlowExecutionState::WaitingDelivery);
    let completed =
        service.approve(review.id.clone(), review.revision).await.expect("approve delivery");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(runner.integrations.lock().expect("integration lock").to_owned(), 1);
    let listed = service.list(completed.flow_id.clone()).await.expect("list executions");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0], completed);
}

#[tokio::test]
async fn failed_stop_cleanup_cannot_turn_passed_gate_into_delivery_approval() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(
        StubFlowRunner::new(&["completed", "completed", "accepted", "completed", "passed"])
            .with_cleanup_failure(),
    );
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let review = service.start(built_in_definition().id, 1, package()).await.expect("review");
    let delivery = service.approve(review.id, review.revision).await.expect("delivery gate");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 0);
    let unavailable =
        service.stop(delivery.id.clone(), delivery.revision).await.expect("failed stop cleanup");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_flow_rejection(
        service.resume(unavailable.id.clone(), unavailable.revision).await,
        FlowRejection::Checkpoint,
    );
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 0);
    assert_eq!(
        store.get_flow_execution(unavailable.id.clone()).await.expect("stored execution"),
        unavailable
    );
}

#[tokio::test]
async fn gate_retry_click_cannot_approve_later_delivery_checkpoint() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(StubFlowRunner::new(&[
        "completed",
        "completed",
        "accepted",
        "completed",
        "failed",
        "passed",
        "cleanup",
    ]));
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let review = service.start(built_in_definition().id, 1, package()).await.expect("review");
    let retry = service.approve(review.id, review.revision).await.expect("failed gate");
    assert_eq!(retry.state, FlowExecutionState::WaitingGateRetry);
    let delivery = service.approve(retry.id.clone(), retry.revision).await.expect("retried gate");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(retry.current_node_id, delivery.current_node_id);
    assert_flow_rejection(
        service.approve(retry.id, retry.revision).await,
        FlowRejection::ExecutionChanged,
    );
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 0);
    let completed =
        service.approve(delivery.id, delivery.revision).await.expect("approve delivery");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 1);
}

struct StoreClosingRunner {
    inner: Arc<StubFlowRunner>,
    store: Arc<store::SqlStore>,
    close_on_execute: AtomicBool,
    close_on_settle: AtomicBool,
}

impl StoreClosingRunner {
    fn new(inner: Arc<StubFlowRunner>, store: Arc<store::SqlStore>) -> Self {
        Self {
            inner,
            store,
            close_on_execute: AtomicBool::new(false),
            close_on_settle: AtomicBool::new(false),
        }
    }
}

impl FlowNodeRunner for StoreClosingRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let result = self.inner.execute(node, execution, progress).await;
            if self.close_on_execute.load(Ordering::SeqCst) {
                self.store.close().await?;
            }
            result
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.inner.integrate(execution, progress)
    }

    fn settle_local_tasks<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if self.close_on_settle.load(Ordering::SeqCst) {
                self.store.close().await?;
            }
            Ok(())
        })
    }
}

async fn review_decision_survives_failed_followup_update(approved: bool) {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let outcomes = if approved {
        &[
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_ACCEPTED,
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_PASSED,
            STUB_OUTCOME_CLEANUP,
        ][..]
    } else {
        &[
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_ACCEPTED,
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_COMPLETED,
            STUB_OUTCOME_ACCEPTED,
        ][..]
    };
    let stub = Arc::new(StubFlowRunner::new(outcomes));
    let closing = Arc::new(StoreClosingRunner::new(Arc::clone(&stub), Arc::clone(&store)));
    let service =
        FlowService::new(Arc::clone(&store), Arc::clone(&closing) as Arc<dyn FlowNodeRunner>);
    let waiting =
        service.start(built_in_definition().id, 1, package()).await.expect("start saved flow");
    assert_eq!(waiting.state, FlowExecutionState::WaitingReview);
    closing.close_on_execute.store(true, Ordering::SeqCst);
    let result = if approved {
        service.approve(waiting.id.clone(), waiting.revision).await
    } else {
        service.reject(waiting.id.clone(), waiting.revision).await
    };
    assert!(result.is_err());
    drop(service);
    let reopened =
        Arc::new(store::open_peer_sql_store(directory.path()).expect("reopen flow store"));
    let claimed = reopened.get_flow_execution(waiting.id.clone()).await.expect("durable decision");
    assert_eq!(claimed.state, FlowExecutionState::Running);
    assert!(claimed.revision > waiting.revision);
    assert_eq!(claimed.current_node_id, if approved { "harvest" } else { "implement" });
    let decision = claimed
        .events
        .iter()
        .rfind(|event| event.node_id == "review" && event.outcome.is_some())
        .expect("durable review event");
    assert_eq!(decision.node_id, "review");
    assert_eq!(
        decision.outcome.as_deref(),
        Some(if approved { STUB_OUTCOME_ACCEPTED } else { "changes_needed" })
    );
    workspace_runtime::flow_service::reconcile_running(reopened.as_ref())
        .await
        .expect("reconcile claimed execution");
    let resumed_service = FlowService::new(Arc::clone(&reopened), stub);
    let interrupted = resumed_service.get(waiting.id.clone()).await.expect("interrupted decision");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    assert_eq!(interrupted.current_node_id, claimed.current_node_id);
    let resumed = resumed_service
        .resume(waiting.id, interrupted.revision)
        .await
        .expect("resume recorded decision");
    assert_eq!(
        resumed.state,
        if approved {
            FlowExecutionState::WaitingDelivery
        } else {
            FlowExecutionState::WaitingReview
        }
    );
}

#[tokio::test]
async fn approved_review_survives_crash_after_claim() {
    review_decision_survives_failed_followup_update(true).await;
}

#[tokio::test]
async fn rejected_review_survives_crash_after_claim() {
    review_decision_survives_failed_followup_update(false).await;
}

async fn terminal_rejection_survives_failed_followup_update(gate_passed: bool) {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let gate_outcome = if gate_passed { STUB_OUTCOME_PASSED } else { STUB_OUTCOME_FAILED };
    let stub = Arc::new(StubFlowRunner::new(&[
        STUB_OUTCOME_COMPLETED,
        STUB_OUTCOME_COMPLETED,
        STUB_OUTCOME_ACCEPTED,
        STUB_OUTCOME_COMPLETED,
        gate_outcome,
    ]));
    let closing = Arc::new(StoreClosingRunner::new(Arc::clone(&stub), Arc::clone(&store)));
    let service =
        FlowService::new(Arc::clone(&store), Arc::clone(&closing) as Arc<dyn FlowNodeRunner>);
    let waiting =
        service.start(built_in_definition().id, 1, package()).await.expect("start saved flow");
    let gate = service.approve(waiting.id.clone(), waiting.revision).await.expect("approve review");
    assert_eq!(
        gate.state,
        if gate_passed {
            FlowExecutionState::WaitingDelivery
        } else {
            FlowExecutionState::WaitingGateRetry
        }
    );
    let claim_revision = gate.revision + 1;
    closing.close_on_settle.store(true, Ordering::SeqCst);
    let rejected = service.reject(gate.id.clone(), gate.revision).await.expect("durable rejection");
    assert_eq!(rejected.state, FlowExecutionState::Rejected);
    assert_eq!(rejected.revision, claim_revision);
    assert_eq!(rejected.current_node_id, "integrate");
    drop(service);
    let reopened =
        Arc::new(store::open_peer_sql_store(directory.path()).expect("reopen flow store"));
    workspace_runtime::flow_service::reconcile_running(reopened.as_ref())
        .await
        .expect("reconcile terminal execution");
    assert_eq!(reopened.get_flow_execution(gate.id).await.expect("stored rejection"), rejected);
}

#[tokio::test]
async fn delivery_rejection_survives_crash_after_claim() {
    terminal_rejection_survives_failed_followup_update(true).await;
}

#[tokio::test]
async fn gate_retry_rejection_survives_crash_after_claim() {
    terminal_rejection_survives_failed_followup_update(false).await;
}

#[tokio::test]
async fn orphaned_running_execution_interrupts_resumes_and_stops() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    ensure_builtin(store.as_ref()).await.expect("seed flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let running = flow_execution::start(
        id.clone(),
        BUILTIN_FLOW_VERSION,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    store.admit_flow_execution(running, false, |_| Ok(())).await.expect("save running execution");
    workspace_runtime::flow_service::reconcile_running(store.as_ref())
        .await
        .expect("reconcile at startup");
    let recovered = store.get_flow_execution(id.clone()).await.expect("stored recovery");
    assert_eq!(recovered.state, FlowExecutionState::Interrupted);
    let runner = Arc::new(StubFlowRunner::new(&["completed", "completed", "accepted"]));
    let service = FlowService::new(Arc::clone(&store), runner);
    let interrupted = service.get(id.clone()).await.expect("reconcile orphaned execution");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    assert_eq!(interrupted.events.len(), 1);
    let waiting = service.resume(id.clone(), interrupted.revision).await.expect("resume execution");
    assert_eq!(waiting.state, FlowExecutionState::WaitingReview);
    let stopped = service.stop(id, waiting.revision).await.expect("stop resumed execution");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
}

#[tokio::test]
async fn running_execution_with_unowned_driver_cannot_be_stopped() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    ensure_builtin(store.as_ref()).await.expect("seed flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let running = flow_execution::start(
        id.clone(),
        BUILTIN_FLOW_VERSION,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    store.admit_flow_execution(running, false, |_| Ok(())).await.expect("save running execution");
    let _driver =
        store.try_lock_flow_execution_driver(&id).expect("lock driver").expect("free driver");
    let service = FlowService::new(Arc::clone(&store), Arc::new(UnavailableFlowRunner));
    assert!(matches!(
        service.stop(id.clone(), 0).await,
        Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
    ));
    assert_eq!(
        store.get_flow_execution(id).await.expect("running execution").state,
        FlowExecutionState::Running
    );
}

const DRIVER_TEST_DEADLINE: Duration = Duration::from_secs(5);

struct BlockedFlowRunner {
    entered: Notify,
    cancelled: Notify,
    release: Notify,
    side_effects: AtomicUsize,
    cleanups: AtomicUsize,
}

impl FlowNodeRunner for BlockedFlowRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            match node.kind {
                FlowNodeType::AgentsPlan => {
                    let mut result = FlowNodeResult::new("completed");
                    result.plan = execution.package.plan.clone();
                    Ok(result)
                }
                FlowNodeType::AgentsRun => {
                    self.entered.notify_one();
                    tokio::select! {
                        () = progress.cancelled() => {
                            self.cancelled.notify_one();
                            Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
                        }
                        () = self.release.notified() => {
                            progress.ensure_active()?;
                            self.side_effects.fetch_add(1, Ordering::SeqCst);
                            Ok(FlowNodeResult::new("completed"))
                        }
                    }
                }
                _ => {
                    self.side_effects.fetch_add(1, Ordering::SeqCst);
                    Ok(FlowNodeResult::new("completed"))
                }
            }
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.side_effects.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }

    fn cleanup_stopped<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.cleanups.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

#[tokio::test]
async fn stop_waits_for_live_driver_cancellation_before_storing_stopped() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(BlockedFlowRunner {
        entered: Notify::new(),
        cancelled: Notify::new(),
        release: Notify::new(),
        side_effects: AtomicUsize::new(0),
        cleanups: AtomicUsize::new(0),
    });
    let service = Arc::new(FlowService::new(Arc::clone(&store), runner.clone()));
    let started_service = Arc::clone(&service);
    let started =
        tokio::spawn(
            async move { started_service.start(built_in_definition().id, 1, package()).await },
        );
    tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.entered.notified())
        .await
        .expect("driver reached blocked task");
    let executions =
        store.list_flow_executions(built_in_definition().id).await.expect("list running execution");
    assert_eq!(executions.len(), 1);
    let active = &executions[0];
    let stopped = tokio::time::timeout(
        DRIVER_TEST_DEADLINE,
        service.stop(active.id.clone(), active.revision),
    )
    .await
    .expect("stop deadline")
    .expect("stop live driver");
    tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.cancelled.notified())
        .await
        .expect("runner observed cancellation");
    runner.release.notify_one();
    assert!(matches!(
        tokio::time::timeout(DRIVER_TEST_DEADLINE, started)
            .await
            .expect("driver finished")
            .expect("driver task"),
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
    ));
    assert_eq!(runner.side_effects.load(Ordering::SeqCst), 0);
    assert_eq!(runner.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    assert!(!stopped.definition.nodes.is_empty());
    assert_eq!(stopped.nodes.len(), stopped.definition.nodes.len());
    assert!(!stopped.plan.is_empty());
    let authors =
        stopped.nodes.iter().find(|node| node.node_id == "implement").expect("author node");
    assert!(authors.local_pull_request_ids().next().is_none());
    assert_eq!(
        store.get_flow_execution(stopped.id).await.expect("final execution").state,
        FlowExecutionState::Stopped
    );
}

struct RetryIntegrationRunner {
    steps: StubFlowRunner,
    integrations: std::sync::atomic::AtomicU32,
}

impl FlowNodeRunner for RetryIntegrationRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        self.steps.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if self.integrations.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                return Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable });
            }
            Ok(())
        })
    }
}

#[tokio::test]
async fn failed_delivery_can_resume_without_repeating_approval() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(RetryIntegrationRunner {
        steps: StubFlowRunner::new(&[
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "cleanup",
        ]),
        integrations: std::sync::atomic::AtomicU32::new(0),
    });
    let service = FlowService::new(store, runner.clone());
    let review = service.start(built_in_definition().id, 1, package()).await.expect("start flow");
    let delivery =
        service.approve(review.id.clone(), review.revision).await.expect("approve review");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    let failed = service
        .approve(delivery.id.clone(), delivery.revision)
        .await
        .expect("failed integration is durable");
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    let completed = service.approve(failed.id, failed.revision).await.expect("retry delivery");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(runner.integrations.load(std::sync::atomic::Ordering::SeqCst), 2);
}

struct RetryCleanupRunner {
    steps: StubFlowRunner,
    cleanups: std::sync::atomic::AtomicU32,
}

impl FlowNodeRunner for RetryCleanupRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        if node.kind == FlowNodeType::DeliveryCleanup
            && self.cleanups.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
        {
            return Box::pin(async {
                Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
            });
        }
        self.steps.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.steps.integrate(execution, progress)
    }
}

#[tokio::test]
async fn failed_tidy_up_resumes_without_running_the_other_steps_again() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(RetryCleanupRunner {
        steps: StubFlowRunner::new(&[
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "cleanup",
        ]),
        cleanups: std::sync::atomic::AtomicU32::new(0),
    });
    let service = FlowService::new(store, runner.clone());
    let review = service.start(built_in_definition().id, 1, package()).await.expect("start flow");
    let delivery =
        service.approve(review.id.clone(), review.revision).await.expect("approve review");
    let failed =
        service.approve(delivery.id.clone(), delivery.revision).await.expect("failed tidy-up");
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    assert!(flow_execution::resumable(&failed));
    let attempts = |execution: &FlowExecution| {
        execution
            .nodes
            .iter()
            .filter(|node| node.node_id != execution.current_node_id)
            .map(|node| node.attempts)
            .collect::<Vec<_>>()
    };
    let others = attempts(&failed);
    assert!(others.len() > 1);
    let completed = service.resume(failed.id, failed.revision).await.expect("tidy up again");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(attempts(&completed), others);
    assert_eq!(runner.cleanups.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn execution_rejects_traversal_and_oversized_supplied_plan() {
    let definition = built_in_definition();
    assert!(!definition.nodes.is_empty());
    let mut input = package();
    input.repository_path = "/tmp/../outside".to_owned();
    assert!(matches!(
        flow_execution::start("invalid-path".to_owned(), 1, definition.clone(), input, 10),
        Err(Error::Flow { reason: FlowRejection::Package })
    ));
    let mut input = package();
    input.plan = Some(vec!["task".to_owned(); MAX_FLOW_AGENTS as usize + 1]);
    assert!(input.plan.as_ref().is_some_and(|plan| plan.len() > MAX_FLOW_AGENTS as usize));
    assert!(matches!(
        flow_execution::start("invalid-plan".to_owned(), 1, definition, input, 10),
        Err(Error::Flow { reason: FlowRejection::Package })
    ));
}

#[test]
fn validation_rejects_invalid_identity() {
    let mut definition = built_in_definition();
    definition.id = "../outside".to_owned();
    rejects(&definition, FlowRejection::Identity);
}

#[test]
fn validation_rejects_control_characters_in_flow_names() {
    let mut definition = built_in_definition();
    definition.name = "Delivery\u{001b}[31m".to_owned();
    rejects(&definition, FlowRejection::Identity);
}

#[test]
fn validation_rejects_node_count_cap() {
    let mut definition = built_in_definition();
    let source = definition.nodes[0].clone();
    definition.nodes = (0..=MAX_FLOW_NODES)
        .map(|index| {
            let mut node = source.clone();
            node.id = format!("node-{index}");
            node
        })
        .collect();
    assert_eq!(definition.nodes.len(), MAX_FLOW_NODES + 1);
    rejects(&definition, FlowRejection::Size);
}

#[test]
fn validation_rejects_nonisolated_workspace() {
    let mut definition = built_in_definition();
    let worker = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("worker");
    worker.settings.workspace = Some("active".to_owned());
    rejects(&definition, FlowRejection::Settings);
}

#[test]
fn validation_rejects_unknown_edge_node() {
    let mut definition = built_in_definition();
    definition.edges[0].to = "missing".to_owned();
    rejects(&definition, FlowRejection::UnknownNode);
}

#[test]
fn validation_requires_every_outcome_wired() {
    let mut definition = built_in_definition();
    definition.edges.retain(|edge| !(edge.from == "implement" && edge.outcome == "failed"));
    assert_eq!(definition.edges.len(), 10);
    rejects(&definition, FlowRejection::UnwiredOutcome);
}

#[test]
fn validation_rejects_cycle_without_retry() {
    let mut definition = built_in_definition();
    let cleanup = definition.nodes.iter_mut().find(|node| node.id == "cleanup").expect("cleanup");
    cleanup.kind = FlowNodeType::AgentsPlan;
    definition.edges.push(FlowEdge {
        from: "cleanup".to_owned(),
        outcome: "completed".to_owned(),
        to: "harvest".to_owned(),
    });
    assert_eq!(definition.edges.len(), 12);
    rejects(&definition, FlowRejection::UnboundedCycle);
}

#[test]
fn validation_rejects_exhausted_retry_cycle() {
    let mut definition = built_in_definition();
    let exhausted = definition
        .edges
        .iter_mut()
        .find(|edge| edge.from == "repair" && edge.outcome == "exhausted")
        .expect("repair exhausted edge");
    exhausted.to = "repair".to_owned();
    rejects(&definition, FlowRejection::UnboundedCycle);
}

#[test]
fn yaml_round_trip_preserves_definition() {
    let original = built_in_definition();
    let yaml = export_yaml(&original).expect("export");
    let imported = import_yaml(&yaml).expect("import");
    assert_eq!(imported, original);
}

#[test]
fn yaml_rejects_size_cap() {
    let oversized = " ".repeat(MAX_FLOW_YAML_BYTES + 1);
    assert_flow_rejection(import_yaml(&oversized), FlowRejection::Yaml);
}

#[test]
fn simulation_retries_then_exhausts_to_attention() {
    let choices = BTreeMap::from([("implement".to_owned(), "failed".to_owned())]);
    let simulation = simulate(&built_in_definition(), choices).expect("simulation");
    assert_eq!(simulation.events.len(), 9);
    let nodes: Vec<_> = simulation.events.iter().map(|event| event.node_id.as_str()).collect();
    assert_eq!(
        nodes,
        [
            "package",
            "plan",
            "implement",
            "repair",
            "implement",
            "repair",
            "implement",
            "repair",
            "attention"
        ]
    );
    let attempts: Vec<_> = simulation
        .events
        .iter()
        .filter(|event| event.node_id == "repair")
        .map(|event| (event.attempt, event.outcome.as_deref()))
        .collect();
    assert_eq!(attempts.len(), 3);
    assert_eq!(attempts, [(1, Some("retry")), (2, Some("retry")), (3, Some("exhausted"))]);
}

#[tokio::test]
async fn remote_start_returns_admission_and_outlives_request_owner() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(BlockedFlowRunner {
        entered: Notify::new(),
        cancelled: Notify::new(),
        release: Notify::new(),
        side_effects: AtomicUsize::new(0),
        cleanups: AtomicUsize::new(0),
    });
    let service = Arc::new(FlowService::new(Arc::clone(&store), runner.clone()));
    let (published, received) = tokio::sync::oneshot::channel();
    let request = tokio::spawn(async move {
        let admitted = service
            .start_remote(built_in_definition().id, 1, package(), None)
            .await
            .expect("remote admission");
        published.send(admitted).expect("request response");
        std::future::pending::<()>().await;
        drop(service);
    });
    let admitted = tokio::time::timeout(DRIVER_TEST_DEADLINE, received)
        .await
        .expect("admission returns before blocked work")
        .expect("admission response");
    assert_eq!(admitted.state, FlowExecutionState::Running);
    assert_eq!(admitted.revision, 0);
    tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.entered.notified())
        .await
        .expect("detached driver reached blocked work");
    request.abort();
    assert!(request.await.expect_err("request cancelled").is_cancelled());
    let observer = FlowService::new(Arc::clone(&store), runner.clone());
    let active = observer.get(admitted.id.clone()).await.expect("observe detached driver");
    assert_eq!(active.state, FlowExecutionState::Running);
    assert!(active.revision > admitted.revision);
    assert_flow_rejection(
        observer.resume(active.id.clone(), active.revision).await,
        FlowRejection::Checkpoint,
    );
    let stopped =
        tokio::time::timeout(DRIVER_TEST_DEADLINE, observer.stop(active.id, active.revision))
            .await
            .expect("stop deadline")
            .expect("stop detached driver");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    assert_eq!(runner.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(runner.side_effects.load(Ordering::SeqCst), 0);
    assert_eq!(store.get_flow_execution(admitted.id).await.expect("durable stop"), stopped);
}

#[tokio::test]
async fn remote_start_invalid_package_does_not_import_custom_definition() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let service =
        Arc::new(FlowService::new(Arc::clone(&store), Arc::new(StubFlowRunner::new(&[]))));
    let mut definition = built_in_definition();
    definition.id = "invalid-remote-package".to_owned();
    let mut invalid = package();
    invalid.title.clear();
    assert_flow_rejection(
        service
            .start_remote(definition.id.clone(), 1, invalid, Some(Box::new(definition.clone())))
            .await,
        FlowRejection::Package,
    );
    assert_flow_rejection(store.get_flow(definition.id).await, FlowRejection::NotFound);
}

#[tokio::test]
async fn remote_start_rejects_builtin_definition_before_catalog_write() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let service =
        Arc::new(FlowService::new(Arc::clone(&store), Arc::new(StubFlowRunner::new(&[]))));
    let mut spoofed = built_in_definition();
    spoofed.name = "Remote replacement".to_owned();
    let result = service
        .start_remote(spoofed.id.clone(), 1, package(), Some(Box::new(spoofed.clone())))
        .await;
    assert_flow_rejection(result, FlowRejection::ExecutionChanged);
    assert_flow_rejection(store.get_flow(spoofed.id.clone()).await, FlowRejection::NotFound);
    let carried = service
        .start_remote(spoofed.id.clone(), BUILTIN_FLOW_VERSION, package(), Some(Box::new(spoofed)))
        .await
        .expect("own second version runs");
    let catalog = store.get_flow(carried.flow_id).await.expect("included flow");
    let second = catalog.versions.last().expect("second version");
    assert_eq!(second.definition, built_in_definition());
}

#[tokio::test]
async fn an_earlier_release_first_version_gets_the_second_and_stays_archived() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = store::open_peer_sql_store(directory.path()).expect("flow store");
    let mut earlier = built_in_definition();
    earlier.nodes.first_mut().expect("first step").position.x += 1;
    store.create_flow(earlier.clone()).await.expect("older flow");
    store.save_flow_version(earlier.id.clone(), |_| Ok(())).await.expect("older version");
    store.set_flow_archived(earlier.id.clone(), true).await.expect("archive flow");
    ensure_builtin(&store).await.expect("upgrade");
    let upgraded = store.get_flow(earlier.id.clone()).await.expect("upgraded flow");
    let versions: Vec<_> = upgraded.versions.iter().map(|version| &version.definition).collect();
    assert_eq!(versions, [&earlier, &built_in_definition()]);
    assert_eq!(upgraded.draft, built_in_definition());
    assert!(upgraded.summary.archived);
}

#[tokio::test]
async fn two_upgrades_at_once_publish_one_second_version() {
    let source_directory = tempfile::tempdir().expect("source directory");
    let source = store::open_peer_sql_store(source_directory.path()).expect("source store");
    ensure_builtin(&source).await.expect("included flows");
    let first = source.get_flow(built_in_definition().id).await.expect("included flow");
    let first = first.versions.first().expect("first version").definition.clone();
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = store::open_peer_sql_store(directory.path()).expect("flow store");
    store.create_flow(first.clone()).await.expect("older flow");
    store.save_flow_version(first.id.clone(), |_| Ok(())).await.expect("older version");
    let (left, right) = tokio::join!(ensure_builtin(&store), ensure_builtin(&store));
    left.expect("first upgrade");
    right.expect("second upgrade");
    let upgraded = store.get_flow(first.id).await.expect("upgraded flow");
    assert_eq!(upgraded.versions.len(), 2);
}

#[tokio::test]
async fn remote_start_unknown_outcome_is_durably_unavailable() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(StubFlowRunner::new(&["untrusted-unknown-outcome"]));
    let service = Arc::new(FlowService::new(Arc::clone(&store), runner.clone()));
    let admitted = service
        .start_remote(built_in_definition().id, 1, package(), None)
        .await
        .expect("admit remote execution");
    let failed = tokio::time::timeout(DRIVER_TEST_DEADLINE, async {
        loop {
            let current = store.get_flow_execution(admitted.id.clone()).await.expect("stored run");
            if current.state != FlowExecutionState::Running {
                break current;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("background error becomes durable");
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    assert!(failed.revision > admitted.revision);
    assert!(!failed.events.is_empty());
    assert_eq!(failed.events.last().expect("failure event").state, FlowNodeState::Failed);
    assert_eq!(service.get(admitted.id).await.expect("read durable failure"), failed);
    assert!(runner.outcomes.lock().expect("outcomes").is_empty());
}

#[tokio::test]
async fn remote_execution_admission_rolls_back_import_when_execution_insert_fails() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = store::open_peer_sql_store(directory.path()).expect("flow store");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let mut definition = built_in_definition();
    definition.id = "remote-admission-existing".to_owned();
    let existing = flow_execution::start(id.clone(), 1, definition, package(), 10)
        .expect("existing execution");
    store.admit_flow_execution(existing.clone(), true, validate).await.expect("first admission");
    let mut definition = built_in_definition();
    definition.id = "remote-admission-rollback".to_owned();
    let conflicting = flow_execution::start(id.clone(), 1, definition.clone(), package(), 20)
        .expect("conflicting execution");
    assert!(store.admit_flow_execution(conflicting, true, validate).await.is_err());
    assert_flow_rejection(store.get_flow(definition.id).await, FlowRejection::NotFound);
    assert_eq!(store.get_flow_execution(id).await.expect("original retained"), existing);
}

#[test]
fn each_flow_agent_choice_selects_its_agent() -> Result<(), Error> {
    let chosen = |cli, model: Option<&str>| -> Result<FlowAgent, Error> {
        let model = model.map(|model| ModelField::new(model.to_owned())).transpose()?;
        Ok(FlowAgent::Chosen { cli, model })
    };
    let [automatic, codex, claude, antigravity] = FLOW_AGENT_CHOICES;
    assert_eq!(FlowAgent::parse(automatic)?, FlowAgent::Automatic);
    assert_eq!(FlowAgent::parse(codex)?, chosen(AgentCli::Codex, None)?);
    assert_eq!(FlowAgent::parse(claude)?, chosen(AgentCli::ClaudeCode, None)?);
    assert_eq!(FlowAgent::parse(antigravity)?, chosen(AgentCli::Antigravity, None)?);
    assert_eq!(FlowAgent::parse("gpt-5")?, chosen(AgentCli::Codex, Some("gpt-5"))?);
    assert_eq!(
        FlowAgent::parse("claude-opus-4")?,
        chosen(AgentCli::ClaudeCode, Some("claude-opus-4"))?
    );
    let account = AccountId::try_from("00000000-0000-0000-0000-000000000001".to_owned())
        .map_err(|reason| Error::AccountRegistry { reason })?;
    let saved = FlowAgent::account_value(&account);
    assert_eq!(FlowAgent::parse(&saved)?, FlowAgent::Account(account));
    assert_flow_rejection(FlowAgent::parse("account:mine"), FlowRejection::UnknownAgent);
    Ok(())
}

#[test]
fn a_flow_file_with_an_unknown_agent_is_refused_when_loaded() -> Result<(), Error> {
    let yaml = export_yaml(&built_in_definition())?;
    let unknown = yaml.replace("provider: auto", "provider: gemini-cli");
    assert_ne!(unknown, yaml);
    assert_flow_rejection(import_yaml(&unknown), FlowRejection::UnknownAgent);
    Ok(())
}

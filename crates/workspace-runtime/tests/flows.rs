use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;

use shared_errors::{AgentRunError, Error, FlowRejection, MicroVmRefusal};
use shared_types::flow::{FlowEdge, FlowNode, FlowNodeType};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowNodeState, FlowPackage};
use shared_types::ipc_refusal::{IpcAgentRunRefusal, IpcRefusal};
use workspace_runtime::flow_execution::{self, FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::{LiveWaitMode, await_live_work};
use workspace_runtime::flow_service::{FlowCheckpointBarrier, FlowService};
use workspace_runtime::flows::{
    MAX_FLOW_AGENTS, MAX_FLOW_EDGES, MAX_FLOW_NODES, MAX_FLOW_RETRIES, MAX_FLOW_STEPS,
    MAX_FLOW_YAML_BYTES, built_in_definition, ensure_builtin, export_yaml, import_yaml,
    render_draft_yaml, simulate, validate,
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

#[tokio::test]
async fn remote_version_sync_requires_atomic_execution_admission() {
    let directory = tempfile::tempdir().expect("flow store directory");
    let source = store::open_app_sql_store(&directory.path().join("source")).expect("source store");
    let target = store::open_app_sql_store(&directory.path().join("target")).expect("target store");
    let mut definition = built_in_definition();
    definition.id = "remote-flow-sync".to_owned();
    definition.name = "Remote flow first".to_owned();
    source.create_flow(definition.clone()).await.expect("create flow");
    source.save_flow_version(definition.id.clone(), validate).await.expect("first version");
    definition.name = "Remote flow second".to_owned();
    source.save_flow_draft(definition.clone()).await.expect("second draft");
    source.save_flow_version(definition.id.clone(), validate).await.expect("second version");
    let record = source.get_flow(definition.id.clone()).await.expect("source record");
    assert_eq!(record.versions.len(), 2);
    let first = record.versions[0].clone();
    let second = record.versions[1].clone();
    let first_execution = flow_execution::start(
        "remote-first".to_owned(),
        first.number,
        first.definition.clone(),
        package(),
        1,
    )
    .expect("first remote execution");
    let second_execution = flow_execution::start(
        "remote-second".to_owned(),
        second.number,
        second.definition.clone(),
        package(),
        2,
    )
    .expect("second remote execution");
    let (first_admitted, second_admitted) = tokio::join!(
        target.admit_flow_execution(first_execution.clone(), true, validate),
        target.admit_flow_execution(second_execution.clone(), true, validate),
    );
    assert_eq!(first_admitted.expect("first admission"), first_execution);
    assert_eq!(second_admitted.expect("second admission"), second_execution);
    let repeated = flow_execution::start(
        "remote-repeated".to_owned(),
        first.number,
        first.definition,
        package(),
        3,
    )
    .expect("repeated remote version");
    target
        .admit_flow_execution(repeated.clone(), true, validate)
        .await
        .expect("idempotent version");
    assert_eq!(
        target.get_flow_execution(repeated.id.clone()).await.expect("repeated admission"),
        repeated
    );
    let mut conflicting = second.definition;
    conflicting.name = "Conflicting remote version".to_owned();
    let refused = flow_execution::start(
        "remote-conflicting".to_owned(),
        second.number,
        conflicting,
        package(),
        4,
    )
    .expect("conflicting remote execution");
    assert_flow_rejection(
        target.admit_flow_execution(refused.clone(), true, validate).await,
        FlowRejection::ExecutionChanged,
    );
    assert_flow_rejection(
        target.get_flow_execution(refused.id).await,
        FlowRejection::ExecutionNotFound,
    );
    let copied = target.get_flow(definition.id).await.expect("target record");
    assert_eq!(copied.versions.len(), record.versions.len());
    assert_eq!(copied.versions, record.versions);
    assert_eq!(copied.summary.latest_version, record.summary.latest_version);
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
    revoke_during_plan: bool,
    remove_during_plan: bool,
    remove_after_authorization: AtomicBool,
    remove_after_metadata: AtomicBool,
}

impl FlowNodeRunner for ScopedStubFlowRunner {
    fn admit_repository(&self, repository_path: &str) -> shared_errors::Result<()> {
        let path = std::path::Path::new(repository_path);
        self.scope.require_granted_repository_path(path)?;
        let admission = if self.remove_after_metadata.swap(false, Ordering::SeqCst) {
            self.scope.admit_with_metadata_checkpoint(path, || {
                std::fs::remove_dir_all(path).expect("remove repository after metadata");
            })?
        } else if self.remove_after_authorization.swap(false, Ordering::SeqCst) {
            self.scope.admit_with_authorization_checkpoint(path, || {
                std::fs::remove_dir_all(path).expect("remove repository after authorization");
            })?
        } else {
            self.scope.admit(path)?
        };
        self.scope.with_valid_admission(&admission, || admission.with_binding(|| Ok(())))
    }

    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let result = self.inner.execute(node, execution, progress).await?;
            if self.revoke_during_plan && node.kind == FlowNodeType::AgentsPlan {
                assert!(self.scope.remove_repository_grant(&self.identity)?);
            }
            if self.remove_during_plan && node.kind == FlowNodeType::AgentsPlan {
                std::fs::remove_dir_all(&execution.package.repository_path)
                    .expect("remove repository during plan");
            }
            Ok(result)
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.inner.integrate(execution, progress)
    }
}

fn scoped_flow_fixture(
    revoke_during_plan: bool,
    remove_during_plan: bool,
) -> (tempfile::TempDir, Arc<store::SqlStore>, Arc<ScopedStubFlowRunner>, FlowPackage) {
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
        revoke_during_plan,
        remove_during_plan,
        remove_after_authorization: AtomicBool::new(false),
        remove_after_metadata: AtomicBool::new(false),
    });
    let mut package = package();
    package.repository_path = repository.to_str().expect("repository path").to_owned();
    (directory, store, runner, package)
}

#[tokio::test]
async fn vanished_repository_before_flow_start_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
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
async fn vanished_repository_after_authorization_during_flow_start_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    runner.remove_after_authorization.store(true, Ordering::SeqCst);
    let service = FlowService::new(Arc::clone(&store), runner);
    let unavailable =
        service.start(built_in_definition().id, 1, package).await.expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(
        store.get_flow_execution(unavailable.id.clone()).await.expect("persisted execution"),
        unavailable
    );
}

#[cfg(unix)]
#[tokio::test]
async fn vanished_repository_between_metadata_and_pin_during_flow_start_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    runner.remove_after_metadata.store(true, Ordering::SeqCst);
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
async fn missing_git_metadata_before_flow_start_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    std::fs::remove_dir_all(std::path::Path::new(&package.repository_path).join(".git"))
        .expect("remove Git metadata");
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
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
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
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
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
async fn vanished_repository_after_start_refuses_flow_approval_as_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    let repository = std::path::PathBuf::from(&package.repository_path);
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let started =
        service.start(built_in_definition().id, 1, package).await.expect("review checkpoint");
    std::fs::remove_dir_all(repository).expect("remove repository");
    let unavailable =
        service.approve(started.id.clone(), started.revision).await.expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(
        store.get_flow_execution(started.id).await.expect("persisted execution"),
        unavailable
    );
    assert_eq!(*runner.inner.integrations.lock().expect("integrations"), 0);
}

#[tokio::test]
async fn vanished_repository_before_delivery_approval_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    let repository = std::path::PathBuf::from(&package.repository_path);
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let review = service.start(built_in_definition().id, 1, package).await.expect("review");
    let delivery = service.approve(review.id, review.revision).await.expect("delivery");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    std::fs::remove_dir_all(repository).expect("remove repository");
    let unavailable = service
        .approve(delivery.id.clone(), delivery.revision)
        .await
        .expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(
        store.get_flow_execution(delivery.id).await.expect("persisted execution"),
        unavailable
    );
    assert_eq!(*runner.inner.integrations.lock().expect("integrations"), 0);
}

#[tokio::test]
async fn vanished_repository_before_resume_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    let repository = std::path::PathBuf::from(&package.repository_path);
    let service = FlowService::new(Arc::clone(&store), runner);
    ensure_builtin(&store).await.expect("built-in flow");
    let execution = flow_execution::start(
        shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex(),
        1,
        built_in_definition(),
        package,
        10,
    )
    .expect("execution");
    store.create_flow_execution(execution.clone()).await.expect("save execution");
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

#[tokio::test]
async fn revoked_grant_before_resume_preserves_interrupted_execution() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, false);
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    ensure_builtin(&store).await.expect("built-in flow");
    let execution = flow_execution::start(
        shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex(),
        1,
        built_in_definition(),
        package,
        10,
    )
    .expect("execution");
    store.create_flow_execution(execution.clone()).await.expect("save execution");
    let interrupted = service.get(execution.id.clone()).await.expect("interrupted execution");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    assert!(runner.scope.remove_repository_grant(&runner.identity).expect("revoke grant"));
    let error = service
        .resume(interrupted.id.clone(), interrupted.revision)
        .await
        .expect_err("ungranted repository");
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert_eq!(
        store.get_flow_execution(interrupted.id.clone()).await.expect("persisted execution"),
        interrupted
    );
}

#[tokio::test]
async fn revoked_grant_between_flow_nodes_stops_before_next_node() {
    let (_directory, store, runner, package) = scoped_flow_fixture(true, false);
    let service = FlowService::new(store, runner.clone());
    let error =
        service.start(built_in_definition().id, 1, package).await.expect_err("revoked grant");
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert_eq!(runner.inner.outcomes.lock().expect("outcomes").len(), 5);
    assert_eq!(*runner.inner.integrations.lock().expect("integrations"), 0);
}

#[tokio::test]
async fn vanished_repository_between_flow_nodes_persists_unavailable() {
    let (_directory, store, runner, package) = scoped_flow_fixture(false, true);
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let unavailable =
        service.start(built_in_definition().id, 1, package).await.expect("unavailable execution");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(
        store.get_flow_execution(unavailable.id.clone()).await.expect("persisted execution"),
        unavailable
    );
    assert_eq!(runner.inner.outcomes.lock().expect("outcomes").len(), 5);
    assert_eq!(*runner.inner.integrations.lock().expect("integrations"), 0);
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
            1,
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
    let mut execution =
        flow_execution::start("execution-1".to_owned(), 1, built_in_definition(), package(), 10)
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
    let mut execution =
        flow_execution::start("execution-2".to_owned(), 1, built_in_definition(), package(), 10)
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
    let execution =
        flow_execution::start("execution-3".to_owned(), 1, built_in_definition(), package(), 10)
            .expect("start execution");
    sql.create_flow_execution(execution.clone()).await.expect("save execution");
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

#[tokio::test]
async fn missing_repository_becomes_typed_unavailable_execution() {
    let mut execution = flow_execution::start(
        "execution-unavailable".to_owned(),
        1,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    flow_execution::drive(&UnavailableFlowRunner, &mut execution, 11)
        .await
        .expect("drive handles missing repository");
    assert_eq!(execution.state, FlowExecutionState::Unavailable);
    assert_eq!(execution.current_node_id, "plan");
    assert!(execution.events.len() >= 3);
}

struct IsolationRefusedFlowRunner {
    micro_vm_refusal: Option<MicroVmRefusal>,
    fail_at: FlowNodeType,
    steps: StubFlowRunner,
}

impl IsolationRefusedFlowRunner {
    fn error(&self) -> Error {
        Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable {
                required: "microVM".to_owned(),
                micro_vm_refusal: self.micro_vm_refusal,
            },
        }
    }
}

impl FlowNodeRunner for IsolationRefusedFlowRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        if node.kind == self.fail_at && node.kind != FlowNodeType::DeliveryIntegrate {
            return Box::pin(async move { Err(self.error()) });
        }
        self.steps.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        if self.fail_at == FlowNodeType::DeliveryIntegrate {
            return Box::pin(async move { Err(self.error()) });
        }
        self.steps.integrate(execution, progress)
    }
}

#[tokio::test]
async fn isolation_refusals_survive_flow_history_reload() {
    let reasons = [
        Some(MicroVmRefusal::MissingGuestImage),
        Some(MicroVmRefusal::InvalidGuestDigest),
        Some(MicroVmRefusal::MissingKvm),
        Some(MicroVmRefusal::WrongArchitecture),
        None,
    ];
    let stages =
        [FlowNodeType::AgentsPlan, FlowNodeType::DeliveryCleanup, FlowNodeType::DeliveryIntegrate];
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let mut surfaced = 0;
    let mut resumed = 0;
    for micro_vm_refusal in reasons {
        for fail_at in stages {
            let runner = IsolationRefusedFlowRunner {
                micro_vm_refusal,
                fail_at,
                steps: StubFlowRunner::new(&[
                    STUB_OUTCOME_COMPLETED,
                    STUB_OUTCOME_COMPLETED,
                    STUB_OUTCOME_ACCEPTED,
                    STUB_OUTCOME_COMPLETED,
                    STUB_OUTCOME_PASSED,
                ]),
            };
            let service = FlowService::new(Arc::clone(&store), Arc::new(runner));
            let mut execution = service
                .start(built_in_definition().id, 1, package())
                .await
                .expect("start execution");
            if fail_at != FlowNodeType::AgentsPlan {
                assert_eq!(execution.state, FlowExecutionState::WaitingReview);
                execution = service
                    .approve(execution.id, execution.revision)
                    .await
                    .expect("approve review");
                assert_eq!(execution.state, FlowExecutionState::WaitingDelivery);
                execution = service
                    .approve(execution.id, execution.revision)
                    .await
                    .expect("approve delivery");
            }
            assert_eq!(execution.state, FlowExecutionState::Unavailable);
            let expected = Some(IpcRefusal::AgentRun {
                reason: IpcAgentRunRefusal::IsolationUnavailable,
                micro_vm_refusal,
            });
            let failure = execution.events.last().expect("failed event");
            assert_eq!(failure.state, FlowNodeState::Failed);
            assert_eq!(failure.refusal, expected);
            let stored = store
                .get_flow_execution(execution.id.clone())
                .await
                .expect("reload failed execution");
            assert_eq!(stored, execution);
            if fail_at == FlowNodeType::DeliveryIntegrate {
                let retried = service
                    .resume(execution.id, execution.revision)
                    .await
                    .expect("resume approved integration");
                assert_eq!(retried.state, FlowExecutionState::Unavailable);
                assert!(retried.revision > stored.revision);
                assert_eq!(retried.events.last().expect("resumed failure").refusal, expected);
                assert_eq!(
                    store
                        .get_flow_execution(retried.id.clone())
                        .await
                        .expect("reload resumed failure"),
                    retried
                );
                resumed += 1;
            }
            surfaced += 1;
        }
    }
    assert!(surfaced > 0);
    assert_eq!(surfaced, reasons.len() * stages.len());
    assert!(resumed > 0);
    assert_eq!(resumed, reasons.len());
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

#[tokio::test]
async fn saved_execution_with_stub_provider_retries_then_approved_delivery_and_cleanup() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let runner = Arc::new(StubFlowRunner::new(&[
        "completed",
        "completed",
        "changes_needed",
        "completed",
        "accepted",
        "completed",
        "passed",
        "cleanup",
    ]));
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let review = service.start(built_in_definition().id, 1, package()).await.expect("review");
    assert_eq!(review.state, FlowExecutionState::WaitingReview);
    assert_eq!(review.current_node_id, "review");
    assert_eq!(
        review.nodes.iter().find(|node| node.node_id == "review").expect("review node").state,
        FlowNodeState::Waiting
    );
    assert_eq!(
        store.get_flow_execution(review.id.clone()).await.expect("persisted review"),
        review
    );
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 0);

    let delivery =
        service.approve(review.id.clone(), review.revision).await.expect("delivery checkpoint");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(delivery.current_node_id, "integrate");
    assert_eq!(
        delivery.nodes.iter().find(|node| node.node_id == "integrate").expect("gate node").state,
        FlowNodeState::Waiting
    );
    assert_eq!(
        store.get_flow_execution(delivery.id.clone()).await.expect("persisted delivery"),
        delivery
    );
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 0);

    let completed =
        service.approve(delivery.id.clone(), delivery.revision).await.expect("approved delivery");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(completed.current_node_id, "cleanup");
    assert_eq!(
        store.get_flow_execution(completed.id.clone()).await.expect("persisted completion"),
        completed
    );
    assert_eq!(*runner.integrations.lock().expect("integration lock"), 1);
    assert!(runner.outcomes.lock().expect("stub outcome lock").is_empty());

    let expected_nodes = [
        ("package", FlowNodeState::Completed, 1),
        ("plan", FlowNodeState::Completed, 1),
        ("implement", FlowNodeState::Completed, 2),
        ("review", FlowNodeState::Completed, 2),
        ("repair", FlowNodeState::Completed, 1),
        ("attention", FlowNodeState::Queued, 0),
        ("harvest", FlowNodeState::Completed, 1),
        ("integrate", FlowNodeState::Completed, 1),
        ("cleanup", FlowNodeState::Completed, 1),
    ];
    assert_eq!(completed.nodes.len(), expected_nodes.len());
    for (node_id, state, attempts) in expected_nodes {
        let node =
            completed.nodes.iter().find(|node| node.node_id == node_id).expect("persisted node");
        assert_eq!(node.state, state, "{node_id}");
        assert_eq!(node.attempts, attempts, "{node_id}");
    }

    let timeline: Vec<_> = completed
        .events
        .iter()
        .map(|event| (event.node_id.as_str(), event.state, event.outcome.as_deref()))
        .collect();
    assert_eq!(
        timeline,
        [
            ("package", FlowNodeState::Running, None),
            ("package", FlowNodeState::Completed, Some("received")),
            ("plan", FlowNodeState::Running, None),
            ("plan", FlowNodeState::Completed, Some("completed")),
            ("implement", FlowNodeState::Running, None),
            ("implement", FlowNodeState::Completed, Some("completed")),
            ("review", FlowNodeState::Running, None),
            ("review", FlowNodeState::Completed, Some("changes_needed")),
            ("repair", FlowNodeState::Running, None),
            ("repair", FlowNodeState::Completed, Some("retry")),
            ("implement", FlowNodeState::Running, None),
            ("implement", FlowNodeState::Completed, Some("completed")),
            ("review", FlowNodeState::Running, None),
            ("review", FlowNodeState::Waiting, Some("accepted")),
            ("review", FlowNodeState::Completed, Some("accepted")),
            ("harvest", FlowNodeState::Running, None),
            ("harvest", FlowNodeState::Completed, Some("completed")),
            ("integrate", FlowNodeState::Running, None),
            ("integrate", FlowNodeState::Waiting, Some("passed")),
            ("integrate", FlowNodeState::Waiting, Some("approved")),
            ("integrate", FlowNodeState::Completed, Some("passed")),
            ("cleanup", FlowNodeState::Running, None),
            ("cleanup", FlowNodeState::Completed, None),
        ]
    );
    assert!(!completed.events.is_empty());
    for (index, event) in completed.events.iter().enumerate() {
        assert_eq!(usize::try_from(event.sequence).expect("sequence fits usize"), index + 1);
    }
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

fn checkpoint_decision_cases()
-> [(FlowExecutionState, &'static [&'static str], FlowExecutionState, FlowExecutionState); 3] {
    [
        (
            FlowExecutionState::WaitingReview,
            &[
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_PASSED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
            ],
            FlowExecutionState::WaitingDelivery,
            FlowExecutionState::WaitingReview,
        ),
        (
            FlowExecutionState::WaitingDelivery,
            &[
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_PASSED,
                STUB_OUTCOME_CLEANUP,
            ],
            FlowExecutionState::Completed,
            FlowExecutionState::Rejected,
        ),
        (
            FlowExecutionState::WaitingGateRetry,
            &[
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_FAILED,
                STUB_OUTCOME_PASSED,
            ],
            FlowExecutionState::WaitingDelivery,
            FlowExecutionState::Rejected,
        ),
    ]
}

#[cfg(unix)]
#[tokio::test]
async fn approval_after_start_releases_an_inherited_driver_descriptor() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(StubFlowRunner::new(&[
        STUB_OUTCOME_COMPLETED,
        STUB_OUTCOME_COMPLETED,
        STUB_OUTCOME_ACCEPTED,
        STUB_OUTCOME_COMPLETED,
        STUB_OUTCOME_PASSED,
    ]));
    let barrier = Arc::new(FlowCheckpointBarrier {
        published: Notify::new(),
        release: Notify::new(),
        decision_waiting: Notify::new(),
        pause_published: AtomicBool::new(true),
        decision_registered: Notify::new(),
        release_decision: Notify::new(),
        pause_registered_decision: AtomicBool::new(false),
        decision_blocked: Notify::new(),
    });
    let service = Arc::new(
        FlowService::new(Arc::clone(&store), runner as Arc<dyn FlowNodeRunner>)
            .with_checkpoint_barrier_for_test(Arc::clone(&barrier)),
    );
    let flow_id = built_in_definition().id;
    let starting_service = Arc::clone(&service);
    let starting_id = flow_id.clone();
    let mut starting =
        tokio::spawn(async move { starting_service.start(starting_id, 1, package()).await });
    tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
        tokio::select! {
            () = barrier.published.notified() => {}
            result = &mut starting => panic!("start exited before review publication: {result:?}"),
        }
    })
    .await
    .expect("review published while driver owns its lock");
    let rows = store.list_flow_executions(flow_id).await.expect("published review");
    assert_eq!(rows.len(), 1);
    let review = rows[0].clone();
    assert_eq!(review.state, FlowExecutionState::WaitingReview);
    let inherited = FlowService::duplicate_active_driver_descriptor_for_test(&review.id)
        .expect("duplicate active driver descriptor");
    barrier.release.notify_one();
    let returned = tokio::time::timeout(PHASE_ENTRY_DEADLINE, starting)
        .await
        .expect("start deadline")
        .expect("start task")
        .expect("start result");
    assert_eq!(returned, review);
    let approved = tokio::time::timeout(
        PHASE_ENTRY_DEADLINE,
        service.approve(review.id.clone(), review.revision),
    )
    .await
    .expect("inherited descriptor blocked approval")
    .expect("approve published review");
    assert_eq!(approved.state, FlowExecutionState::WaitingDelivery);
    rustix::fs::fstat(&inherited).expect("inherited descriptor remains open");
}

#[tokio::test]
async fn checkpoint_decisions_wait_for_untracked_driver_after_prior_driver_returns() {
    let checkpoints = checkpoint_decision_cases();
    let decisions = [true, false];
    let expected = checkpoints.len() * decisions.len();
    let mut exercised = 0;
    for (checkpoint, outcomes, approved_state, rejected_state) in checkpoints {
        for approved in decisions {
            let directory = tempfile::tempdir().expect("flow data directory");
            let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
            let review_rejection_outcomes: &[&str] = &[
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
            ];
            let selected_outcomes = if checkpoint == FlowExecutionState::WaitingReview && !approved
            {
                review_rejection_outcomes
            } else {
                outcomes
            };
            let runner = Arc::new(StubFlowRunner::new(selected_outcomes));
            let preparation = FlowService::new(
                Arc::clone(&store),
                Arc::clone(&runner) as Arc<dyn FlowNodeRunner>,
            );
            let review = preparation
                .start(built_in_definition().id, 1, package())
                .await
                .expect("start flow");
            let waiting = if checkpoint == FlowExecutionState::WaitingReview {
                review
            } else {
                preparation
                    .approve(review.id, review.revision)
                    .await
                    .expect("advance to delivery checkpoint")
            };
            assert_eq!(waiting.state, checkpoint);
            let released = tokio::time::timeout(
                DRIVER_TEST_DEADLINE,
                store.wait_for_flow_execution_driver_lock(waiting.id.clone()),
            )
            .await
            .expect("prior driver release deadline")
            .expect("prior driver lock");
            assert!(
                store
                    .try_lock_flow_execution_driver(&waiting.id)
                    .expect("prior driver exclusivity")
                    .is_none()
            );
            drop(released);
            let barrier = Arc::new(FlowCheckpointBarrier {
                published: Notify::new(),
                release: Notify::new(),
                decision_waiting: Notify::new(),
                pause_published: AtomicBool::new(false),
                decision_registered: Notify::new(),
                release_decision: Notify::new(),
                pause_registered_decision: AtomicBool::new(false),
                decision_blocked: Notify::new(),
            });
            let service = Arc::new(
                FlowService::new(Arc::clone(&store), runner)
                    .with_checkpoint_barrier_for_test(Arc::clone(&barrier)),
            );
            let held = store
                .try_lock_flow_execution_driver(&waiting.id)
                .expect("driver lock")
                .expect("free driver lock");
            assert!(
                store
                    .try_lock_flow_execution_driver(&waiting.id)
                    .expect("contended driver lock")
                    .is_none()
            );
            let deciding_service = Arc::clone(&service);
            let deciding_id = waiting.id.clone();
            let deciding_revision = waiting.revision;
            let mut decision = tokio::spawn(async move {
                if approved {
                    deciding_service.approve(deciding_id, deciding_revision).await
                } else {
                    deciding_service.reject(deciding_id, deciding_revision).await
                }
            });
            tokio::time::timeout(DRIVER_TEST_DEADLINE, async {
                tokio::select! {
                    () = barrier.decision_waiting.notified() => {}
                    result = &mut decision => {
                        panic!("decision returned before untracked driver handoff: {result:?}")
                    }
                }
            })
            .await
            .expect("untracked driver handoff deadline");
            assert!(!decision.is_finished());
            assert_eq!(
                store.get_flow_execution(waiting.id.clone()).await.expect("held checkpoint"),
                waiting
            );
            drop(held);
            let advanced = tokio::time::timeout(DRIVER_TEST_DEADLINE, decision)
                .await
                .expect("decision deadline")
                .expect("decision task")
                .expect("decision result");
            assert_eq!(advanced.state, if approved { approved_state } else { rejected_state });
            assert_eq!(
                store.get_flow_execution(advanced.id.clone()).await.expect("stored result"),
                advanced
            );
            exercised += 1;
        }
    }
    assert!(exercised > 0);
    assert_eq!(exercised, expected);
}

#[tokio::test]
async fn checkpoint_decisions_wait_for_local_driver_publishing_checkpoint() {
    let checkpoints = checkpoint_decision_cases();
    let decisions = [true, false];
    let expected = checkpoints.len() * decisions.len();
    let mut exercised = 0;
    for (checkpoint, outcomes, approved_state, rejected_state) in checkpoints {
        for approved in decisions {
            let directory = tempfile::tempdir().expect("flow data directory");
            let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
            let review_rejection_outcomes: &[&str] = &[
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
                STUB_OUTCOME_COMPLETED,
                STUB_OUTCOME_ACCEPTED,
            ];
            let selected_outcomes = if checkpoint == FlowExecutionState::WaitingReview && !approved
            {
                review_rejection_outcomes
            } else {
                outcomes
            };
            let runner = Arc::new(StubFlowRunner::new(selected_outcomes));
            let barrier = Arc::new(FlowCheckpointBarrier {
                published: Notify::new(),
                release: Notify::new(),
                decision_waiting: Notify::new(),
                pause_published: AtomicBool::new(true),
                decision_registered: Notify::new(),
                release_decision: Notify::new(),
                pause_registered_decision: AtomicBool::new(false),
                decision_blocked: Notify::new(),
            });
            let service = Arc::new(
                FlowService::new(
                    Arc::clone(&store),
                    Arc::clone(&runner) as Arc<dyn FlowNodeRunner>,
                )
                .with_checkpoint_barrier_for_test(Arc::clone(&barrier)),
            );
            let flow_id = built_in_definition().id;
            let mut previous = if checkpoint == FlowExecutionState::WaitingReview {
                let starting_service = Arc::clone(&service);
                let starting_id = flow_id.clone();
                tokio::spawn(async move { starting_service.start(starting_id, 1, package()).await })
            } else {
                let preparation = FlowService::new(
                    Arc::clone(&store),
                    Arc::clone(&runner) as Arc<dyn FlowNodeRunner>,
                );
                let review =
                    preparation.start(flow_id.clone(), 1, package()).await.expect("start review");
                let released = tokio::time::timeout(
                    DRIVER_TEST_DEADLINE,
                    store.wait_for_flow_execution_driver_lock(review.id.clone()),
                )
                .await
                .expect("prior driver release deadline")
                .expect("prior driver lock");
                assert!(
                    store
                        .try_lock_flow_execution_driver(&review.id)
                        .expect("prior driver exclusivity")
                        .is_none()
                );
                drop(released);
                let advancing_service = Arc::clone(&service);
                tokio::spawn(
                    async move { advancing_service.approve(review.id, review.revision).await },
                )
            };
            tokio::time::timeout(DRIVER_TEST_DEADLINE, async {
                tokio::select! {
                    () = barrier.published.notified() => {}
                    result = &mut previous => {
                        panic!("driver returned before publishing checkpoint: {result:?}")
                    }
                }
            })
            .await
            .expect("checkpoint publication deadline");
            let rows = store.list_flow_executions(flow_id).await.expect("published checkpoint");
            assert_eq!(rows.len(), 1);
            let waiting = rows[0].clone();
            assert_eq!(waiting.state, checkpoint);
            assert!(
                store
                    .try_lock_flow_execution_driver(&waiting.id)
                    .expect("published driver lock")
                    .is_none()
            );
            let deciding_service = Arc::clone(&service);
            let deciding_id = waiting.id.clone();
            let deciding_revision = waiting.revision;
            let mut decision = tokio::spawn(async move {
                if approved {
                    deciding_service.approve(deciding_id, deciding_revision).await
                } else {
                    deciding_service.reject(deciding_id, deciding_revision).await
                }
            });
            tokio::time::timeout(DRIVER_TEST_DEADLINE, async {
                tokio::select! {
                    () = barrier.decision_waiting.notified() => {}
                    result = &mut decision => {
                        panic!("decision returned before driver handoff: {result:?}")
                    }
                }
            })
            .await
            .expect("decision handoff deadline");
            assert!(!decision.is_finished());
            assert_eq!(
                store.get_flow_execution(waiting.id.clone()).await.expect("held checkpoint"),
                waiting
            );
            barrier.release.notify_one();
            let returned = tokio::time::timeout(DRIVER_TEST_DEADLINE, previous)
                .await
                .expect("publishing driver deadline")
                .expect("publishing driver task")
                .expect("publishing driver result");
            assert_eq!(returned, waiting);
            let advanced = tokio::time::timeout(DRIVER_TEST_DEADLINE, decision)
                .await
                .expect("decision deadline")
                .expect("decision task")
                .expect("decision result");
            assert_eq!(advanced.state, if approved { approved_state } else { rejected_state });
            assert_eq!(
                store.get_flow_execution(advanced.id.clone()).await.expect("stored result"),
                advanced
            );
            exercised += 1;
        }
    }
    assert!(exercised > 0);
    assert_eq!(exercised, expected);
}

#[tokio::test]
async fn concurrent_checkpoint_decision_returns_while_first_driver_is_live() {
    let decisions = [true, false];
    let expected = decisions.len();
    let mut exercised = 0;
    for approved in decisions {
        let directory = tempfile::tempdir().expect("flow data directory");
        let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
        let runner = Arc::new(BlockedPhaseRunner {
            phase: FlowNodeType::DeliveryIntegrate,
            entered: Notify::new(),
            cancelled: Notify::new(),
            release: Notify::new(),
            effects: AtomicUsize::new(0),
            cleanups: AtomicUsize::new(0),
        });
        let barrier = Arc::new(FlowCheckpointBarrier {
            published: Notify::new(),
            release: Notify::new(),
            decision_waiting: Notify::new(),
            pause_published: AtomicBool::new(false),
            decision_registered: Notify::new(),
            release_decision: Notify::new(),
            pause_registered_decision: AtomicBool::new(true),
            decision_blocked: Notify::new(),
        });
        let service = Arc::new(
            FlowService::new(Arc::clone(&store), runner.clone())
                .with_checkpoint_barrier_for_test(Arc::clone(&barrier)),
        );
        let review =
            service.start(built_in_definition().id, 1, package()).await.expect("review checkpoint");
        assert_eq!(review.state, FlowExecutionState::WaitingReview);
        let first_service = Arc::clone(&service);
        let first_id = review.id.clone();
        let first_revision = review.revision;
        let mut first =
            tokio::spawn(async move { first_service.approve(first_id, first_revision).await });
        tokio::time::timeout(DRIVER_TEST_DEADLINE, barrier.decision_registered.notified())
            .await
            .expect("first decision registered");
        assert_eq!(
            store.get_flow_execution(review.id.clone()).await.expect("waiting checkpoint"),
            review
        );
        let second_service = Arc::clone(&service);
        let second_id = review.id.clone();
        let second_revision = review.revision;
        let second = tokio::spawn(async move {
            if approved {
                second_service.approve(second_id, second_revision).await
            } else {
                second_service.reject(second_id, second_revision).await
            }
        });
        tokio::time::timeout(DRIVER_TEST_DEADLINE, barrier.decision_blocked.notified())
            .await
            .expect("second decision waits for claim");
        assert!(!second.is_finished());
        barrier.release_decision.notify_one();
        tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.entered.notified())
            .await
            .expect("first driver entered live work");
        assert!(!first.is_finished());
        assert_eq!(
            store.get_flow_execution(review.id.clone()).await.expect("live execution").state,
            FlowExecutionState::Running
        );
        let second_result = tokio::time::timeout(DRIVER_TEST_DEADLINE, second)
            .await
            .expect("second decision deadline")
            .expect("second decision task");
        assert_flow_rejection(second_result, FlowRejection::Checkpoint);
        assert!(!first.is_finished());
        runner.release.notify_one();
        let advanced = tokio::time::timeout(DRIVER_TEST_DEADLINE, &mut first)
            .await
            .expect("first decision deadline")
            .expect("first decision task")
            .expect("first decision result");
        assert_eq!(advanced.state, FlowExecutionState::WaitingDelivery);
        exercised += 1;
    }
    assert!(exercised > 0);
    assert_eq!(exercised, expected);
}

#[tokio::test]
async fn orphaned_running_execution_interrupts_resumes_and_stops() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    ensure_builtin(store.as_ref()).await.expect("seed flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let running = flow_execution::start(id.clone(), 1, built_in_definition(), package(), 10)
        .expect("start execution");
    store.create_flow_execution(running).await.expect("save running execution");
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
    let running = flow_execution::start(id.clone(), 1, built_in_definition(), package(), 10)
        .expect("start execution");
    store.create_flow_execution(running).await.expect("save running execution");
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

#[tokio::test]
async fn missing_repository_during_stop_becomes_unavailable_execution() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    ensure_builtin(store.as_ref()).await.expect("seed flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let running = flow_execution::start(id.clone(), 1, built_in_definition(), package(), 10)
        .expect("start execution");
    store.create_flow_execution(running).await.expect("save running execution");
    let service = FlowService::new(Arc::clone(&store), Arc::new(UnavailableFlowRunner));
    let unavailable = service.stop(id.clone(), 0).await.expect("typed unavailable stop");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(store.get_flow_execution(id).await.expect("stored stop state"), unavailable);
}

#[tokio::test]
async fn remote_stop_cleanup_failure_returns_persisted_unavailable_execution() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    ensure_builtin(store.as_ref()).await.expect("seed flow");
    let id = shared_types::agent_runtime::AgentRunId::generate().expect("execution id").to_hex();
    let running = flow_execution::start(id.clone(), 1, built_in_definition(), package(), 10)
        .expect("start execution");
    store.create_flow_execution(running).await.expect("save running execution");
    let service = FlowService::new(Arc::clone(&store), Arc::new(UnavailableFlowRunner));
    let unavailable = service.stop_remote(id.clone(), 0).await.expect("remote stop result");
    assert_eq!(unavailable.state, FlowExecutionState::Unavailable);
    assert_eq!(store.get_flow_execution(id).await.expect("stored stop state"), unavailable);
}

const DRIVER_TEST_DEADLINE: Duration = Duration::from_secs(5);
const PHASE_ENTRY_DEADLINE: Duration = Duration::from_secs(60);

struct BlockedFlowRunner {
    entered: Notify,
    cancelled: Notify,
    release: Notify,
    cancellation_release: Option<Notify>,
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
                            if let Some(release) = &self.cancellation_release {
                                release.notified().await;
                            }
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
        cancellation_release: None,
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

struct BlockedPhaseRunner {
    phase: FlowNodeType,
    entered: Notify,
    cancelled: Notify,
    release: Notify,
    effects: AtomicUsize,
    cleanups: AtomicUsize,
}

impl FlowNodeRunner for BlockedPhaseRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            if node.kind == self.phase {
                self.entered.notify_one();
                let outcome = match node.kind {
                    FlowNodeType::AgentsReview => "accepted",
                    FlowNodeType::DeliveryIntegrate => "passed",
                    _ => "completed",
                };
                let work = async {
                    tokio::select! {
                        () = progress.cancelled(), if self.phase == FlowNodeType::DeliveryIntegrate => {
                            self.cancelled.notify_one();
                            Ok(FlowNodeResult::new(outcome))
                        }
                        () = self.release.notified() => {
                            self.effects.fetch_add(1, Ordering::SeqCst);
                            Ok(FlowNodeResult::new(outcome))
                        }
                    }
                };
                let mode = if self.phase == FlowNodeType::DeliveryIntegrate {
                    LiveWaitMode::Finish
                } else {
                    LiveWaitMode::Abort
                };
                return await_live_work(progress, work, mode, async {
                    self.cancelled.notify_one();
                    Ok(())
                })
                .await;
            }
            let mut result = FlowNodeResult::new(match node.kind {
                FlowNodeType::AgentsReview => "accepted",
                FlowNodeType::DeliveryIntegrate => "passed",
                _ => "completed",
            });
            if node.kind == FlowNodeType::AgentsPlan {
                result.plan = execution.package.plan.clone();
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
async fn stop_acknowledges_blocked_live_work_in_each_phase() {
    let phases = [
        (FlowNodeType::AgentsPlan, false, false),
        (FlowNodeType::AgentsRun, false, false),
        (FlowNodeType::AgentsReview, false, false),
        (FlowNodeType::DeliveryIntegrate, false, false),
        (FlowNodeType::DeliveryIntegrate, true, false),
        #[cfg(unix)]
        (FlowNodeType::DeliveryIntegrate, false, true),
    ];
    let populated = phases
        .iter()
        .filter(|(phase, _, _)| built_in_definition().nodes.iter().any(|node| node.kind == *phase))
        .count();
    assert!(populated > 0);
    assert_eq!(populated, phases.len());
    for (phase, contend_review_driver, preacquire_review_driver) in phases {
        let directory = tempfile::tempdir().expect("flow data directory");
        let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
        let runner = Arc::new(BlockedPhaseRunner {
            phase,
            entered: Notify::new(),
            cancelled: Notify::new(),
            release: Notify::new(),
            effects: AtomicUsize::new(0),
            cleanups: AtomicUsize::new(0),
        });
        let barrier = Arc::new(FlowCheckpointBarrier {
            published: Notify::new(),
            release: Notify::new(),
            decision_waiting: Notify::new(),
            pause_published: AtomicBool::new(contend_review_driver || preacquire_review_driver),
            decision_registered: Notify::new(),
            release_decision: Notify::new(),
            pause_registered_decision: AtomicBool::new(
                contend_review_driver || preacquire_review_driver,
            ),
            decision_blocked: Notify::new(),
        });
        let service = Arc::new(
            FlowService::new(Arc::clone(&store), Arc::clone(&runner) as Arc<dyn FlowNodeRunner>)
                .with_checkpoint_barrier_for_test(Arc::clone(&barrier)),
        );
        let id = built_in_definition().id;
        let mut driver = if phase == FlowNodeType::DeliveryIntegrate {
            let (review, approval) = if contend_review_driver {
                let starting_service = Arc::clone(&service);
                let starting_id = id.clone();
                let mut starting =
                    tokio::spawn(
                        async move { starting_service.start(starting_id, 1, package()).await },
                    );
                tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
                    tokio::select! {
                        () = barrier.published.notified() => {}
                        result = &mut starting => panic!("driver exited before review publication: {result:?}"),
                    }
                })
                .await
                .expect("review published while driver owns lock");
                let rows = store.list_flow_executions(id.clone()).await.expect("published review");
                assert_eq!(rows.len(), 1);
                let review = rows[0].clone();
                assert_eq!(review.state, FlowExecutionState::WaitingReview);
                assert!(
                    store
                        .try_lock_flow_execution_driver(&review.id)
                        .expect("published driver lock")
                        .is_none()
                );
                let approval_service = Arc::clone(&service);
                let approval_id = review.id.clone();
                let approval_revision = review.revision;
                let mut approval = tokio::spawn(async move {
                    approval_service.approve(approval_id, approval_revision).await
                });
                tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
                    tokio::select! {
                        () = barrier.decision_waiting.notified() => {}
                        result = &mut approval => panic!("approval exited before driver handoff: {result:?}"),
                    }
                })
                .await
                .expect("approval waits for publishing driver");
                assert!(!approval.is_finished());
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("held review"),
                    review
                );
                barrier.release.notify_one();
                let returned = tokio::time::timeout(PHASE_ENTRY_DEADLINE, starting)
                    .await
                    .expect("publishing driver deadline")
                    .expect("publishing driver task")
                    .expect("publishing driver result");
                assert_eq!(returned, review);
                tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
                    tokio::select! {
                        () = barrier.decision_registered.notified() => {}
                        result = &mut approval => panic!("approval exited before post-lock validation: {result:?}"),
                    }
                })
                .await
                .expect("approval registered after driver handoff");
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("post-lock review"),
                    review
                );
                assert!(!approval.is_finished());
                barrier.release_decision.notify_one();
                (review, approval)
            } else {
                #[cfg(unix)]
                let mut inherited_review_driver = None;
                #[cfg(unix)]
                let review = if preacquire_review_driver {
                    let starting_service = Arc::clone(&service);
                    let starting_id = id.clone();
                    let mut starting = tokio::spawn(async move {
                        starting_service.start(starting_id, 1, package()).await
                    });
                    tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
                        tokio::select! {
                            () = barrier.published.notified() => {}
                            result = &mut starting => panic!("driver exited before review publication: {result:?}"),
                        }
                    })
                    .await
                    .expect("review published while driver owns lock");
                    let rows =
                        store.list_flow_executions(id.clone()).await.expect("published review");
                    assert_eq!(rows.len(), 1);
                    let review = rows[0].clone();
                    assert_eq!(review.state, FlowExecutionState::WaitingReview);
                    inherited_review_driver = Some(
                        FlowService::duplicate_active_driver_descriptor_for_test(&review.id)
                            .expect("duplicate active review driver descriptor"),
                    );
                    barrier.release.notify_one();
                    let returned = tokio::time::timeout(PHASE_ENTRY_DEADLINE, starting)
                        .await
                        .expect("publishing driver deadline")
                        .expect("publishing driver task")
                        .expect("publishing driver result");
                    assert_eq!(returned, review);
                    returned
                } else {
                    service.start(id.clone(), 1, package()).await.expect("review checkpoint")
                };
                #[cfg(not(unix))]
                let review =
                    service.start(id.clone(), 1, package()).await.expect("review checkpoint");
                assert_eq!(review.state, FlowExecutionState::WaitingReview);
                assert_eq!(
                    store.get_flow_execution(review.id.clone()).await.expect("stored review"),
                    review
                );
                let previous_driver = store
                    .try_lock_flow_execution_driver(&review.id)
                    .expect("review driver lock")
                    .expect("review driver released after start");
                drop(previous_driver);
                let approval_service = Arc::clone(&service);
                let approval_id = review.id.clone();
                let approval_revision = review.revision;
                let approval = if preacquire_review_driver {
                    let lock = store
                        .try_lock_flow_execution_driver(&review.id)
                        .expect("pre-acquired review driver lock")
                        .expect("review driver available after start");
                    tokio::spawn(async move {
                        approval_service
                            .approve_with_driver_lock_for_test(approval_id, approval_revision, lock)
                            .await
                    })
                } else {
                    tokio::spawn(async move {
                        approval_service.approve(approval_id, approval_revision).await
                    })
                };
                if preacquire_review_driver {
                    let mut approval = approval;
                    tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
                        tokio::select! {
                            () = barrier.decision_registered.notified() => {}
                            result = &mut approval => panic!("pre-acquired approval exited before post-lock validation: {result:?}"),
                        }
                    })
                    .await
                    .expect("pre-acquired approval registered driver");
                    assert_eq!(
                        store
                            .get_flow_execution(review.id.clone())
                            .await
                            .expect("post-lock review"),
                        review
                    );
                    #[cfg(unix)]
                    rustix::fs::fstat(
                        inherited_review_driver
                            .as_ref()
                            .expect("inherited review driver descriptor"),
                    )
                    .expect("inherited review driver descriptor remains open");
                    assert!(!approval.is_finished());
                    barrier.release_decision.notify_one();
                    (review, approval)
                } else {
                    (review, approval)
                }
            };
            assert_eq!(review.state, FlowExecutionState::WaitingReview);
            approval
        } else {
            let service = Arc::clone(&service);
            let flow_id = id.clone();
            tokio::spawn(async move { service.start(flow_id, 1, package()).await })
        };
        tokio::time::timeout(PHASE_ENTRY_DEADLINE, async {
            tokio::select! {
                result = &mut driver => {
                    let stored = store.list_flow_executions(id.clone()).await;
                    panic!("driver exited before {phase:?} entered: {result:?}; stored: {stored:#?}");
                }
                () = runner.entered.notified() => {}
            }
        })
        .await
        .expect("blocked phase entered");
        let rows = store.list_flow_executions(id).await.expect("running execution");
        assert_eq!(rows.len(), 1);
        let active = &rows[0];
        if phase == FlowNodeType::DeliveryIntegrate {
            assert!(matches!(
                service.approve(active.id.clone(), active.revision).await,
                Err(Error::Flow { reason: FlowRejection::Checkpoint })
            ));
            assert_eq!(
                store
                    .get_flow_execution(active.id.clone())
                    .await
                    .expect("execution after refused approval"),
                *active
            );
        }
        let stopped = tokio::time::timeout(
            DRIVER_TEST_DEADLINE,
            service.stop(active.id.clone(), active.revision),
        )
        .await
        .expect("stop deadline")
        .expect("stop blocked phase");
        tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.cancelled.notified())
            .await
            .expect("stub observed cancellation");
        runner.release.notify_one();
        assert!(matches!(
            tokio::time::timeout(DRIVER_TEST_DEADLINE, driver)
                .await
                .expect("driver deadline")
                .expect("driver join"),
            Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
        ));
        assert_eq!(runner.effects.load(Ordering::SeqCst), 0);
        assert_eq!(runner.cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(stopped.state, FlowExecutionState::Stopped);
        assert_eq!(
            store.get_flow_execution(stopped.id).await.expect("stored execution").state,
            FlowExecutionState::Stopped
        );
    }
}

struct PartialTaskRunner {
    run_id: String,
}

impl FlowNodeRunner for PartialTaskRunner {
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
                    progress
                        .record_run(
                            execution,
                            self.run_id.clone(),
                            shared_types::flow::FlowNodeRunRole::Author,
                        )
                        .await?;
                    progress
                        .record_task(execution, self.run_id.clone(), "task-one".to_owned())
                        .await?;
                    Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable })
                }
                _ => Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable }),
            }
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable }) })
    }
}

#[tokio::test]
async fn completed_task_links_survive_a_later_task_failure() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open flow store"));
    let run_id = shared_types::agent_runtime::AgentRunId::generate().expect("run id").to_hex();
    let service = FlowService::new(
        Arc::clone(&store),
        Arc::new(PartialTaskRunner { run_id: run_id.clone() }),
    );
    let mut input = package();
    input.plan = Some(vec!["first".to_owned(), "second".to_owned()]);
    let execution =
        service.start(built_in_definition().id, 1, input).await.expect("start execution");
    assert_eq!(execution.state, FlowExecutionState::Unavailable);
    let failure = execution.events.last().expect("failed flow event");
    assert_eq!(failure.node_id, "implement");
    assert_eq!(failure.state, shared_types::flow::FlowNodeState::Failed);
    assert_eq!(
        failure.outcome.as_deref(),
        Some(Error::Flow { reason: FlowRejection::ExecutionUnavailable }.to_string().as_str())
    );
    let worker =
        execution.nodes.iter().find(|node| node.node_id == "implement").expect("worker node");
    assert_eq!(worker.run_ids().count(), 1);
    assert_eq!(worker.local_pull_request_ids().count(), worker.run_ids().count());
    assert_eq!(worker.run_ids().cloned().collect::<Vec<_>>(), std::slice::from_ref(&run_id));
    assert_eq!(worker.local_pull_request_ids().cloned().collect::<Vec<_>>(), ["task-one"]);
    let linked = store
        .get_flow_execution_for_run(run_id)
        .await
        .expect("find run link")
        .expect("linked execution");
    assert_eq!(linked.id, execution.id);
    assert_eq!(linked.state, FlowExecutionState::Unavailable);
    assert_eq!(linked.events.last(), Some(failure));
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

struct UnavailableIntegrationRunner(StubFlowRunner);

impl FlowNodeRunner for UnavailableIntegrationRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        self.0.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Err(Error::RepositoryPathUnavailable { path: "/tmp/missing".into() }) })
    }
}

#[tokio::test]
async fn failed_delivery_integration_becomes_typed_unavailable_state() {
    let runner = UnavailableIntegrationRunner(StubFlowRunner::new(&[
        "completed",
        "completed",
        "accepted",
        "completed",
        "passed",
    ]));
    let mut execution = flow_execution::start(
        "execution-integration-unavailable".to_owned(),
        1,
        built_in_definition(),
        package(),
        10,
    )
    .expect("start execution");
    flow_execution::drive(&runner, &mut execution, 11).await.expect("reach review checkpoint");
    flow_execution::approve(&runner, &mut execution, 12).await.expect("reach delivery checkpoint");
    assert_eq!(execution.state, FlowExecutionState::WaitingDelivery);
    flow_execution::approve(&runner, &mut execution, 13)
        .await
        .expect("record unavailable integration");
    assert_eq!(execution.state, FlowExecutionState::Unavailable);
    let integration =
        execution.nodes.iter().find(|node| node.node_id == "integrate").expect("integration node");
    assert_eq!(integration.state, shared_types::flow::FlowNodeState::Failed);
    let failure = execution.events.last().expect("failed integration event");
    assert_eq!(failure.node_id, integration.node_id);
    assert_eq!(
        failure.outcome.as_deref(),
        Some(Error::RepositoryPathUnavailable { path: "/tmp/missing".into() }.to_string().as_str())
    );
    assert!(execution.events.len() >= execution.definition.nodes.len());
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
fn built_in_flow_matches_the_delivery_graph() {
    let definition = built_in_definition();
    assert_eq!(definition.nodes.len(), 9);
    assert_eq!(definition.edges.len(), 11);
    let value = serde_json::to_value(&definition).expect("serialize built-in flow");
    let nodes = value["nodes"].as_array().expect("nodes array");
    assert_eq!(nodes.len(), 9);
    let packages: Vec<_> = nodes.iter().filter(|node| node["id"] == "package").collect();
    assert_eq!(packages.len(), 1);
    assert!(packages.iter().all(|node| node.get("settings").is_none()));
    validate(&definition).expect("built-in flow is valid");
}

#[tokio::test]
async fn built_in_flow_is_seeded_once_for_gui_and_cli() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let sql = store::open_peer_sql_store(directory.path()).expect("open flow store");
    ensure_builtin(&sql).await.expect("first seed");
    ensure_builtin(&sql).await.expect("second seed");
    let rows = sql.list_flows().await.expect("list flows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, built_in_definition().id);
    assert_eq!(rows[0].latest_version, 1);
}

#[test]
fn validation_rejects_unsupported_schema_version() {
    let mut definition = built_in_definition();
    definition.version += 1;
    rejects(&definition, FlowRejection::Version);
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
fn validation_rejects_invalid_limits() {
    let mut definition = built_in_definition();
    definition.limits.max_parallel_agents = 0;
    rejects(&definition, FlowRejection::Limits);
}

#[test]
fn validation_rejects_agent_cap() {
    let mut definition = built_in_definition();
    definition.limits.max_parallel_agents = MAX_FLOW_AGENTS + 1;
    rejects(&definition, FlowRejection::Limits);
}

#[test]
fn validation_rejects_step_cap() {
    let mut definition = built_in_definition();
    definition.limits.max_steps = MAX_FLOW_STEPS + 1;
    rejects(&definition, FlowRejection::Limits);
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
fn validation_rejects_edge_count_cap() {
    let mut definition = built_in_definition();
    let source = definition.edges[0].clone();
    definition.edges = vec![source; MAX_FLOW_EDGES + 1];
    assert_eq!(definition.edges.len(), MAX_FLOW_EDGES + 1);
    rejects(&definition, FlowRejection::Size);
}

#[test]
fn validation_rejects_duplicate_node_ids() {
    let mut definition = built_in_definition();
    definition.nodes[1].id = definition.nodes[0].id.clone();
    rejects(&definition, FlowRejection::NodeId);
}

#[test]
fn validation_rejects_invalid_node_position() {
    let mut definition = built_in_definition();
    definition.nodes[0].position.x = -1;
    rejects(&definition, FlowRejection::NodeShape);
}

#[test]
fn validation_rejects_unknown_settings() {
    let mut definition = built_in_definition();
    definition.nodes[0].settings.max_attempts = Some(1);
    rejects(&definition, FlowRejection::Settings);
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
fn validation_rejects_retry_cap() {
    let mut definition = built_in_definition();
    let retry = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::ControlRetry)
        .expect("retry node");
    retry.settings.max_attempts = Some(MAX_FLOW_RETRIES + 1);
    rejects(&definition, FlowRejection::Settings);
}

#[test]
fn validation_requires_exactly_one_trigger() {
    let mut definition = built_in_definition();
    definition.nodes[1].kind = FlowNodeType::PackageReceived;
    rejects(&definition, FlowRejection::Trigger);
}

#[test]
fn validation_rejects_an_incoming_trigger_edge() {
    let mut definition = built_in_definition();
    let edge = definition
        .edges
        .iter_mut()
        .find(|edge| edge.from == "repair" && edge.outcome == "exhausted")
        .expect("repair exhausted edge");
    edge.to = "package".to_owned();
    rejects(&definition, FlowRejection::Trigger);
}

#[test]
fn validation_requires_a_worker() {
    let mut definition = built_in_definition();
    let worker = definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("worker node");
    worker.kind = FlowNodeType::AgentsPlan;
    worker.settings = Default::default();
    rejects(&definition, FlowRejection::Worker);
}

#[test]
fn validation_rejects_unknown_edge_node() {
    let mut definition = built_in_definition();
    definition.edges[0].to = "missing".to_owned();
    rejects(&definition, FlowRejection::UnknownNode);
}

#[test]
fn validation_rejects_unknown_outcome() {
    let mut definition = built_in_definition();
    definition.edges[0].outcome = "unknown".to_owned();
    rejects(&definition, FlowRejection::UnknownOutcome);
}

#[test]
fn validation_rejects_duplicate_outcome() {
    let mut definition = built_in_definition();
    definition.edges.push(definition.edges[0].clone());
    rejects(&definition, FlowRejection::DuplicateOutcome);
}

#[test]
fn validation_requires_every_outcome_wired() {
    let mut definition = built_in_definition();
    definition.edges.retain(|edge| !(edge.from == "implement" && edge.outcome == "failed"));
    assert_eq!(definition.edges.len(), 10);
    rejects(&definition, FlowRejection::UnwiredOutcome);
}

#[test]
fn validation_rejects_unreachable_node() {
    let mut definition = built_in_definition();
    definition.nodes.push(FlowNode {
        id: "orphan".to_owned(),
        kind: FlowNodeType::ControlAttention,
        label: "Orphan".to_owned(),
        position: shared_types::flow::FlowPosition { x: 10, y: 10 },
        settings: Default::default(),
    });
    assert_eq!(definition.nodes.len(), 10);
    rejects(&definition, FlowRejection::Unreachable);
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
fn yaml_rejects_unknown_settings() {
    let yaml = export_yaml(&built_in_definition()).expect("export");
    let altered = yaml.replace("max_attempts: 2", "max_attempts: 2\n    command: injected");
    assert_ne!(altered, yaml);
    let refused = import_yaml(&altered);
    assert!(
        matches!(
            refused,
            Err(Error::Flow { reason: FlowRejection::YamlSyntax { line, column } })
                if line > 1 && column > 0
        ),
        "expected a located rejection, got {refused:?}"
    );
}

#[test]
fn yaml_rejects_size_cap() {
    let oversized = " ".repeat(MAX_FLOW_YAML_BYTES + 1);
    assert_flow_rejection(import_yaml(&oversized), FlowRejection::Yaml);
}

#[test]
fn draft_yaml_rejects_excess_nodes_before_rendering() {
    let mut definition = built_in_definition();
    let source = definition.nodes[0].clone();
    definition.nodes = vec![source; MAX_FLOW_NODES + 1];
    assert_eq!(definition.nodes.len(), MAX_FLOW_NODES + 1);
    assert_flow_rejection(render_draft_yaml(&definition), FlowRejection::Size);
}

#[test]
fn simulation_follows_success_path_without_workers() {
    let simulation = simulate(&built_in_definition(), BTreeMap::new()).expect("simulation");
    assert_eq!(simulation.events.len(), 7);
    let nodes: Vec<_> = simulation.events.iter().map(|event| event.node_id.as_str()).collect();
    assert_eq!(
        nodes,
        ["package", "plan", "implement", "review", "harvest", "integrate", "cleanup"]
    );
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

#[test]
fn simulation_rejects_unknown_choice() {
    let choices = BTreeMap::from([("implement".to_owned(), "unknown".to_owned())]);
    assert_flow_rejection(
        simulate(&built_in_definition(), choices),
        FlowRejection::SimulationChoice,
    );
}

#[test]
fn simulation_honors_the_step_limit() {
    let mut definition = built_in_definition();
    definition.limits.max_steps = 1;
    assert_flow_rejection(simulate(&definition, BTreeMap::new()), FlowRejection::SimulationLimit);
}

#[tokio::test]
async fn remote_stop_returns_after_cancellation_and_cleanup_are_persisted() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(BlockedFlowRunner {
        entered: Notify::new(),
        cancelled: Notify::new(),
        release: Notify::new(),
        cancellation_release: Some(Notify::new()),
        side_effects: AtomicUsize::new(0),
        cleanups: AtomicUsize::new(0),
    });
    let service = FlowService::new(Arc::clone(&store), runner.clone());
    let admitted = service
        .start_remote(built_in_definition().id, 1, package(), None)
        .await
        .expect("start remote flow");
    tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.entered.notified())
        .await
        .expect("driver reached blocked work");
    let active = service.get(admitted.id.clone()).await.expect("read active flow");
    let stop_id = active.id.clone();
    let stop_revision = active.revision;
    let stopped = tokio::spawn(async move { service.stop_remote(stop_id, stop_revision).await });
    tokio::time::timeout(DRIVER_TEST_DEADLINE, runner.cancelled.notified())
        .await
        .expect("driver observed cancellation");
    assert!(!stopped.is_finished());
    assert_eq!(runner.cleanups.load(Ordering::SeqCst), 0);
    assert_eq!(
        store.get_flow_execution(active.id.clone()).await.expect("pending cancellation").state,
        FlowExecutionState::Running
    );
    runner.cancellation_release.as_ref().expect("cancellation gate").notify_one();
    let stopped = tokio::time::timeout(DRIVER_TEST_DEADLINE, stopped)
        .await
        .expect("stop RPC returned within client timeout")
        .expect("stop task completed")
        .expect("stop accepted");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    assert_eq!(store.get_flow_execution(stopped.id.clone()).await.expect("stored stop"), stopped);
    assert_eq!(runner.cleanups.load(Ordering::SeqCst), 1);
    assert_eq!(runner.side_effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn remote_start_returns_admission_and_outlives_request_owner() {
    let directory = tempfile::tempdir().expect("flow data directory");
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("flow store"));
    let runner = Arc::new(BlockedFlowRunner {
        entered: Notify::new(),
        cancelled: Notify::new(),
        release: Notify::new(),
        cancellation_release: None,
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
    assert_flow_rejection(store.get_flow(spoofed.id).await, FlowRejection::NotFound);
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

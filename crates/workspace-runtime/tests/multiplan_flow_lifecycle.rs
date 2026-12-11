use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, FlowRejection, MultiplanRejection, Result};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNode, FlowPackage, MultiplanFlowApproval,
};
use shared_types::multiplan::{
    Multiplan, MultiplanBuildState, MultiplanCiStatus, MultiplanDependency,
    MultiplanDependencyKind, MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot,
};
use workspace_runtime::flow_execution::{self, FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::{flows, multiplan};

const MULTIPLAN: &str = "multiplan-lifecycle";
const FIRST: &str = "first";
const SECOND: &str = "second";
const REPOSITORY: &str = "11111111111111111111111111111111";
const INITIAL_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Fixture {
    _directory: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    path: String,
    gate: MultiplanFlowApproval,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("repository");
        let git = git2::Repository::init(&path).expect("repository");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
        store
            .upsert_repository(store::RepositoryRecord {
                id: store::RecordId::parse(REPOSITORY).expect("repository ID"),
                canonical_git_dir: store::LocalDirectoryPath::parse(
                    git.path().canonicalize().expect("Git directory").to_str().expect("path"),
                )
                .expect("directory path"),
                display_name: "Fixture".to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            })
            .await
            .expect("repository record");
        let mut snapshot = MultiplanSnapshot {
            multiplan: Multiplan {
                id: MULTIPLAN.to_owned(),
                title: "Lifecycle".to_owned(),
                revision: 1,
                content_hash: INITIAL_HASH.to_owned(),
                repository_ids: vec![REPOSITORY.to_owned()],
                agent_questions_enabled: false,
                goal: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            groups: vec![MultiplanGroup {
                id: "group".to_owned(),
                multiplan_id: MULTIPLAN.to_owned(),
                label: "Group".to_owned(),
                order: 0,
            }],
            prs: [FIRST, SECOND]
                .into_iter()
                .map(|id| MultiplanPr {
                    id: id.to_owned(),
                    multiplan_id: MULTIPLAN.to_owned(),
                    key: id.to_owned(),
                    source: MultiplanPrSource::Local { branch_ref: format!("refs/heads/{id}") },
                    repository_id: REPOSITORY.to_owned(),
                    repository: MultiplanRepository::unresolved(REPOSITORY),
                    repository_state: MultiplanRepositoryState::Available,
                    group_id: "group".to_owned(),
                    title: id.to_owned(),
                    stack_id: None,
                    stack_position: None,
                    status: MultiplanPrStatus::NotStarted,
                    ci: MultiplanCiStatus::Unknown,
                    live_state: None,
                    content_hash: INITIAL_HASH.to_owned(),
                    steps: Vec::new(),
                    verify_checks: Vec::new(),
                    size: MultiplanSize::S,
                    estimated_minutes: None,
                    updated_at_ms: 1,
                })
                .collect(),
            dependencies: vec![MultiplanDependency {
                id: format!("{FIRST}-{SECOND}-production"),
                multiplan_id: MULTIPLAN.to_owned(),
                from_pr_id: FIRST.to_owned(),
                to_pr_id: SECOND.to_owned(),
                kind: MultiplanDependencyKind::Production,
                evidence: None,
            }],
            questions: Vec::new(),
            decisions: Vec::new(),
            approvals: Vec::new(),
            read_marks: Vec::new(),
            build_window: None,
        };
        store::refresh_multiplan_content_hashes(&mut snapshot).expect("multiplan hashes");
        let hash =
            snapshot.prs.iter().find(|pr| pr.id == FIRST).expect("first PR").content_hash.clone();
        store::save_multiplan_at_revision(&store, snapshot, None).expect("multiplan");
        multiplan::approve(&store, MULTIPLAN, FIRST, 1, &hash).expect("approval");
        flows::ensure_builtin(&store).await.expect("flow");
        Self {
            _directory: directory,
            store,
            path: path.to_str().expect("path").to_owned(),
            gate: MultiplanFlowApproval {
                multiplan_id: MULTIPLAN.to_owned(),
                pr_id: FIRST.to_owned(),
                approved_content_hash: hash,
            },
        }
    }

    async fn package(&self) -> FlowPackage {
        multiplan::ready_build_package(&self.store, &self.gate, self.path.clone())
            .await
            .expect("package")
    }

    fn snapshot(&self) -> MultiplanSnapshot {
        let snapshot =
            store::load_multiplan(&self.store, MULTIPLAN).expect("load").expect("multiplan");
        assert_eq!(snapshot.prs.len(), 2);
        snapshot
    }

    fn status(&self) -> MultiplanPrStatus {
        self.snapshot().prs.iter().find(|pr| pr.id == FIRST).expect("first PR").status
    }
}

struct Runner {
    results: Mutex<VecDeque<Result<&'static str>>>,
}

impl Runner {
    fn outcomes(outcomes: &[&'static str]) -> Arc<Self> {
        Arc::new(Self {
            results: Mutex::new(outcomes.iter().map(|outcome| Ok(*outcome)).collect()),
        })
    }
}

impl FlowNodeRunner for Runner {
    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let outcome = self.results.lock().expect("results").pop_front().expect("result")?;
            Ok(FlowNodeResult::new(outcome))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn invalid_admission_never_claims_and_generic_start_cannot_duplicate() {
    let fixture = Fixture::new().await;
    let package = fixture.package().await;
    let revision = fixture.snapshot().multiplan.revision;
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    );
    fixture
        .store
        .set_flow_archived(flows::BUILTIN_FLOW_ID.to_owned(), true)
        .await
        .expect("archive");
    assert!(matches!(
        service.start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package.clone()).await,
        Err(Error::Flow { reason: FlowRejection::Checkpoint })
    ));
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    assert_eq!(fixture.snapshot().multiplan.revision, revision);
    assert_eq!(
        fixture
            .store
            .list_flow_executions(flows::BUILTIN_FLOW_ID.to_owned())
            .await
            .expect("executions")
            .len(),
        0
    );
    fixture
        .store
        .set_flow_archived(flows::BUILTIN_FLOW_ID.to_owned(), false)
        .await
        .expect("unarchive");
    let mut invalid = package.clone();
    invalid.target_branch = "refs/heads/unapproved".to_owned();
    assert!(matches!(
        service.start(flows::BUILTIN_FLOW_ID.to_owned(), 1, invalid).await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    assert_eq!(fixture.snapshot().multiplan.revision, revision);
    let first =
        service.start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package.clone()).await.expect("start");
    assert_eq!(first.state, FlowExecutionState::WaitingReview);
    assert!(matches!(
        service.start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package).await,
        Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })
    ));
    assert_eq!(
        fixture
            .store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
            .await
            .expect("multiplan executions")
            .len(),
        1
    );
}

#[tokio::test]
async fn delivery_checkpoint_and_integration_release_production_and_stack_dependencies() {
    let fixture = Fixture::new().await;
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted", "completed", "passed", "cleanup"]),
    );
    let started = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("start");
    assert_eq!(fixture.status(), MultiplanPrStatus::InProgress);
    let delivery =
        service.approve(started.id.clone(), started.revision).await.expect("review approval");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    let mut snapshot = fixture.snapshot();
    assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);
    assert_eq!(
        multiplan::build_state(&snapshot, SECOND).expect("production"),
        MultiplanBuildState::Ready
    );
    assert_eq!(snapshot.dependencies.len(), 1);
    snapshot.dependencies[0].kind = MultiplanDependencyKind::Stack;
    assert!(matches!(
        multiplan::build_state(&snapshot, SECOND).expect("stack"),
        MultiplanBuildState::Queued { .. }
    ));
    let finished =
        service.approve(delivery.id, delivery.revision).await.expect("delivery approval");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    assert_eq!(fixture.status(), MultiplanPrStatus::Merged);
    let mut snapshot = fixture.snapshot();
    assert_eq!(snapshot.dependencies.len(), 1);
    snapshot.dependencies[0].kind = MultiplanDependencyKind::Stack;
    assert_eq!(
        multiplan::build_state(&snapshot, SECOND).expect("merged stack"),
        MultiplanBuildState::Ready
    );
}

#[tokio::test]
async fn upstream_answer_change_blocks_started_dependent_delivery_before_reconciliation() {
    use shared_types::multiplan::{
        MultiplanAnswerRequest, MultiplanApprovalState, MultiplanAskRequest,
        MultiplanQuestionTransitionRequest,
    };
    use workspace_runtime::multiplan_questions;

    let mut fixture = Fixture::new().await;
    let asked = multiplan_questions::ask_question(
        &fixture.store,
        MultiplanAskRequest {
            multiplan_id: MULTIPLAN.to_owned(),
            pr_id: Some(FIRST.to_owned()),
            prompt: "Choose the implementation".to_owned(),
            options: vec!["First implementation".to_owned(), "Second implementation".to_owned()],
            recommended_option_index: None,
            recommendation_note: None,
            required: true,
            expected_revision: fixture.snapshot().multiplan.revision,
        },
        2,
    )
    .expect("ask upstream question");
    assert_eq!(asked.question.options.len(), 2);
    let answer = |revision, option: &str| MultiplanAnswerRequest {
        multiplan_id: MULTIPLAN.to_owned(),
        pr_id: Some(FIRST.to_owned()),
        question_id: asked.question.id.clone(),
        option_id: option.to_owned(),
        note: None,
        expected_revision: revision,
        expected_question_hash: asked.question.content_hash.clone(),
    };
    let answered = multiplan_questions::answer_question(
        &fixture.store,
        answer(asked.revision, &asked.question.options[0].id),
        "reviewer",
        3,
    )
    .expect("initial upstream answer");
    let hash = answered.pr_content_hash.expect("upstream content hash");
    multiplan::approve(&fixture.store, MULTIPLAN, FIRST, answered.revision, &hash)
        .expect("approve upstream answer");
    fixture.gate.approved_content_hash = hash;
    let upstream = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&[
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
        ]),
    );
    let started = upstream
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("upstream build");
    let prior_upstream =
        upstream.approve(started.id, started.revision).await.expect("upstream delivery checkpoint");
    assert_eq!(prior_upstream.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);

    let snapshot = fixture.snapshot();
    let dependent_hash =
        snapshot.prs.iter().find(|pr| pr.id == SECOND).expect("dependent").content_hash.clone();
    multiplan::approve(
        &fixture.store,
        MULTIPLAN,
        SECOND,
        snapshot.multiplan.revision,
        &dependent_hash,
    )
    .expect("approve dependent");
    let dependent_gate =
        multiplan::ready_build_gate(&fixture.store, MULTIPLAN, SECOND).expect("dependent gate");
    let dependent_package =
        multiplan::ready_build_package(&fixture.store, &dependent_gate, fixture.path.clone())
            .await
            .expect("dependent package");
    let dependent = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted", "completed", "passed", "cleanup"]),
    );
    let started = dependent
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, dependent_package)
        .await
        .expect("dependent build");
    let delivery = dependent.approve(started.id, started.revision).await.expect("dependent review");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);

    let reopened = multiplan_questions::reopen_question(
        &fixture.store,
        MultiplanQuestionTransitionRequest {
            multiplan_id: MULTIPLAN.to_owned(),
            pr_id: Some(FIRST.to_owned()),
            question_id: asked.question.id.clone(),
            expected_revision: fixture.snapshot().multiplan.revision,
            expected_question_hash: asked.question.content_hash.clone(),
        },
        4,
    )
    .expect("reopen upstream question");
    assert_eq!(fixture.status(), MultiplanPrStatus::WaitsYou);
    let changed = multiplan_questions::answer_question(
        &fixture.store,
        answer(reopened.revision, &asked.question.options[1].id),
        "reviewer",
        5,
    )
    .expect("change upstream answer");
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    let snapshot = fixture.snapshot();
    assert_eq!(snapshot.dependencies.len(), 1);
    assert_eq!(snapshot.approvals.len(), 2);
    assert_eq!(
        multiplan::approval_state(&snapshot, FIRST).expect("upstream approval"),
        MultiplanApprovalState::Changed
    );
    assert_eq!(
        multiplan::approval_state(&snapshot, SECOND).expect("dependent approval"),
        MultiplanApprovalState::Approved
    );
    let blocked = MultiplanBuildState::Queued {
        waiting_on_pr_ids: vec![FIRST.to_owned()],
        waiting_on_checks: false,
    };
    assert_eq!(multiplan::build_state(&snapshot, SECOND).expect("changed dependency"), blocked);
    assert!(matches!(
        dependent.approve(delivery.id.clone(), delivery.revision).await,
        Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })
    ));
    assert_eq!(
        fixture
            .store
            .get_flow_execution(prior_upstream.id.clone())
            .await
            .expect("unreconciled upstream")
            .state,
        FlowExecutionState::WaitingDelivery
    );
    let hash = changed.pr_content_hash.expect("changed upstream hash");
    multiplan::approve(&fixture.store, MULTIPLAN, FIRST, changed.revision, &hash)
        .expect("reapprove upstream");
    fixture.gate.approved_content_hash = hash;
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    assert_eq!(
        multiplan::build_state(&fixture.snapshot(), SECOND).expect("rebuild pending"),
        blocked
    );
    assert!(matches!(
        dependent.approve(delivery.id.clone(), delivery.revision).await,
        Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })
    ));
    let queue = multiplan::load_queued_builds(&fixture.store, MULTIPLAN).await.expect("queue");
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].pr_id, FIRST);
    assert_eq!(queue[0].build_state, MultiplanBuildState::Ready);
    assert_eq!(
        fixture.store.get_flow_execution(prior_upstream.id).await.expect("retired upstream").state,
        FlowExecutionState::Unavailable
    );
    let rebuilt = upstream
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("rebuild upstream");
    let built =
        upstream.approve(rebuilt.id, rebuilt.revision).await.expect("review rebuilt upstream");
    assert_eq!(built.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);
    let finished = dependent
        .approve(delivery.id, delivery.revision)
        .await
        .expect("deliver after upstream rebuild");
    assert_eq!(finished.state, FlowExecutionState::Completed);
}

#[tokio::test]
async fn failed_and_stopped_builds_release_the_claim_for_retry() {
    let fixture = Fixture::new().await;
    let failed_runner = Arc::new(Runner {
        results: Mutex::new(VecDeque::from([Err(Error::Flow { reason: FlowRejection::Package })])),
    });
    let failed = FlowService::new(Arc::clone(&fixture.store), failed_runner)
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("failed execution");
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&[
            "completed",
            "completed",
            "accepted",
            "completed",
            "completed",
            "accepted",
        ]),
    );
    let running = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("retry");
    let stopped = service.stop(running.id, running.revision).await.expect("stop");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    let restarted = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("restart");
    assert_eq!(restarted.state, FlowExecutionState::WaitingReview);
    assert_eq!(
        fixture
            .store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
            .await
            .expect("attempts")
            .len(),
        3
    );
}

#[tokio::test]
async fn interrupted_execution_cannot_resume_beside_a_replacement() {
    let fixture = Fixture::new().await;
    let initial = flow_execution::start(
        "22222222222222222222222222222222".to_owned(),
        1,
        flows::built_in_definition(),
        fixture.package().await,
        1,
    )
    .expect("execution");
    let initial = fixture
        .store
        .create_multiplan_flow_execution(initial, fixture.snapshot().multiplan.revision)
        .await
        .expect("claim");
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    );
    let interrupted = service.get(initial.id.clone()).await.expect("recover");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    let replacement = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("replacement");
    assert!(matches!(
        service.resume(interrupted.id, interrupted.revision).await,
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
    ));
    assert_eq!(fixture.status(), MultiplanPrStatus::InProgress);
    let executions = fixture
        .store
        .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
        .await
        .expect("executions");
    assert_eq!(executions.len(), 2);
    assert_eq!(executions[0].id, replacement.id);
}

#[tokio::test]
async fn insertion_failure_rolls_back_the_multiplan_claim() {
    let fixture = Fixture::new().await;
    let revision = fixture.snapshot().multiplan.revision;
    let execution = flow_execution::start(
        "33333333333333333333333333333333".to_owned(),
        1,
        flows::built_in_definition(),
        fixture.package().await,
        1,
    )
    .expect("execution");
    let mut unrelated = execution.clone();
    unrelated.package.multiplan_approval = None;
    fixture.store.create_flow_execution(unrelated).await.expect("existing execution");
    assert!(fixture.store.create_multiplan_flow_execution(execution, revision).await.is_err());
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    assert_eq!(fixture.snapshot().multiplan.revision, revision);
    let all = fixture
        .store
        .list_flow_executions(flows::BUILTIN_FLOW_ID.to_owned())
        .await
        .expect("all executions");
    assert_eq!(all.len(), 1);
    assert_eq!(
        fixture
            .store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
            .await
            .expect("multiplan executions")
            .len(),
        0
    );
}

#[tokio::test]
async fn multiplan_revision_guard_preserves_borrowed_cancellation_checkpoint() {
    let fixture = Fixture::new().await;
    let reached = std::cell::Cell::new(false);
    let outcome: Result<()> = store::with_multiplan_revision_guard(
        &fixture.store,
        MULTIPLAN.to_owned(),
        fixture.snapshot().multiplan.revision,
        || {
            reached.set(true);
            Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
        },
    );
    assert!(reached.get());
    assert!(matches!(outcome, Err(Error::Flow { reason: FlowRejection::ExecutionChanged })));
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
}

struct ChangingRunner {
    store: Arc<store::SqlStore>,
}

impl FlowNodeRunner for ChangingRunner {
    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let mut snapshot = store::load_multiplan(&self.store, MULTIPLAN)?.expect("multiplan");
            assert_eq!(snapshot.prs.len(), 2);
            let revision = snapshot.multiplan.revision;
            snapshot.prs.iter_mut().find(|pr| pr.id == FIRST).expect("PR").title =
                "Changed while running".to_owned();
            store::refresh_multiplan_content_hashes(&mut snapshot)?;
            snapshot.multiplan.revision += 1;
            store::save_multiplan_at_revision(&self.store, snapshot, revision)?;
            Ok(FlowNodeResult::new("completed"))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { panic!("changed approval must not integrate") })
    }
}

#[tokio::test]
async fn changed_running_build_releases_claim_and_reapproval_can_rebuild() {
    let mut fixture = Fixture::new().await;
    let old_package = fixture.package().await;
    let changed = FlowService::new(
        Arc::clone(&fixture.store),
        Arc::new(ChangingRunner { store: Arc::clone(&fixture.store) }),
    )
    .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, old_package)
    .await;
    assert!(matches!(
        changed,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    let snapshot = fixture.snapshot();
    assert_eq!(
        multiplan::approval_state(&snapshot, FIRST).expect("approval state"),
        shared_types::multiplan::MultiplanApprovalState::Changed
    );
    let hash = snapshot.prs.iter().find(|pr| pr.id == FIRST).expect("PR").content_hash.clone();
    multiplan::approve(&fixture.store, MULTIPLAN, FIRST, snapshot.multiplan.revision, &hash)
        .expect("reapproval");
    fixture.gate.approved_content_hash = hash;
    let rebuilt = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    )
    .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
    .await
    .expect("rebuild");
    assert_eq!(rebuilt.state, FlowExecutionState::WaitingReview);
    let attempts = fixture
        .store
        .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
        .await
        .expect("attempts");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].id, rebuilt.id);
    assert_eq!(attempts[1].state, FlowExecutionState::Unavailable);
}

fn build_only_definition() -> shared_types::flow::FlowDefinition {
    use shared_types::flow::{FlowEdge, FlowNodeType};
    let mut definition = flows::built_in_definition();
    definition.id = "build-only".to_owned();
    definition.nodes.retain(|node| {
        matches!(
            node.kind,
            FlowNodeType::PackageReceived | FlowNodeType::AgentsRun | FlowNodeType::DeliveryCleanup
        )
    });
    assert_eq!(definition.nodes.len(), 3);
    let node_id =
        |kind| definition.nodes.iter().find(|node| node.kind == kind).expect("node").id.clone();
    let trigger = node_id(FlowNodeType::PackageReceived);
    let run = node_id(FlowNodeType::AgentsRun);
    let cleanup = node_id(FlowNodeType::DeliveryCleanup);
    definition.edges = vec![
        FlowEdge { from: trigger, outcome: "received".to_owned(), to: run.clone() },
        FlowEdge { from: run.clone(), outcome: "completed".to_owned(), to: cleanup.clone() },
        FlowEdge { from: run, outcome: "failed".to_owned(), to: cleanup },
    ];
    definition
}

#[tokio::test]
async fn completed_build_without_integrate_is_ready_to_merge() {
    let fixture = Fixture::new().await;
    let definition = build_only_definition();
    fixture.store.create_flow(definition).await.expect("create flow");
    fixture
        .store
        .save_flow_version("build-only".to_owned(), flows::validate)
        .await
        .expect("publish flow");
    let result =
        FlowService::new(Arc::clone(&fixture.store), Runner::outcomes(&["completed", "cleanup"]))
            .start("build-only".to_owned(), 1, fixture.package().await)
            .await
            .expect("build");
    assert_eq!(result.state, FlowExecutionState::Completed);
    assert_eq!(result.plan.len(), 1);
    assert_eq!(Some(&result.plan), result.package.plan.as_ref());
    assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);
    assert_eq!(
        multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependent build"),
        MultiplanBuildState::Ready
    );
}

#[tokio::test]
async fn failed_author_routed_to_cleanup_keeps_production_dependency_blocked() {
    let fixture = Fixture::new().await;
    fixture.store.create_flow(build_only_definition()).await.expect("create flow");
    fixture.store.save_flow_version("build-only".to_owned(), flows::validate).await.expect("flow");
    let execution =
        FlowService::new(Arc::clone(&fixture.store), Runner::outcomes(&["failed", "cleanup"]))
            .start("build-only".to_owned(), 1, fixture.package().await)
            .await
            .expect("failed build cleanup");
    assert_eq!(execution.state, FlowExecutionState::Completed);
    assert_eq!(fixture.status(), MultiplanPrStatus::NeedsFix);
    assert_eq!(fixture.snapshot().dependencies.len(), 1);
    assert_eq!(
        multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependent build"),
        MultiplanBuildState::Queued {
            waiting_on_pr_ids: vec![FIRST.to_owned()],
            waiting_on_checks: false,
        }
    );
}

fn alternate_author_definition() -> shared_types::flow::FlowDefinition {
    use shared_types::flow::{FlowEdge, FlowNodeType};
    let mut definition = build_only_definition();
    let mut alternate = definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("author")
        .clone();
    alternate.id = "alternate".to_owned();
    definition.nodes.push(alternate);
    assert_eq!(definition.nodes.len(), 4);
    definition
        .edges
        .iter_mut()
        .find(|edge| edge.from == "implement" && edge.outcome == "failed")
        .expect("author failure")
        .to = "alternate".to_owned();
    for outcome in ["completed", "failed"] {
        definition.edges.push(FlowEdge {
            from: "alternate".to_owned(),
            outcome: outcome.to_owned(),
            to: "cleanup".to_owned(),
        });
    }
    definition
}

#[tokio::test]
async fn successful_build_does_not_require_an_unvisited_alternative_author() {
    let fixture = Fixture::new().await;
    let definition = alternate_author_definition();
    fixture.store.create_flow(definition).await.expect("create flow");
    fixture.store.save_flow_version("build-only".to_owned(), flows::validate).await.expect("flow");
    let execution =
        FlowService::new(Arc::clone(&fixture.store), Runner::outcomes(&["completed", "cleanup"]))
            .start("build-only".to_owned(), 1, fixture.package().await)
            .await
            .expect("successful branch");
    assert_eq!(execution.state, FlowExecutionState::Completed);
    assert_eq!(execution.nodes.len(), 4);
    assert_eq!(
        execution
            .nodes
            .iter()
            .find(|node| node.node_id == "alternate")
            .expect("alternate")
            .attempts,
        0
    );
    assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);
    assert_eq!(
        multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependent build"),
        MultiplanBuildState::Ready
    );
}

async fn alternate_author_build(first_outcome: &'static str, alternate_outcome: &'static str) {
    use shared_types::flow::FlowNodeState;
    let fixture = Fixture::new().await;
    let snapshot = fixture.snapshot();
    assert_eq!(snapshot.dependencies.len(), 1);
    let second_hash =
        snapshot.prs.iter().find(|pr| pr.id == SECOND).expect("dependent PR").content_hash.clone();
    let approval = multiplan::approve(
        &fixture.store,
        MULTIPLAN,
        SECOND,
        snapshot.multiplan.revision,
        &second_hash,
    )
    .expect("approve dependent PR");
    let blocked = MultiplanBuildState::Queued {
        waiting_on_pr_ids: vec![FIRST.to_owned()],
        waiting_on_checks: false,
    };
    assert_eq!(approval.build_state, blocked);
    let second_gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN.to_owned(),
        pr_id: SECOND.to_owned(),
        approved_content_hash: second_hash,
    };
    let mut definition = alternate_author_definition();
    for edge in &mut definition.edges {
        if edge.from == "implement" {
            edge.to =
                if edge.outcome == first_outcome { "alternate" } else { "cleanup" }.to_owned();
        }
    }
    definition.nodes.reverse();
    fixture.store.create_flow(definition).await.expect("create flow");
    fixture.store.save_flow_version("build-only".to_owned(), flows::validate).await.expect("flow");
    let execution = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&[first_outcome, alternate_outcome, "cleanup"]),
    )
    .start("build-only".to_owned(), 1, fixture.package().await)
    .await
    .expect("alternate author build");
    assert_eq!(execution.state, FlowExecutionState::Completed);
    let persisted = fixture.store.get_flow_execution(execution.id.clone()).await.expect("saved");
    assert_eq!(persisted, execution);
    assert_eq!(persisted.nodes.len(), 4);
    assert_eq!(persisted.events.len(), 8);
    let author_outcomes: Vec<_> = persisted
        .events
        .iter()
        .filter(|event| {
            matches!(event.node_id.as_str(), "implement" | "alternate")
                && event.state == FlowNodeState::Completed
        })
        .map(|event| (event.node_id.as_str(), event.outcome.as_deref()))
        .collect();
    assert_eq!(
        author_outcomes,
        [("implement", Some(first_outcome)), ("alternate", Some(alternate_outcome))]
    );
    if alternate_outcome == "completed" {
        assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);
        assert_eq!(
            multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependent build"),
            MultiplanBuildState::Ready
        );
        let package =
            multiplan::ready_build_package(&fixture.store, &second_gate, fixture.path.clone())
                .await
                .expect("dependent admission package");
        let dependent = FlowService::new(
            Arc::clone(&fixture.store),
            Runner::outcomes(&["completed", "completed", "accepted"]),
        )
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package)
        .await
        .expect("dependent admission after recovery");
        assert_eq!(dependent.state, FlowExecutionState::WaitingReview);
        assert_eq!(dependent.package.multiplan_approval, Some(second_gate));
        assert_eq!(
            fixture.snapshot().prs.iter().find(|pr| pr.id == SECOND).expect("dependent PR").status,
            MultiplanPrStatus::InProgress
        );
    } else {
        assert_eq!(fixture.status(), MultiplanPrStatus::NeedsFix);
        assert_eq!(
            multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependent build"),
            blocked
        );
        assert!(matches!(
            multiplan::ready_build_package(&fixture.store, &second_gate, fixture.path.clone())
                .await,
            Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })
        ));
    }
}

#[tokio::test]
async fn successful_alternate_author_releases_production_dependency_and_admits_build() {
    alternate_author_build("failed", "completed").await;
}

#[tokio::test]
async fn failed_alternate_author_blocks_dependency_despite_an_earlier_success() {
    alternate_author_build("completed", "failed").await;
    alternate_author_build("failed", "failed").await;
}

async fn alternate_build_after_review(
    alternate_kind: shared_types::flow::FlowNodeType,
    alternate_outcome: &'static str,
) {
    use shared_types::flow::{FlowEdge, FlowNodeType};
    let fixture = Fixture::new().await;
    let mut definition = flows::built_in_definition();
    definition.id = "alternate-review".to_owned();
    definition.nodes.retain(|node| {
        matches!(
            node.kind,
            FlowNodeType::PackageReceived
                | FlowNodeType::AgentsRun
                | FlowNodeType::AgentsReview
                | FlowNodeType::DeliveryCleanup
        )
    });
    let mut alternate = definition
        .nodes
        .iter()
        .find(|node| node.kind == alternate_kind)
        .expect("alternate stage")
        .clone();
    alternate.id = "alternate".to_owned();
    definition.nodes.push(alternate);
    assert_eq!(definition.nodes.len(), 5);
    definition.edges = [
        ("package", "received", "implement"),
        ("implement", "completed", "review"),
        ("implement", "failed", "cleanup"),
        ("review", "accepted", "cleanup"),
        ("review", "changes_needed", "alternate"),
    ]
    .into_iter()
    .map(|(from, outcome, to)| FlowEdge {
        from: from.to_owned(),
        outcome: outcome.to_owned(),
        to: to.to_owned(),
    })
    .collect();
    for outcome in flows::outcomes(alternate_kind) {
        definition.edges.push(FlowEdge {
            from: "alternate".to_owned(),
            outcome: (*outcome).to_owned(),
            to: "cleanup".to_owned(),
        });
    }
    fixture.store.create_flow(definition).await.expect("create flow");
    fixture
        .store
        .save_flow_version("alternate-review".to_owned(), flows::validate)
        .await
        .expect("publish flow");
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "changes_needed", alternate_outcome, "cleanup"]),
    );
    let execution = service
        .start("alternate-review".to_owned(), 1, fixture.package().await)
        .await
        .expect("alternate review");
    let completed = if alternate_outcome == "accepted" {
        assert_eq!(execution.state, FlowExecutionState::WaitingReview);
        assert_eq!(execution.current_node_id, "alternate");
        service.approve(execution.id, execution.revision).await.expect("approve alternate review")
    } else {
        execution
    };
    assert_eq!(completed.state, FlowExecutionState::Completed);
    assert_eq!(completed.nodes.len(), 5);
    assert!(completed.events.len() >= 10);
    assert_eq!(fixture.snapshot().dependencies.len(), 1);
    let recovered = matches!(alternate_outcome, "accepted" | "completed");
    assert_eq!(
        fixture.status(),
        if recovered { MultiplanPrStatus::ReadyMerge } else { MultiplanPrStatus::NeedsFix }
    );
    assert_eq!(
        multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependent build"),
        if recovered {
            MultiplanBuildState::Ready
        } else {
            MultiplanBuildState::Queued {
                waiting_on_pr_ids: vec![FIRST.to_owned()],
                waiting_on_checks: false,
            }
        }
    );
}

#[tokio::test]
async fn successful_alternate_review_releases_production_dependency() {
    alternate_build_after_review(shared_types::flow::FlowNodeType::AgentsReview, "accepted").await;
}

#[tokio::test]
async fn failed_alternate_review_keeps_production_dependency_blocked() {
    alternate_build_after_review(shared_types::flow::FlowNodeType::AgentsReview, "changes_needed")
        .await;
}

#[tokio::test]
async fn successful_alternate_author_supersedes_prior_review_failure() {
    alternate_build_after_review(shared_types::flow::FlowNodeType::AgentsRun, "completed").await;
}

async fn configured_review_retry(recovered: bool) {
    use shared_types::flow::{FlowEdge, FlowNodeType};
    let fixture = Fixture::new().await;
    let mut definition = flows::built_in_definition();
    definition.id = "review-cleanup".to_owned();
    definition.nodes.retain(|node| {
        matches!(
            node.kind,
            FlowNodeType::PackageReceived
                | FlowNodeType::AgentsRun
                | FlowNodeType::AgentsReview
                | FlowNodeType::ControlRetry
                | FlowNodeType::DeliveryCleanup
        )
    });
    assert_eq!(definition.nodes.len(), 5);
    definition
        .nodes
        .iter_mut()
        .find(|node| node.kind == FlowNodeType::ControlRetry)
        .expect("retry")
        .settings
        .max_attempts = Some(1);
    definition.edges = [
        ("package", "received", "implement"),
        ("implement", "completed", "review"),
        ("implement", "failed", "repair"),
        ("review", "accepted", "cleanup"),
        ("review", "changes_needed", "repair"),
        ("repair", "retry", "implement"),
        ("repair", "exhausted", "cleanup"),
    ]
    .into_iter()
    .map(|(from, outcome, to)| FlowEdge {
        from: from.to_owned(),
        outcome: outcome.to_owned(),
        to: to.to_owned(),
    })
    .collect();
    fixture.store.create_flow(definition).await.expect("create flow");
    fixture
        .store
        .save_flow_version("review-cleanup".to_owned(), flows::validate)
        .await
        .expect("publish flow");
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&[
            "completed",
            "changes_needed",
            "completed",
            if recovered { "accepted" } else { "changes_needed" },
            "cleanup",
        ]),
    );
    let execution = service
        .start("review-cleanup".to_owned(), 1, fixture.package().await)
        .await
        .expect("review flow");
    assert_eq!(execution.nodes.len(), 5);
    assert_eq!(
        execution.nodes.iter().find(|node| node.node_id == "review").expect("review").attempts,
        2
    );
    assert_eq!(fixture.snapshot().dependencies.len(), 1);
    if recovered {
        assert_eq!(execution.state, FlowExecutionState::WaitingReview);
        let completed = service.approve(execution.id, execution.revision).await.expect("approve");
        assert_eq!(completed.state, FlowExecutionState::Completed);
        assert_eq!(fixture.status(), MultiplanPrStatus::ReadyMerge);
        assert_eq!(
            multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependency"),
            MultiplanBuildState::Ready
        );
    } else {
        assert_eq!(execution.state, FlowExecutionState::Completed);
        assert_eq!(fixture.status(), MultiplanPrStatus::NeedsFix);
        assert_eq!(
            multiplan::build_state(&fixture.snapshot(), SECOND).expect("dependency"),
            MultiplanBuildState::Queued {
                waiting_on_pr_ids: vec![FIRST.to_owned()],
                waiting_on_checks: false
            }
        );
    }
}

#[tokio::test]
async fn exhausted_review_routed_to_cleanup_keeps_production_dependency_blocked() {
    configured_review_retry(false).await;
}

#[tokio::test]
async fn successful_review_retry_releases_production_dependency() {
    configured_review_retry(true).await;
}

async fn reapprove_changed(fixture: &mut Fixture) {
    let mut snapshot = fixture.snapshot();
    let revision = snapshot.multiplan.revision;
    snapshot.prs.iter_mut().find(|pr| pr.id == FIRST).expect("PR").title =
        "Reapproved changed plan".to_owned();
    store::refresh_multiplan_content_hashes(&mut snapshot).expect("multiplan hashes");
    let hash = snapshot.prs.iter().find(|pr| pr.id == FIRST).expect("PR").content_hash.clone();
    snapshot.multiplan.revision += 1;
    store::save_multiplan_at_revision(&fixture.store, snapshot, revision).expect("change");
    multiplan::approve(&fixture.store, MULTIPLAN, FIRST, revision + 1, &hash).expect("reapprove");
    fixture.gate.approved_content_hash = hash;
}

async fn stale_idle_checkpoint_can_rebuild(waiting_delivery: bool) {
    let mut fixture = Fixture::new().await;
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted", "completed", "passed"]),
    );
    let first = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("start");
    let old = if waiting_delivery {
        service.approve(first.id, first.revision).await.expect("delivery")
    } else {
        first
    };
    assert_eq!(
        old.state,
        if waiting_delivery {
            FlowExecutionState::WaitingDelivery
        } else {
            FlowExecutionState::WaitingReview
        }
    );
    reapprove_changed(&mut fixture).await;
    let next = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    )
    .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
    .await
    .expect("rebuild");
    assert_eq!(next.state, FlowExecutionState::WaitingReview);
    assert_eq!(fixture.status(), MultiplanPrStatus::InProgress);
    let old = fixture.store.get_flow_execution(old.id).await.expect("retired execution");
    assert_eq!(old.state, FlowExecutionState::Unavailable);
    assert_eq!(
        fixture
            .store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
            .await
            .expect("attempts")
            .len(),
        2
    );
}

#[tokio::test]
async fn reapproved_waiting_review_retires_stale_execution() {
    stale_idle_checkpoint_can_rebuild(false).await;
}

#[tokio::test]
async fn reapproved_waiting_delivery_retires_stale_execution() {
    stale_idle_checkpoint_can_rebuild(true).await;
}

struct GuardedMergeRunner {
    outcomes: Arc<Runner>,
    store: Arc<store::SqlStore>,
    entered: tokio::sync::Notify,
    revision: std::sync::atomic::AtomicU64,
    final_update: std::sync::atomic::AtomicBool,
}

impl FlowNodeRunner for GuardedMergeRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        self.outcomes.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let snapshot = store::load_multiplan(&self.store, MULTIPLAN)?.expect("multiplan");
            store::with_multiplan_revision_guard(
                &self.store,
                MULTIPLAN.to_owned(),
                snapshot.multiplan.revision,
                || {
                    self.revision.store(execution.revision, std::sync::atomic::Ordering::Release);
                    self.entered.notify_one();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    while !progress.cancel_requested() {
                        if std::time::Instant::now() >= deadline {
                            return Err(Error::Flow {
                                reason: FlowRejection::ExecutionUnavailable,
                            });
                        }
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    progress.ensure_active()?;
                    self.final_update.store(true, std::sync::atomic::Ordering::Release);
                    Ok(())
                },
            )
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_signals_cancellation_while_merge_guard_owns_store_worker() {
    let fixture = Fixture::new().await;
    let runner = Arc::new(GuardedMergeRunner {
        outcomes: Runner::outcomes(&["completed", "completed", "accepted", "completed", "passed"]),
        store: Arc::clone(&fixture.store),
        entered: tokio::sync::Notify::new(),
        revision: std::sync::atomic::AtomicU64::new(0),
        final_update: std::sync::atomic::AtomicBool::new(false),
    });
    let service = Arc::new(FlowService::new(
        Arc::clone(&fixture.store),
        Arc::clone(&runner) as Arc<dyn FlowNodeRunner>,
    ));
    let review = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("start");
    let delivery = service.approve(review.id, review.revision).await.expect("review");
    let approval = {
        let service = Arc::clone(&service);
        let id = delivery.id.clone();
        tokio::spawn(async move { service.approve(id, delivery.revision).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), runner.entered.notified())
        .await
        .expect("guard entered");
    let revision = runner.revision.load(std::sync::atomic::Ordering::Acquire);
    let stopped = service.stop(delivery.id, revision).await.expect("stop without store deadlock");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    assert!(matches!(
        approval.await.expect("approval task"),
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
    ));
    assert!(!runner.final_update.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
}

#[tokio::test]
async fn stale_checkpoint_keeps_claim_until_live_driver_finishes() {
    use std::sync::atomic::AtomicBool;
    use tokio::sync::Notify;
    use workspace_runtime::flow_service::FlowCheckpointBarrier;
    let mut fixture = Fixture::new().await;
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
    let first_service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    )
    .with_checkpoint_barrier_for_test(Arc::clone(&barrier));
    let package = fixture.package().await;
    let active = tokio::spawn(async move {
        first_service.start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package).await
    });
    barrier.published.notified().await;
    reapprove_changed(&mut fixture).await;
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    );
    let package = fixture.package().await;
    assert!(matches!(
        service.start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package.clone()).await,
        Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })
    ));
    barrier.release.notify_one();
    active.await.expect("driver").expect("first checkpoint");
    let rebuilt = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, package)
        .await
        .expect("rebuild after driver release");
    assert_eq!(rebuilt.state, FlowExecutionState::WaitingReview);
    assert_eq!(
        fixture
            .store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
            .await
            .expect("attempts")
            .len(),
        2
    );
}

#[tokio::test]
async fn stale_multiplan_snapshot_cannot_retire_newer_approved_build() {
    let mut fixture = Fixture::new().await;
    let old = fixture.snapshot();
    reapprove_changed(&mut fixture).await;
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Runner::outcomes(&["completed", "completed", "accepted"]),
    );
    let current = service
        .start(flows::BUILTIN_FLOW_ID.to_owned(), 1, fixture.package().await)
        .await
        .expect("new approved build");
    assert_ne!(
        old.prs.iter().find(|pr| pr.id == FIRST).expect("old PR").content_hash,
        current.package.multiplan_approval.as_ref().expect("gate").approved_content_hash
    );
    let mut incorrectly_retired = current.clone();
    flow_execution::unavailable(&mut incorrectly_retired, current.updated_at_ms + 1)
        .expect("retire transition");
    assert!(matches!(
        fixture
            .store
            .retire_stale_multiplan_flow_execution(
                incorrectly_retired,
                current.revision,
                old.multiplan.revision,
            )
            .await,
        Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision })
    ));
    assert_eq!(
        fixture.store.get_flow_execution(current.id.clone()).await.expect("current execution"),
        current
    );
    assert_eq!(fixture.status(), MultiplanPrStatus::InProgress);
    assert_eq!(
        fixture
            .store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
            .await
            .expect("executions")
            .len(),
        1
    );
}

#[tokio::test]
async fn remote_multiplan_admission_rolls_back_definition_on_stale_claim() {
    const REMOTE_FLOW_ID: &str = "remote-multiplan-flow";
    const EXECUTION_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const VERSION: u32 = 2;
    let fixture = Fixture::new().await;
    let revision = fixture.snapshot().multiplan.revision;
    let mut definition = flows::built_in_definition();
    definition.id = REMOTE_FLOW_ID.to_owned();
    let execution = flow_execution::start(
        EXECUTION_ID.to_owned(),
        VERSION,
        definition,
        fixture.package().await,
        revision,
    )
    .expect("remote execution");
    let rejected = fixture
        .store
        .admit_multiplan_flow_execution(execution.clone(), revision - 1, true, flows::validate)
        .await;
    assert!(matches!(
        rejected,
        Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision })
    ));
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    assert_eq!(fixture.snapshot().multiplan.revision, revision);
    assert!(matches!(
        fixture.store.get_flow(REMOTE_FLOW_ID.to_owned()).await,
        Err(Error::Flow { reason: FlowRejection::NotFound })
    ));
    assert!(matches!(
        fixture.store.get_flow_execution(EXECUTION_ID.to_owned()).await,
        Err(Error::Flow { reason: FlowRejection::ExecutionNotFound })
    ));
    let admitted = fixture
        .store
        .admit_multiplan_flow_execution(execution, revision, true, flows::validate)
        .await
        .expect("atomic remote admission");
    let flow = fixture.store.get_flow(REMOTE_FLOW_ID.to_owned()).await.expect("remote flow");
    assert_eq!(flow.versions.len(), 1);
    assert_eq!(flow.versions[0].number, VERSION);
    assert_eq!(flow.versions[0].definition, admitted.definition);
    assert_eq!(fixture.status(), MultiplanPrStatus::InProgress);
    let executions = fixture
        .store
        .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
        .await
        .expect("multiplan executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0], admitted);
}

#[tokio::test]
async fn missing_repository_admission_releases_multiplan_claim_and_allows_retry() {
    const UNAVAILABLE_ID: &str = "cccccccccccccccccccccccccccccccc";
    const RETRY_ID: &str = "dddddddddddddddddddddddddddddddd";
    let fixture = Fixture::new().await;
    let revision = fixture.snapshot().multiplan.revision;
    let package = fixture.package().await;
    let mut unavailable = flow_execution::start(
        UNAVAILABLE_ID.to_owned(),
        flows::BUILTIN_FLOW_VERSION,
        flows::built_in_definition(),
        package.clone(),
        revision,
    )
    .expect("execution");
    flow_execution::unavailable(&mut unavailable, revision + 1).expect("repository unavailable");
    let saved = fixture
        .store
        .admit_multiplan_flow_execution(unavailable, revision, false, flows::validate)
        .await
        .expect("unavailable admission");
    assert_eq!(saved.state, FlowExecutionState::Unavailable);
    assert_eq!(fixture.status(), MultiplanPrStatus::NotStarted);
    assert_eq!(
        fixture.store.get_flow_execution(UNAVAILABLE_ID.to_owned()).await.expect("persisted"),
        saved
    );
    let current_revision = fixture.snapshot().multiplan.revision;
    let retry = flow_execution::start(
        RETRY_ID.to_owned(),
        flows::BUILTIN_FLOW_VERSION,
        flows::built_in_definition(),
        package,
        saved.updated_at_ms + 1,
    )
    .expect("retry");
    fixture
        .store
        .admit_multiplan_flow_execution(retry.clone(), current_revision, false, flows::validate)
        .await
        .expect("claim released for retry");
    assert_eq!(fixture.status(), MultiplanPrStatus::InProgress);
    let attempts = fixture
        .store
        .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
        .await
        .expect("attempts");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0], retry);
    assert_eq!(attempts[1], saved);
}

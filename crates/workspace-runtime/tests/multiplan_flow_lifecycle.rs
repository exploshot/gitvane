#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use shared_errors::{Error, FlowRejection, MultiplanRejection, Result};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNode, FlowPackage, MultiplanFlowApproval,
};
use shared_types::multiplan::{
    Multiplan, MultiplanBuildState, MultiplanCiStatus, MultiplanDependency,
    MultiplanDependencyKind, MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot,
};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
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
            .seed_repository(store::RepositoryRecord {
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
        .admit_multiplan_flow_execution(
            initial,
            fixture.snapshot().multiplan.revision,
            false,
            |_| Ok(()),
        )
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
    fixture
        .store
        .admit_flow_execution(unrelated, false, |_| Ok(()))
        .await
        .expect("existing execution");
    assert!(
        fixture
            .store
            .admit_multiplan_flow_execution(execution, revision, false, |_| Ok(()))
            .await
            .is_err()
    );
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

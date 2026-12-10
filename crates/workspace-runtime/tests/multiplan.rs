use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, MultiplanRejection};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNode, FlowPackage, MultiplanFlowApproval,
};
use shared_types::multiplan::{
    Multiplan, MultiplanApproval, MultiplanApprovalState, MultiplanApprovedDecision,
    MultiplanBucket, MultiplanBuildState, MultiplanBuildWindow, MultiplanCiStatus,
    MultiplanDecision, MultiplanDependency, MultiplanDependencyKind, MultiplanGroup, MultiplanPr,
    MultiplanPrSource, MultiplanPrStatus, MultiplanQuestion, MultiplanQuestionOption,
    MultiplanQuestionSource, MultiplanQuestionState, MultiplanRepository, MultiplanRepositoryState,
    MultiplanSize, MultiplanSnapshot, MultiplanUnavailableReason, ProviderPrIdentity,
};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::multiplan::{
    analyse_multiplan, approval_gate, approval_state, approve_snapshot, build_state, merge_guard,
    mint_build_local_pr_id, multiplan_build_local_pr_id, multiplan_local_pr_id, queued_builds,
    ready_build_package, require_flow_merge_identity, require_flow_package, start_package,
};

async fn start_ready_build(
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    gate: MultiplanFlowApproval,
    path: String,
) -> shared_errors::Result<FlowExecution> {
    let package = ready_build_package(&store, &gate, path).await?;
    start_package(store, runner, package, None).await
}

const MULTIPLAN_ID: &str = "multiplan-1";
const FIRST_ID: &str = "pr-1";
const SECOND_ID: &str = "pr-2";
const FIRST_KEY: &str = "GV-1";
const SECOND_KEY: &str = "GV-2";
const FIRST_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_HASH: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn approval_pr(id: &str, key: &str, repository_id: &str, content_hash: &str) -> MultiplanPr {
    MultiplanPr {
        id: id.to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        key: key.to_owned(),
        source: MultiplanPrSource::Local { branch_ref: format!("refs/heads/{key}") },
        repository_id: repository_id.to_owned(),
        repository: MultiplanRepository::unresolved(repository_id),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group-1".to_owned(),
        title: key.to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::NotStarted,
        ci: MultiplanCiStatus::Unknown,
        live_state: None,
        content_hash: content_hash.to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: None,
        updated_at_ms: 1,
    }
}

fn fixture() -> MultiplanSnapshot {
    let mut snapshot = MultiplanSnapshot {
        multiplan: Multiplan {
            id: MULTIPLAN_ID.to_owned(),
            title: "Release".to_owned(),
            revision: 1,
            content_hash: FIRST_HASH.to_owned(),
            repository_ids: vec!["repo-1".to_owned(), "repo-2".to_owned()],
            agent_questions_enabled: false,
            goal: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        groups: vec![MultiplanGroup {
            id: "group-1".to_owned(),
            multiplan_id: MULTIPLAN_ID.to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs: vec![
            approval_pr(FIRST_ID, FIRST_KEY, "repo-1", FIRST_HASH),
            approval_pr(SECOND_ID, SECOND_KEY, "repo-1", SECOND_HASH),
        ],
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
    };
    refresh_hashes(&mut snapshot);
    snapshot
}

fn refresh_hashes(snapshot: &mut MultiplanSnapshot) {
    store::refresh_multiplan_content_hashes(snapshot).expect("multiplan hashes");
}

fn approve_current(
    snapshot: &mut MultiplanSnapshot,
    key: &str,
    revision: i64,
    at: i64,
) -> shared_errors::Result<shared_types::multiplan::MultiplanApprovalReceipt> {
    refresh_hashes(snapshot);
    let pr = snapshot.prs.iter().find(|pr| pr.key == key).expect("fixture PR");
    let hash = pr.content_hash.clone();
    approve_snapshot(snapshot, key, revision, &hash, at)
}

fn dependency(from: &str, to: &str, kind: MultiplanDependencyKind) -> MultiplanDependency {
    MultiplanDependency {
        id: format!("{from}-{to}-{kind:?}"),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        from_pr_id: from.to_owned(),
        to_pr_id: to.to_owned(),
        kind,
        evidence: None,
    }
}

#[test]
fn approval_records_exact_hash_and_queues_ready_pr() {
    let mut snapshot = fixture();
    assert_eq!(snapshot.prs.len(), 2);
    let receipt = approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(receipt.approval.approved_content_hash, snapshot.prs[1].content_hash);
    assert_eq!(receipt.multiplan_revision, 2);
    assert_eq!(receipt.build_state, MultiplanBuildState::Ready);
    assert_eq!(snapshot.approvals.len(), 1);
    assert_eq!(snapshot.approvals[0], receipt.approval);
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 1);
}

#[test]
fn changed_content_drops_approval_and_refuses_old_hash() {
    let mut snapshot = fixture();
    approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    let old_hash = snapshot.prs[1].content_hash.clone();
    snapshot.prs[1].title = "Changed plan".to_owned();
    refresh_hashes(&mut snapshot);
    snapshot.multiplan.revision = 3;
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.approvals.len(), 1);
    assert_eq!(
        approval_state(&snapshot, SECOND_ID).expect("approval state"),
        MultiplanApprovalState::Changed
    );
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 0);
    assert_eq!(snapshot.multiplan.revision, 3);
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 3, &old_hash, 4);
    assert!(matches!(result, Err(Error::Multiplan { reason: MultiplanRejection::Stale })));
}

#[test]
fn blocked_stack_pr_stays_queued() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, MultiplanDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 1);
    let receipt = approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(
        receipt.build_state,
        MultiplanBuildState::Queued {
            waiting_on_pr_ids: vec![FIRST_ID.to_owned()],
            waiting_on_checks: false,
        }
    );
    assert_eq!(snapshot.prs[1].status, MultiplanPrStatus::NotStarted);
}

#[test]
fn blocking_cycle_refuses_approval_with_typed_error() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, MultiplanDependencyKind::Stack));
    snapshot.dependencies.push(dependency(SECOND_ID, FIRST_ID, MultiplanDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 2);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(
        result,
        Err(Error::Multiplan { reason: MultiplanRejection::DependencyCycle })
    ));
    assert_eq!(snapshot.approvals.len(), 0);
}

#[test]
fn cross_repository_production_blocks_until_built() {
    let mut snapshot = fixture();
    snapshot.prs[0].repository_id = "repo-2".to_owned();
    snapshot.dependencies.push(dependency(
        FIRST_ID,
        SECOND_ID,
        MultiplanDependencyKind::Production,
    ));
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.dependencies.len(), 1);
    assert_eq!(
        build_state(&snapshot, SECOND_ID).expect("blocked"),
        MultiplanBuildState::Queued {
            waiting_on_pr_ids: vec![FIRST_ID.to_owned()],
            waiting_on_checks: false,
        }
    );
    snapshot.prs[0].status = MultiplanPrStatus::ReadyMerge;
    assert_eq!(
        build_state(&snapshot, SECOND_ID).expect("unapproved build"),
        MultiplanBuildState::Queued {
            waiting_on_pr_ids: vec![FIRST_ID.to_owned()],
            waiting_on_checks: false,
        }
    );
    approve_current(&mut snapshot, FIRST_KEY, 1, 2).expect("upstream approval");
    assert_eq!(snapshot.prs[0].status, MultiplanPrStatus::NotStarted);
    snapshot.prs[0].status = MultiplanPrStatus::ReadyMerge;
    assert_eq!(build_state(&snapshot, SECOND_ID).expect("built"), MultiplanBuildState::Ready);
}

#[test]
fn reapproval_of_changed_ready_build_requires_rebuild_but_merged_anchor_stays_satisfied() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(
        FIRST_ID,
        SECOND_ID,
        MultiplanDependencyKind::Production,
    ));
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.dependencies.len(), 1);
    approve_current(&mut snapshot, FIRST_KEY, 1, 2).expect("approve upstream");
    snapshot.prs[0].status = MultiplanPrStatus::ReadyMerge;
    approve_current(&mut snapshot, FIRST_KEY, 2, 3).expect("repeat current approval");
    assert_eq!(snapshot.prs[0].status, MultiplanPrStatus::ReadyMerge);
    assert_eq!(build_state(&snapshot, SECOND_ID).expect("built"), MultiplanBuildState::Ready);
    snapshot.prs[0].title = "Changed build plan".to_owned();
    refresh_hashes(&mut snapshot);
    let blocked = MultiplanBuildState::Queued {
        waiting_on_pr_ids: vec![FIRST_ID.to_owned()],
        waiting_on_checks: false,
    };
    assert_eq!(build_state(&snapshot, SECOND_ID).expect("changed upstream"), blocked);
    approve_current(&mut snapshot, FIRST_KEY, 3, 4).expect("approve changed upstream");
    assert_eq!(snapshot.prs[0].status, MultiplanPrStatus::NotStarted);
    assert_eq!(build_state(&snapshot, SECOND_ID).expect("upstream rebuild pending"), blocked);
    let queued = queued_builds(&snapshot).expect("upstream queued for rebuild");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].pr_id, FIRST_ID);
    snapshot.prs[0].status = MultiplanPrStatus::Merged;
    snapshot.prs[0].title = "Changed merged plan".to_owned();
    refresh_hashes(&mut snapshot);
    assert_eq!(
        approval_state(&snapshot, FIRST_ID).expect("changed merged approval"),
        MultiplanApprovalState::Changed
    );
    assert_eq!(
        build_state(&snapshot, SECOND_ID).expect("merged anchor"),
        MultiplanBuildState::Ready
    );
}

#[test]
fn cross_repository_stack_refuses_with_typed_error() {
    let mut snapshot = fixture();
    snapshot.prs[0].repository_id = "repo-2".to_owned();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, MultiplanDependencyKind::Stack));
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.dependencies.len(), 1);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(
        result,
        Err(Error::Multiplan { reason: MultiplanRejection::CrossRepositoryStack })
    ));
}

#[test]
fn unanswered_required_question_refuses_approval() {
    let mut snapshot = fixture();
    snapshot.questions.push(MultiplanQuestion {
        id: "question-1".to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: Some(SECOND_ID.to_owned()),
        prompt: "Ship?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: FIRST_HASH.to_owned(),
        source: shared_types::multiplan::MultiplanQuestionSource::Manual,
        rule_id: None,
        state: shared_types::multiplan::MultiplanQuestionState::Open,
    });
    assert_eq!(snapshot.questions.len(), 1);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(result, Err(Error::Multiplan { reason: MultiplanRejection::QuestionsOpen })));
    assert_eq!(snapshot.approvals.len(), 0);
}

#[test]
fn missing_repository_is_a_typed_unavailable_state() {
    let mut snapshot = fixture();
    snapshot.prs[1].repository_state = MultiplanRepositoryState::Unavailable {
        reason: shared_types::repository_unavailable::RepositoryUnavailableReason::Missing,
    };
    assert_eq!(snapshot.prs.len(), 2);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(
        result,
        Err(Error::Multiplan { reason: MultiplanRejection::RepositoryUnavailable })
    ));
}

#[test]
fn failed_ci_keeps_approved_pr_queued() {
    let mut snapshot = fixture();
    snapshot.prs[1].ci = MultiplanCiStatus::Red;
    assert_eq!(snapshot.prs.len(), 2);
    let receipt = approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(
        receipt.build_state,
        MultiplanBuildState::Queued { waiting_on_pr_ids: Vec::new(), waiting_on_checks: true }
    );
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 1);
}

#[test]
fn flow_gate_rechecks_current_approval_after_content_change() {
    let mut snapshot = fixture();
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    assert_eq!(snapshot.prs.len(), 2);
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(approval_gate(&snapshot, &gate).expect("current approval").id, SECOND_ID);
    snapshot.prs[1].steps.push(shared_types::multiplan::MultiplanStep {
        id: "step-1".to_owned(),
        label: "Changed implementation".to_owned(),
        done: false,
        evidence: None,
        selector: None,
    });
    refresh_hashes(&mut snapshot);
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
}

#[test]
fn flow_gate_refuses_blocked_dependency() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, MultiplanDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 1);
    approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })
    ));
}

#[test]
fn flow_package_preserves_multiplan_gate_on_wire() {
    let snapshot = fixture();
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    let package = FlowPackage {
        repository_path: "/workspace/repository".to_owned(),
        title: "Build".to_owned(),
        brief: "Approved build".to_owned(),
        target_branch: "refs/heads/main".to_owned(),
        plan: None,
        multiplan_approval: Some(gate.clone()),
    };
    let wire = serde_json::to_vec(&package).expect("flow package JSON");
    let restored: FlowPackage = serde_json::from_slice(&wire).expect("flow package");
    assert_eq!(restored.multiplan_approval, Some(gate));
}

fn bound_execution(gate: MultiplanFlowApproval) -> FlowExecution {
    workspace_runtime::flow_execution::start(
        "11111111111111111111111111111111".to_owned(),
        1,
        workspace_runtime::flows::built_in_definition(),
        FlowPackage {
            repository_path: "/workspace/repository".to_owned(),
            title: "Approved".to_owned(),
            brief: "Implement".to_owned(),
            target_branch: "refs/heads/main".to_owned(),
            plan: Some(vec!["Implement".to_owned()]),
            multiplan_approval: Some(gate),
        },
        1,
    )
    .expect("execution")
}

#[test]
fn one_multiplan_approval_cannot_merge_another_local_pr() {
    let snapshot = fixture();
    assert_eq!(snapshot.prs.len(), 2);
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    let execution = bound_execution(gate);
    let other = multiplan_local_pr_id(MULTIPLAN_ID, FIRST_ID).expect("other PR binding");
    assert!(matches!(
        require_flow_merge_identity(&execution, &other),
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    let bound = multiplan_build_local_pr_id(&execution).expect("local PR binding");
    require_flow_merge_identity(&execution, &bound).expect("same PR");
    let minted = mint_build_local_pr_id(&execution.id, &execution.package).expect("same identity");
    assert_eq!(minted.as_deref(), Some(bound.as_str()));
    let mut changed = execution.package.clone();
    changed.target_branch = "refs/heads/other".to_owned();
    let target = mint_build_local_pr_id(&execution.id, &changed).expect("target identity");
    assert_ne!(target.as_deref(), Some(bound.as_str()));
    changed = execution.package.clone();
    changed.multiplan_approval.as_mut().expect("gate").approved_content_hash =
        FIRST_HASH.to_owned();
    let hash = mint_build_local_pr_id(&execution.id, &changed).expect("hash identity");
    assert_ne!(hash.as_deref(), Some(bound.as_str()));
    let build = mint_build_local_pr_id("22222222222222222222222222222222", &execution.package)
        .expect("build identity");
    assert_ne!(build.as_deref(), Some(bound.as_str()));
    let mut retargeted = execution;
    retargeted.package.target_branch = "refs/heads/other".to_owned();
    assert_eq!(multiplan_build_local_pr_id(&retargeted).expect("persisted identity"), bound);
}

#[test]
fn unbound_multiplan_execution_has_no_build_identity() {
    let snapshot = fixture();
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    let mut execution = bound_execution(gate);
    execution.multiplan_build_local_pr_id = None;
    assert!(matches!(
        multiplan_build_local_pr_id(&execution),
        Err(Error::Multiplan { reason: MultiplanRejection::BuildUnavailable })
    ));
    execution.package.multiplan_approval = None;
    assert!(matches!(
        multiplan_build_local_pr_id(&execution),
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    assert_eq!(mint_build_local_pr_id(&execution.id, &execution.package).expect("no gate"), None);
}

struct MultiplanFlowRunner {
    outcomes: Mutex<VecDeque<&'static str>>,
}

impl FlowNodeRunner for MultiplanFlowRunner {
    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let outcome = self.outcomes.lock().expect("outcomes").pop_front().expect("outcome");
            Ok(FlowNodeResult::new(outcome))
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

struct BuildFixture {
    _directory: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    path: String,
    gate: MultiplanFlowApproval,
}

async fn build_fixture() -> BuildFixture {
    const REPOSITORY_ID: &str = "11111111111111111111111111111111";
    let directory = tempfile::tempdir().expect("directory");
    let repository_path = directory.path().join("repository");
    let git = git2::Repository::init(&repository_path).expect("repository");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let repository = store::RepositoryRecord {
        id: store::RecordId::parse(REPOSITORY_ID).expect("repository ID"),
        canonical_git_dir: store::LocalDirectoryPath::parse(
            git.path().canonicalize().expect("Git directory").to_str().expect("Git directory path"),
        )
        .expect("local directory"),
        display_name: "Fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    store.upsert_repository(repository).await.expect("repository record");
    let mut snapshot = fixture();
    snapshot.prs.remove(0);
    snapshot.multiplan.repository_ids = vec![REPOSITORY_ID.to_owned()];
    snapshot.prs[0].repository_id = REPOSITORY_ID.to_owned();
    refresh_hashes(&mut snapshot);
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_multiplan_at_revision(&store, snapshot, None).expect("multiplan");
    let receipt = workspace_runtime::multiplan::approve(&store, MULTIPLAN_ID, SECOND_KEY, 1, &hash)
        .expect("approval");
    assert_eq!(receipt.build_state, MultiplanBuildState::Ready);
    let gate = MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: hash,
    };
    BuildFixture {
        _directory: directory,
        store,
        path: repository_path.to_str().expect("path").to_owned(),
        gate,
    }
}

#[tokio::test]
async fn ready_approval_enters_the_persisted_flow_execution() {
    let BuildFixture { _directory, store, path, gate } = build_fixture().await;
    let runner = Arc::new(MultiplanFlowRunner {
        outcomes: Mutex::new(VecDeque::from([
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "cleanup",
        ])),
    });
    let other = multiplan_local_pr_id(MULTIPLAN_ID, FIRST_ID).expect("other PR binding");
    assert!(
        merge_guard(&store, &path, &other, "refs/heads/GV-2")
            .await
            .expect("unrelated PR")
            .is_none()
    );
    let bound = multiplan_local_pr_id(MULTIPLAN_ID, SECOND_ID).expect("legacy local PR binding");
    assert!(matches!(
        merge_guard(&store, &path, &bound, "refs/heads/GV-2").await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    let ungated = FlowPackage {
        repository_path: path.clone(),
        title: "Unapproved".to_owned(),
        brief: "Unapproved flow".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Unapproved flow".to_owned()]),
        multiplan_approval: None,
    };
    require_flow_package(&store, &ungated).await.expect("unrelated flow");
    let approved =
        ready_build_package(&store, &gate, path.clone()).await.expect("approved package");
    require_flow_package(&store, &approved).await.expect("approved package");
    let mut changed_plan = approved.clone();
    changed_plan.plan = Some(vec!["other work".to_owned()]);
    assert!(matches!(
        require_flow_package(&store, &changed_plan).await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    let mut changed_target = approved;
    changed_target.target_branch = "refs/heads/other".to_owned();
    assert!(matches!(
        require_flow_package(&store, &changed_target).await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    let execution = start_ready_build(
        Arc::clone(&store),
        Arc::clone(&runner) as Arc<dyn FlowNodeRunner>,
        gate.clone(),
        path.clone(),
    )
    .await
    .expect("flow execution");
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    assert_eq!(execution.package.multiplan_approval.as_ref(), Some(&gate));
    let persisted = store.get_flow_execution(execution.id.clone()).await.expect("stored flow");
    assert_eq!(persisted, execution);
    let claimed =
        store::load_multiplan(&store, MULTIPLAN_ID).expect("claimed multiplan").expect("multiplan");
    assert_eq!(claimed.prs.len(), 1);
    assert_eq!(claimed.prs[0].status, MultiplanPrStatus::InProgress);
    let repeated = start_ready_build(Arc::clone(&store), runner, gate, path).await;
    assert!(matches!(repeated, Err(Error::Multiplan { reason: MultiplanRejection::BuildBlocked })));
}

async fn recorded_build(fixture: &BuildFixture) -> FlowExecution {
    workspace_runtime::flows::ensure_builtin(&fixture.store).await.expect("flow");
    let package = ready_build_package(&fixture.store, &fixture.gate, fixture.path.clone())
        .await
        .expect("package");
    let mut execution = workspace_runtime::flow_execution::start(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
        1,
        workspace_runtime::flows::built_in_definition(),
        package,
        3,
    )
    .expect("execution");
    let id = multiplan_build_local_pr_id(&execution).expect("binding");
    assert!(!execution.nodes.is_empty());
    execution.nodes[0].runs.push(shared_types::flow::FlowNodeRun {
        run_id: shared_types::agent_runtime::AgentRunId::from_bytes([3; 16]).to_hex(),
        role: shared_types::flow::FlowNodeRunRole::Author,
        local_pull_request_id: Some(id),
    });
    let snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    fixture
        .store
        .create_multiplan_flow_execution(execution, snapshot.multiplan.revision)
        .await
        .expect("claim")
}

#[tokio::test]
async fn alternate_author_publication_cannot_bypass_current_or_stale_multiplan_approval() {
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    assert!(!execution.nodes.is_empty());
    assert_eq!(execution.nodes[0].run_ids().count(), 1);
    let alternate = format!("local-{}", execution.nodes[0].run_ids().next().expect("author run"));
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &alternate, &execution.package.target_branch)
            .await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    let mut snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 1);
    let revision = snapshot.multiplan.revision;
    snapshot.prs[0].title = "Changed approved work".to_owned();
    refresh_hashes(&mut snapshot);
    snapshot.multiplan.revision += 1;
    store::save_multiplan_at_revision(&fixture.store, snapshot, revision).expect("change");
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &alternate, &execution.package.target_branch)
            .await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
}

#[tokio::test]
async fn manual_merge_requires_the_artifacts_original_hash_and_target() {
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    let id = multiplan_build_local_pr_id(&execution).expect("binding");
    let guard = merge_guard(&fixture.store, &fixture.path, &id, &execution.package.target_branch)
        .await
        .expect("guard")
        .expect("multiplan guard");
    assert_eq!(guard.execution_id, execution.id);
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &id, "refs/heads/other").await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
    let mut snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 1);
    let revision = snapshot.multiplan.revision;
    snapshot.prs[0].title = "Changed requirement".to_owned();
    refresh_hashes(&mut snapshot);
    let changed_hash = snapshot.prs[0].content_hash.clone();
    assert_ne!(changed_hash, fixture.gate.approved_content_hash);
    snapshot.multiplan.revision += 1;
    store::save_multiplan_at_revision(&fixture.store, snapshot, revision).expect("edit");
    workspace_runtime::multiplan::approve(
        &fixture.store,
        MULTIPLAN_ID,
        SECOND_KEY,
        revision + 1,
        &changed_hash,
    )
    .expect("reapprove");
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &id, &execution.package.target_branch).await,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
}

#[tokio::test]
async fn approved_answers_notes_and_verification_reach_the_agent_package() {
    use shared_types::multiplan::{
        MultiplanDecision, MultiplanQuestionSource, MultiplanQuestionState, MultiplanVerifyCheck,
        MultiplanVerifyLocation, MultiplanVerifyOutcome,
    };
    let fixture = build_fixture().await;
    let mut snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 1);
    let revision = snapshot.multiplan.revision;
    snapshot.prs[0].verify_checks.push(MultiplanVerifyCheck {
        id: "verify-1".to_owned(),
        label: "Verify rollback after cancellation".to_owned(),
        where_to_run: MultiplanVerifyLocation::Sandbox,
        outcome: MultiplanVerifyOutcome::Planned,
        evidence: None,
        observed_at_ms: None,
    });
    snapshot.questions.push(MultiplanQuestion {
        id: "question-1".to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: Some(SECOND_ID.to_owned()),
        prompt: "Which storage mode?".to_owned(),
        options: vec![MultiplanQuestionOption {
            id: "option-1".to_owned(),
            label: "Transactional".to_owned(),
        }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: FIRST_HASH.to_owned(),
        source: MultiplanQuestionSource::Manual,
        rule_id: None,
        state: MultiplanQuestionState::Answered,
    });
    refresh_hashes(&mut snapshot);
    snapshot.decisions.push(MultiplanDecision {
        question_id: "question-1".to_owned(),
        option_id: "option-1".to_owned(),
        note: Some("Preserve cancellation before commit".to_owned()),
        answered_by: "local".to_owned(),
        answered_at_ms: 3,
        question_content_hash: snapshot.questions[0].content_hash.clone(),
    });
    refresh_hashes(&mut snapshot);
    snapshot.multiplan.revision += 1;
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_multiplan_at_revision(&fixture.store, snapshot, revision).expect("save");
    workspace_runtime::multiplan::approve(
        &fixture.store,
        MULTIPLAN_ID,
        SECOND_KEY,
        revision + 1,
        &hash,
    )
    .expect("approve");
    let gate = MultiplanFlowApproval { approved_content_hash: hash, ..fixture.gate.clone() };
    let package =
        ready_build_package(&fixture.store, &gate, fixture.path.clone()).await.expect("package");
    let (_, content) = package.brief.split_once('\n').expect("instructions and content");
    let data: serde_json::Value = serde_json::from_str(content).expect("structured brief");
    let decisions = data["decisions"].as_array().expect("decisions");
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0]["question"], "Which storage mode?");
    assert_eq!(decisions[0]["selected_option"], "Transactional");
    assert_eq!(decisions[0]["note"], "Preserve cancellation before commit");
    let checks = data["verification"].as_array().expect("checks");
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0][1], "Verify rollback after cancellation");
    assert_eq!(checks[0][2], "sandbox");
    assert_eq!(package.plan, Some(vec![package.brief.clone()]));
}

#[tokio::test]
async fn provider_head_delivery_keeps_stack_blocked_until_observed_provider_merge() {
    use shared_types::multiplan::ProviderPrIdentity;
    let fixture = build_fixture().await;
    let account = store::RecordId::generate().expect("account");
    fixture
        .store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: account.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "account-1".to_owned(),
            credential_reference: store::CredentialReference::parse("keychain:credential-1")
                .expect("credential"),
            login: None,
        })
        .await
        .expect("provider account");
    let provider_repository = store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("provider repository"),
        provider_account_id: account.clone(),
        remote_repository_id: "remote-repo-1".to_owned(),
        display_name: "repo".to_owned(),
        full_path: "owner/repo".to_owned(),
    };
    let mut snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 1);
    let repository = fixture
        .store
        .find_repository(store::RecordId::parse(&snapshot.prs[0].repository_id).expect("repo id"))
        .await
        .expect("repository")
        .expect("registered");
    fixture
        .store
        .persist_repository_provider_link(repository, provider_repository.clone(), 3)
        .await
        .expect("link");
    let git = git2::Repository::open(&fixture.path).expect("git repository");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let tree = git.treebuilder(None).expect("builder").write().expect("tree");
    let tree = git.find_tree(tree).expect("tree");
    let head = git
        .commit(
            Some("refs/heads/feature/provider"),
            &signature,
            &signature,
            "provider work",
            &tree,
            &[],
        )
        .expect("head");
    fixture
        .store
        .upsert_pull_request(store::PullRequestRecord {
            id: store::RecordId::generate().expect("pull request"),
            provider_repository_id: provider_repository.id,
            remote_pull_request_id: "remote-pr-7".to_owned(),
            number: 7,
            title: "Provider work".to_owned(),
            state: store::PullRequestState::Open,
            head_oid: store::CommitOid::parse(&head.to_string()).expect("oid"),
            fetched_at: 3,
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            facts: store::PullRequestFacts {
                head_ref_name: Some("feature/provider".to_owned()),
                ..Default::default()
            },
            display: Default::default(),
        })
        .await
        .expect("provider PR");
    let revision = snapshot.multiplan.revision;
    snapshot.prs[0].source = MultiplanPrSource::Provider {
        identity: ProviderPrIdentity {
            provider_account_id: account.as_str().to_owned(),
            repository_remote_id: "remote-repo-1".to_owned(),
            remote_pull_request_id: "remote-pr-7".to_owned(),
        },
    };
    let repository_id = snapshot.prs[0].repository_id.clone();
    snapshot.prs.push(approval_pr(FIRST_ID, FIRST_KEY, &repository_id, FIRST_HASH));
    for (position, pr) in snapshot.prs.iter_mut().enumerate() {
        pr.stack_id = Some("provider-stack".to_owned());
        pr.stack_position = Some(i64::try_from(position).expect("stack position"));
    }
    snapshot.dependencies.push(MultiplanDependency {
        id: "provider-stack".to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        from_pr_id: SECOND_ID.to_owned(),
        to_pr_id: FIRST_ID.to_owned(),
        kind: MultiplanDependencyKind::Stack,
        evidence: None,
    });
    refresh_hashes(&mut snapshot);
    snapshot.multiplan.revision += 1;
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_multiplan_at_revision(&fixture.store, snapshot, revision)
        .expect("save provider source");
    workspace_runtime::multiplan::approve(
        &fixture.store,
        MULTIPLAN_ID,
        SECOND_KEY,
        revision + 1,
        &hash,
    )
    .expect("approve");
    let gate = MultiplanFlowApproval { approved_content_hash: hash, ..fixture.gate.clone() };
    let branch = "refs/heads/feature/provider";
    let other = git
        .commit(
            None,
            &signature,
            &signature,
            "different work",
            &tree,
            &[&git.find_commit(head).expect("head commit")],
        )
        .expect("different head");
    git.reference(branch, other, true, "mismatch").expect("move branch");
    assert!(matches!(
        ready_build_package(&fixture.store, &gate, fixture.path.clone()).await,
        Err(Error::Multiplan { reason: MultiplanRejection::BuildUnavailable })
    ));
    git.find_reference(branch).expect("branch").delete().expect("remove branch");
    assert!(matches!(
        ready_build_package(&fixture.store, &gate, fixture.path.clone()).await,
        Err(Error::Multiplan { reason: MultiplanRejection::BuildUnavailable })
    ));
    git.reference(branch, head, false, "restore").expect("restore head");
    let runner: Arc<dyn FlowNodeRunner> = Arc::new(MultiplanFlowRunner {
        outcomes: Mutex::new(VecDeque::from([
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "cleanup",
        ])),
    });
    let execution = start_ready_build(
        fixture.store.clone(),
        Arc::clone(&runner),
        gate.clone(),
        fixture.path.clone(),
    )
    .await
    .expect("provider build");
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    assert_eq!(execution.package.multiplan_approval, Some(gate));
    assert_eq!(execution.package.target_branch, "refs/heads/feature/provider");
    let snapshot =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(
        snapshot.prs.iter().find(|pr| pr.id == SECOND_ID).expect("provider PR").status,
        MultiplanPrStatus::InProgress
    );
    let service =
        workspace_runtime::flow_service::FlowService::new(Arc::clone(&fixture.store), runner);
    let delivery = service.approve(execution.id, execution.revision).await.expect("review");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    let completed = service.approve(delivery.id, delivery.revision).await.expect("delivery");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    let delivered =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    assert_eq!(delivered.prs.len(), 2);
    assert_eq!(
        delivered.prs.iter().find(|pr| pr.id == SECOND_ID).expect("provider PR").status,
        MultiplanPrStatus::ReadyMerge
    );
    for recover_artifact in [false, true] {
        if recover_artifact {
            fixture
                .store
                .set_multiplan_merged_from_artifact(completed.id.clone(), 10)
                .await
                .expect("recover integrated build artifact");
        }
        workspace_runtime::flow_service::reconcile_multiplan_builds(&fixture.store, MULTIPLAN_ID)
            .await
            .expect("reconcile provider build");
        let snapshot = store::load_multiplan(&fixture.store, MULTIPLAN_ID)
            .expect("snapshot")
            .expect("multiplan");
        assert_eq!(snapshot.prs.len(), 2);
        assert_eq!(snapshot.dependencies.len(), 1);
        assert_eq!(
            snapshot.prs.iter().find(|pr| pr.id == SECOND_ID).expect("provider PR").status,
            MultiplanPrStatus::ReadyMerge
        );
        assert_eq!(
            build_state(&snapshot, FIRST_ID).expect("stack dependency"),
            MultiplanBuildState::Queued {
                waiting_on_pr_ids: vec![SECOND_ID.to_owned()],
                waiting_on_checks: false,
            }
        );
    }
    let mut changed =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    let revision = changed.multiplan.revision;
    assert_eq!(changed.prs.len(), 2);
    changed.prs.iter_mut().find(|pr| pr.id == SECOND_ID).expect("provider PR").title =
        "Changed provider plan".to_owned();
    refresh_hashes(&mut changed);
    changed.multiplan.revision += 1;
    store::save_multiplan_at_revision(&fixture.store, changed, revision).expect("material edit");
    for reapprove in [false, true] {
        let before = store::load_multiplan(&fixture.store, MULTIPLAN_ID)
            .expect("snapshot")
            .expect("multiplan");
        assert_eq!(before.prs.len(), 2);
        let pr = before.prs.iter().find(|pr| pr.id == SECOND_ID).expect("provider PR");
        if reapprove {
            workspace_runtime::multiplan::approve(
                &fixture.store,
                MULTIPLAN_ID,
                SECOND_KEY,
                before.multiplan.revision,
                &pr.content_hash,
            )
            .expect("approve changed plan");
        }
        for _ in 0..2 {
            fixture
                .store
                .set_multiplan_merged_from_artifact(completed.id.clone(), 11)
                .await
                .expect("recover stale artifact");
            let recovered = store::load_multiplan(&fixture.store, MULTIPLAN_ID)
                .expect("snapshot")
                .expect("multiplan");
            assert_eq!(recovered.prs.len(), 2);
            assert_eq!(recovered.dependencies.len(), 1);
            assert_eq!(
                recovered.prs.iter().find(|pr| pr.id == SECOND_ID).expect("provider PR").status,
                MultiplanPrStatus::NotStarted
            );
            assert_eq!(
                build_state(&recovered, FIRST_ID).expect("blocked stack"),
                MultiplanBuildState::Queued {
                    waiting_on_pr_ids: vec![SECOND_ID.to_owned()],
                    waiting_on_checks: false,
                }
            );
            if reapprove {
                assert_eq!(
                    workspace_runtime::multiplan::approval_state(&recovered, SECOND_ID)
                        .expect("approval"),
                    MultiplanApprovalState::Approved
                );
                assert_eq!(
                    build_state(&recovered, SECOND_ID).expect("new build"),
                    MultiplanBuildState::Ready
                );
            }
        }
    }
    let mut observed =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    let revision = observed.multiplan.revision;
    assert_eq!(observed.prs.len(), 2);
    observed.prs.iter_mut().find(|pr| pr.id == SECOND_ID).expect("provider PR").status =
        MultiplanPrStatus::Merged;
    observed.multiplan.revision += 1;
    store::save_multiplan_at_revision(&fixture.store, observed, revision)
        .expect("simulate observed provider merge");
    workspace_runtime::flow_service::reconcile_multiplan_builds(&fixture.store, MULTIPLAN_ID)
        .await
        .expect("preserve observed provider merge");
    let merged =
        store::load_multiplan(&fixture.store, MULTIPLAN_ID).expect("snapshot").expect("multiplan");
    assert_eq!(merged.prs.len(), 2);
    assert_eq!(merged.dependencies.len(), 1);
    assert_eq!(
        merged.prs.iter().find(|pr| pr.id == SECOND_ID).expect("provider PR").status,
        MultiplanPrStatus::Merged
    );
    assert_eq!(build_state(&merged, FIRST_ID).expect("merged stack"), MultiplanBuildState::Ready);
}

#[tokio::test]
async fn cancellation_during_multiplan_merge_preparation_preserves_refs() {
    use shared_errors::FlowRejection;
    use shared_types::{
        LocalCheckResult, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
        LocalMergeStrategy, LocalPullRequestId, LocalRepositoryIdentity,
        MergeLocalPullRequestRequest,
    };
    use std::cell::Cell;
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    let id = multiplan_build_local_pr_id(&execution).expect("binding");
    let repository = git2::Repository::open(&fixture.path).expect("repository");
    let mut config = repository.config().expect("config");
    config.set_str("user.name", "Multiplan fixture").expect("name");
    config.set_str("user.email", "multiplan@example.test").expect("email");
    let signature = repository.signature().expect("signature");
    let empty_tree = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let base = repository
        .commit(
            Some(&execution.package.target_branch),
            &signature,
            &signature,
            "base",
            &repository.find_tree(empty_tree).expect("tree"),
            &[],
        )
        .expect("base");
    let mut tree = repository.treebuilder(None).expect("head tree");
    let blob = repository.blob(b"approved work\n").expect("blob");
    tree.insert("work.txt", blob, 0o100644).expect("entry");
    let head_tree = repository.find_tree(tree.write().expect("tree")).expect("head tree");
    let head = repository
        .commit(
            None,
            &signature,
            &signature,
            "work",
            &head_tree,
            &[&repository.find_commit(base).expect("base commit")],
        )
        .expect("head");
    repository.set_head_detached(base).expect("detach");
    let engine_id = git_engine::LocalPullRequestId::parse(&id).expect("id");
    assert!(matches!(
        git_engine::create_local_pull_request(
            &fixture.path,
            &git_engine::CreateLocalPullRequestRequest {
                id: engine_id.clone(),
                title: "Approved work".to_owned(),
                base: base.to_string(),
                head: head.to_string(),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .expect("create"),
        git_engine::CreateLocalPullRequestOutcome::Created(_)
    ));
    let before = git_engine::open_local_pull_request(&fixture.path, &engine_id).expect("before");
    let common = git_engine::repository_identity(&fixture.path).expect("common");
    fixture
        .store
        .record_local_check_run(
            LocalRepositoryIdentity::new(common.to_str().expect("common path")),
            LocalPullRequestId::new(&id),
            LocalCheckRun {
                head_oid: LocalCommitOid::new(head.to_string()),
                started_at: 3,
                finished_at: 4,
                checks: vec![LocalCheckResult {
                    name: "unit".to_owned(),
                    status: LocalCheckStatus::Passed,
                    output_excerpt: String::new(),
                }],
                verdict: LocalCheckVerdict::Green,
            },
        )
        .await
        .expect("checks");
    let checkpoints = Cell::new(0);
    let result = workspace_runtime::local_review_quality::merge_on_target_with_checkpoint(
        std::path::Path::new(&fixture.path),
        &common,
        &fixture.store,
        MergeLocalPullRequestRequest {
            repository_path: fixture.path.clone(),
            id: LocalPullRequestId::new(&id),
            strategy: LocalMergeStrategy::Merge,
            expected_head_oid: LocalCommitOid::new(head.to_string()),
            expected_base_oid: LocalCommitOid::new(base.to_string()),
            target_branch: execution.package.target_branch.clone(),
            squash_message: None,
        },
        &base.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 1 {
                Ok(())
            } else {
                Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
            }
        },
    )
    .await;
    assert!(matches!(result, Err(Error::Flow { reason: FlowRejection::ExecutionChanged })));
    assert_eq!(checkpoints.get(), 2);
    assert_eq!(repository.refname_to_id(&execution.package.target_branch).expect("target"), base);
    assert_eq!(
        git_engine::open_local_pull_request(&fixture.path, &engine_id).expect("after"),
        before
    );
}

fn pr(id: &str, status: MultiplanPrStatus) -> MultiplanPr {
    MultiplanPr {
        id: id.to_owned(),
        multiplan_id: "multiplan".to_owned(),
        key: id.to_owned(),
        source: MultiplanPrSource::Provider {
            identity: ProviderPrIdentity {
                provider_account_id: "provider".to_owned(),
                repository_remote_id: "remote".to_owned(),
                remote_pull_request_id: id.to_owned(),
            },
        },
        repository_id: "repository".to_owned(),
        repository: MultiplanRepository::unresolved("repository"),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: id.to_owned(),
        stack_id: None,
        stack_position: None,
        status,
        ci: MultiplanCiStatus::Green,
        live_state: None,
        content_hash: "hash".to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::M,
        estimated_minutes: Some(30),
        updated_at_ms: 0,
    }
}

fn snapshot(prs: Vec<MultiplanPr>) -> MultiplanSnapshot {
    MultiplanSnapshot {
        multiplan: Multiplan {
            id: "multiplan".to_owned(),
            title: "Multiplan".to_owned(),
            revision: 1,
            content_hash: "hash".to_owned(),
            repository_ids: vec!["repository".to_owned(), "repository-two".to_owned()],
            agent_questions_enabled: false,
            goal: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        groups: vec![MultiplanGroup {
            id: "group".to_owned(),
            multiplan_id: "multiplan".to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs,
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: Some(MultiplanBuildWindow {
            multiplan_id: "multiplan".to_owned(),
            zone: "Europe/Berlin".to_owned(),
            local_start: "23:00".to_owned(),
            local_end: None,
            days: vec![0],
            enabled: true,
        }),
    }
}

fn edge(from: &str, to: &str, kind: MultiplanDependencyKind) -> MultiplanDependency {
    MultiplanDependency {
        id: format!("{from}-{to}-{kind:?}"),
        multiplan_id: "multiplan".to_owned(),
        from_pr_id: from.to_owned(),
        to_pr_id: to.to_owned(),
        kind,
        evidence: None,
    }
}

fn approve(snapshot: &mut MultiplanSnapshot, id: &str) {
    store::refresh_multiplan_content_hashes(snapshot).expect("canonical hashes");
    let approved_content_hash =
        snapshot.prs.iter().find(|pr| pr.id == id).expect("PR").content_hash.clone();
    snapshot.approvals.push(MultiplanApproval {
        pr_id: id.to_owned(),
        approved_content_hash,
        approved_by: "reviewer".to_owned(),
        approved_at_ms: 0,
        decisions: Vec::new(),
    });
}

fn bucket_ids(snapshot: &MultiplanSnapshot, kind: MultiplanBucket) -> Vec<String> {
    let analysis = analyse_multiplan(snapshot, None).expect("analysis");
    analysis.board.into_iter().find(|group| group.bucket == kind).expect("bucket").pr_ids
}

#[test]
fn groups_every_status_and_unanswered_required_question() {
    let mut data = snapshot(vec![
        pr("running", MultiplanPrStatus::InProgress),
        pr("answer", MultiplanPrStatus::WaitsYou),
        pr("fix", MultiplanPrStatus::NeedsFix),
        pr("ready", MultiplanPrStatus::ReadyMerge),
        pr("approve", MultiplanPrStatus::NotStarted),
        pr("merged", MultiplanPrStatus::Merged),
        pr("question", MultiplanPrStatus::NotStarted),
        pr("blocked", MultiplanPrStatus::NotStarted),
    ]);
    data.dependencies.push(edge("merged", "blocked", MultiplanDependencyKind::Production));
    data.dependencies.push(edge("approve", "blocked", MultiplanDependencyKind::Production));
    data.questions.push(MultiplanQuestion {
        id: "question-id".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: Some("question".to_owned()),
        prompt: "Scope?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "question-hash".to_owned(),
        source: MultiplanQuestionSource::Rule,
        rule_id: Some("scope".to_owned()),
        state: MultiplanQuestionState::Open,
    });
    approve(&mut data, "ready");
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.board.len(), 5);
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsAnswer), vec!["answer", "question"]);
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsApproval), vec!["approve"]);
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["ready"]);
    assert_eq!(bucket_ids(&data, MultiplanBucket::Waiting), vec!["fix", "blocked"]);
    assert_eq!(bucket_ids(&data, MultiplanBucket::InProgress), vec!["running"]);
    let total: usize = analysis.board.iter().map(|group| group.pr_ids.len()).sum();
    assert_eq!(total, 7);
    assert!(analysis.board.iter().all(|group| !group.pr_ids.contains(&"merged".to_owned())));
    assert_eq!(analysis.graph.nodes.len(), 8);
}

#[test]
fn current_decision_clears_question_but_stale_decision_does_not() {
    let mut data = snapshot(vec![pr("question", MultiplanPrStatus::NotStarted)]);
    data.questions.push(MultiplanQuestion {
        id: "question-id".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: Some("question".to_owned()),
        prompt: "Scope?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "new-hash".to_owned(),
        source: MultiplanQuestionSource::Manual,
        rule_id: None,
        state: MultiplanQuestionState::Answered,
    });
    data.decisions.push(MultiplanDecision {
        question_id: "question-id".to_owned(),
        option_id: "yes".to_owned(),
        note: None,
        answered_by: "reviewer".to_owned(),
        answered_at_ms: 0,
        question_content_hash: "old-hash".to_owned(),
    });
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsAnswer), vec!["question"]);
    store::refresh_multiplan_content_hashes(&mut data).expect("canonical hashes");
    data.decisions[0].question_content_hash = data.questions[0].content_hash.clone();
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsApproval), vec!["question"]);
}

#[test]
fn blocking_cycle_reports_only_involved_edges() {
    let mut data = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
        pr("c", MultiplanPrStatus::NotStarted),
    ]);
    data.dependencies = vec![
        edge("a", "b", MultiplanDependencyKind::Production),
        edge("b", "a", MultiplanDependencyKind::Production),
        edge("b", "c", MultiplanDependencyKind::Production),
        edge("c", "a", MultiplanDependencyKind::Relates),
    ];
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    let cycle = analysis.graph.blocking_cycle.expect("typed cycle");
    assert_eq!(cycle.edge_ids.len(), 2);
    assert_eq!(cycle.edge_ids, ["a-b-Production", "b-a-Production"]);
    assert!(analysis.graph.critical_path.is_none());
    assert_eq!(analysis.graph.blocking_edges.len(), 3);
    assert_eq!(analysis.graph.relates_edges.len(), 1);
}

#[test]
fn reason_counts_unique_descendants_and_eligible_children() {
    let mut data = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
        pr("c", MultiplanPrStatus::NotStarted),
        pr("d", MultiplanPrStatus::NotStarted),
        pr("e", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].size = MultiplanSize::L;
    data.prs[0].estimated_minutes = Some(75);
    data.dependencies = vec![
        edge("a", "b", MultiplanDependencyKind::Production),
        edge("a", "c", MultiplanDependencyKind::Production),
        edge("a", "d", MultiplanDependencyKind::Production),
        edge("a", "e", MultiplanDependencyKind::Production),
        edge("b", "e", MultiplanDependencyKind::Production),
        edge("a", "b", MultiplanDependencyKind::Production),
    ];
    data.dependencies[5].evidence = Some("declared".to_owned());
    for id in ["b", "c", "d", "e"] {
        approve(&mut data, id);
    }
    let analysis = analyse_multiplan(&data, Some("a")).expect("analysis");
    assert_eq!(analysis.next.len(), 5);
    let root = &analysis.next[0];
    assert_eq!(root.pr_id, "a");
    assert_eq!(root.reason.unblocked_count, 4);
    assert_eq!(root.reason.unblocked_keys, ["b", "c", "d"]);
    assert_eq!(root.reason.eligible_descendant_count, 3);
    assert_eq!(root.reason.size, MultiplanSize::L);
    assert_eq!(root.reason.estimated_minutes, Some(75));
    assert_eq!(root.reason.context_switch_cost, 0);
    assert_eq!(analysis.graph.blocking_edges.len(), 5);
    assert_eq!(analysis.graph.blocking_edges[0].evidence.as_deref(), Some("declared"));
}

#[test]
fn ranking_ties_are_deterministic_and_unknown_minutes_last() {
    let mut data = snapshot(vec![
        pr("z", MultiplanPrStatus::NotStarted),
        pr("a", MultiplanPrStatus::NotStarted),
        pr("c", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
        pr("d", MultiplanPrStatus::NotStarted),
        pr("e", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = None;
    data.prs[1].estimated_minutes = Some(10);
    data.prs[2].estimated_minutes = Some(20);
    data.prs[3].estimated_minutes = Some(20);
    data.prs[4].estimated_minutes = Some(20);
    data.prs[5].estimated_minutes = Some(20);
    let first = analyse_multiplan(&data, None).expect("first");
    data.prs.reverse();
    let second = analyse_multiplan(&data, None).expect("second");
    let first_ids: Vec<_> = first.next.iter().map(|item| item.pr_id.as_str()).collect();
    let second_ids: Vec<_> = second.next.iter().map(|item| item.pr_id.as_str()).collect();
    assert_eq!(first_ids.len(), 5);
    assert_eq!(first_ids, ["a", "b", "c", "d", "e"]);
    assert_eq!(first_ids, second_ids);
}

#[test]
fn bucket_priority_precedes_descendants_and_minutes() {
    let mut data = snapshot(vec![
        pr("answer", MultiplanPrStatus::WaitsYou),
        pr("approval", MultiplanPrStatus::NotStarted),
        pr("ready", MultiplanPrStatus::ReadyMerge),
        pr("waiting", MultiplanPrStatus::NeedsFix),
        pr("child", MultiplanPrStatus::Merged),
    ]);
    data.prs[0].estimated_minutes = None;
    data.prs[1].estimated_minutes = Some(100);
    data.prs[2].estimated_minutes = Some(1);
    data.dependencies.push(edge("waiting", "child", MultiplanDependencyKind::Production));
    approve(&mut data, "ready");
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    let ids: Vec<_> = analysis.next.iter().map(|item| item.pr_id.as_str()).collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(ids, ["answer", "approval", "ready", "waiting"]);
}

#[test]
fn context_cost_precedes_group_order() {
    let mut data = snapshot(vec![
        pr("current", MultiplanPrStatus::Merged),
        pr("same-group", MultiplanPrStatus::NotStarted),
        pr("same-repository", MultiplanPrStatus::NotStarted),
    ]);
    data.groups[0].order = 1;
    data.groups.push(MultiplanGroup {
        id: "earlier".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        label: "Earlier".to_owned(),
        order: 0,
    });
    data.prs[1].repository_id = "repository-two".to_owned();
    data.prs[2].group_id = "earlier".to_owned();
    let analysis = analyse_multiplan(&data, Some("current")).expect("analysis");
    assert_eq!(analysis.next.len(), 2);
    assert_eq!(analysis.next[0].pr_id, "same-group");
    assert_eq!(analysis.next[0].reason.context_switch_cost, 1);
    assert_eq!(analysis.next[1].pr_id, "same-repository");
    assert_eq!(analysis.next[1].reason.context_switch_cost, 2);
    assert_eq!(analysis.graph.lanes.len(), 2);
    assert_eq!(analysis.graph.lanes[0].id, "earlier");
    let without_context = analyse_multiplan(&data, None).expect("without context");
    assert_eq!(without_context.next.len(), 2);
    assert_eq!(without_context.next[0].pr_id, "same-repository");
}

#[test]
fn eligible_descendants_break_equal_transitive_counts() {
    let mut data = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
        pr("a-child", MultiplanPrStatus::NotStarted),
        pr("b-child", MultiplanPrStatus::NotStarted),
    ]);
    data.dependencies = vec![
        edge("a", "a-child", MultiplanDependencyKind::Production),
        edge("b", "b-child", MultiplanDependencyKind::Production),
    ];
    approve(&mut data, "b-child");
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 4);
    assert_eq!(analysis.next[0].pr_id, "b");
    assert_eq!(analysis.next[0].reason.unblocked_count, 1);
    assert_eq!(analysis.next[0].reason.eligible_descendant_count, 1);
    assert_eq!(analysis.next[1].pr_id, "a");
    assert_eq!(analysis.next[1].reason.eligible_descendant_count, 0);
}

#[test]
fn final_tie_uses_provider_identity_instead_of_display_key() {
    let mut data = snapshot(vec![
        pr("display-z", MultiplanPrStatus::NotStarted),
        pr("display-a", MultiplanPrStatus::NotStarted),
    ]);
    if let MultiplanPrSource::Provider { identity } = &mut data.prs[0].source {
        identity.remote_pull_request_id = "remote-a".to_owned();
    }
    if let MultiplanPrSource::Provider { identity } = &mut data.prs[1].source {
        identity.remote_pull_request_id = "remote-z".to_owned();
    }
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 2);
    assert_eq!(analysis.next[0].pr_id, "display-z");
    assert_eq!(analysis.next[1].pr_id, "display-a");
}

#[test]
fn cross_repository_stack_is_typed_refusal() {
    let mut data = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].stack_id = Some("stack".to_owned());
    data.prs[0].stack_position = Some(0);
    data.prs[1].stack_id = Some("stack".to_owned());
    data.prs[1].stack_position = Some(1);
    data.prs[1].repository_id = "repository-two".to_owned();
    data.dependencies.push(edge("a", "b", MultiplanDependencyKind::Stack));
    assert!(matches!(
        analyse_multiplan(&data, None),
        Err(Error::Multiplan { reason: MultiplanRejection::CrossRepositoryStack })
    ));
    data.dependencies[0].kind = MultiplanDependencyKind::Production;
    assert!(analyse_multiplan(&data, None).is_ok());
    data.dependencies[0].kind = MultiplanDependencyKind::Relates;
    assert!(analyse_multiplan(&data, None).is_ok());
}

#[test]
fn critical_path_counts_minutes_and_flags_unknown_nodes() {
    let mut data = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
        pr("c", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = Some(40);
    data.prs[1].estimated_minutes = None;
    data.prs[2].estimated_minutes = Some(20);
    data.dependencies = vec![
        edge("a", "b", MultiplanDependencyKind::Production),
        edge("b", "c", MultiplanDependencyKind::Production),
        edge("a", "c", MultiplanDependencyKind::Relates),
    ];
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    let path = analysis.graph.critical_path.expect("path");
    assert_eq!(path.pr_ids.len(), 3);
    assert_eq!(path.pr_ids, ["a", "b", "c"]);
    assert_eq!(path.edge_ids.len(), 2);
    assert_eq!(path.edge_ids, ["a-b-Production", "b-c-Production"]);
    assert_eq!(path.minutes, 60);
    assert_eq!(path.unknown_minute_pr_ids, ["b"]);
}

#[test]
fn missing_repository_remains_typed_and_preserves_prs() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    data.prs[0].repository_state = MultiplanRepositoryState::Unavailable {
        reason: shared_types::repository_unavailable::RepositoryUnavailableReason::Missing,
    };
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.graph.nodes.len(), 1);
    assert_eq!(analysis.unavailable_repositories.len(), 1);
    assert_eq!(analysis.board.len(), 5);
    assert_eq!(bucket_ids(&data, MultiplanBucket::Waiting), vec!["a"]);
    assert!(bucket_ids(&data, MultiplanBucket::ReadyToBuild).is_empty());
    assert_eq!(analysis.unavailable_repositories[0].repository_id, "repository");
    assert_eq!(analysis.unavailable_repositories[0].reason, MultiplanUnavailableReason::Missing);
}

#[test]
fn not_opened_repository_stays_distinct_from_missing_in_the_analysis() {
    let mut data = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].repository_state = MultiplanRepositoryState::NotOpenedLocally;
    data.prs[1].repository_id = "repository-two".to_owned();
    data.prs[1].repository_state = MultiplanRepositoryState::Unavailable {
        reason: shared_types::repository_unavailable::RepositoryUnavailableReason::Missing,
    };
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    let expected_unavailable = 2;
    assert_eq!(analysis.unavailable_repositories.len(), expected_unavailable);
    let reasons = analysis
        .unavailable_repositories
        .iter()
        .map(|unavailable| (unavailable.repository_id.as_str(), unavailable.reason))
        .collect::<Vec<_>>();
    assert!(reasons.contains(&("repository", MultiplanUnavailableReason::NotOpenedLocally)));
    assert!(reasons.contains(&("repository-two", MultiplanUnavailableReason::Missing)));
}

#[test]
fn suggested_and_withdrawn_questions_do_not_block() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    approve(&mut data, "a");
    data.questions.push(MultiplanQuestion {
        id: "suggestion".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: Some("a".to_owned()),
        prompt: "Suggestion?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "suggestion-hash".to_owned(),
        source: MultiplanQuestionSource::Agent,
        rule_id: None,
        state: MultiplanQuestionState::Suggested,
    });
    data.questions.push(MultiplanQuestion {
        id: "withdrawn".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: Some("a".to_owned()),
        prompt: "Old rule?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "withdrawn-hash".to_owned(),
        source: MultiplanQuestionSource::Rule,
        rule_id: Some("old-rule".to_owned()),
        state: MultiplanQuestionState::Withdrawn,
    });
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["a"]);
    data.questions[0].state = MultiplanQuestionState::Open;
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsAnswer), vec!["a"]);
}

#[test]
fn multiplan_questions_do_not_change_per_pr_buckets_or_approvals() {
    let mut data = snapshot(vec![
        pr("first", MultiplanPrStatus::NotStarted),
        pr("second", MultiplanPrStatus::NotStarted),
    ]);
    approve(&mut data, "first");
    approve(&mut data, "second");
    data.questions.push(MultiplanQuestion {
        id: "multiplan-question".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: None,
        prompt: "Release?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "multiplan-question-hash".to_owned(),
        source: MultiplanQuestionSource::Manual,
        rule_id: None,
        state: MultiplanQuestionState::Open,
    });
    assert_eq!(data.prs.len(), 2);
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["first", "second"]);
    data.questions[0].state = MultiplanQuestionState::Answered;
    data.decisions.push(MultiplanDecision {
        question_id: "multiplan-question".to_owned(),
        option_id: "yes".to_owned(),
        note: None,
        answered_by: "reviewer".to_owned(),
        answered_at_ms: 0,
        question_content_hash: "multiplan-question-hash".to_owned(),
    });
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["first", "second"]);
    data.questions.push(MultiplanQuestion {
        id: "second-question".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: Some("second".to_owned()),
        prompt: "Scope?".to_owned(),
        options: vec![MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "second-question-hash".to_owned(),
        source: MultiplanQuestionSource::Manual,
        rule_id: None,
        state: MultiplanQuestionState::Open,
    });
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["first"]);
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsAnswer), vec!["second"]);
}

#[test]
fn changed_selected_answer_or_note_invalidates_approval() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    data.questions.push(MultiplanQuestion {
        id: "question".to_owned(),
        multiplan_id: "multiplan".to_owned(),
        pr_id: Some("a".to_owned()),
        prompt: "Which?".to_owned(),
        options: vec![
            MultiplanQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() },
            MultiplanQuestionOption { id: "no".to_owned(), label: "No".to_owned() },
        ],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "question-hash".to_owned(),
        source: MultiplanQuestionSource::Manual,
        rule_id: None,
        state: MultiplanQuestionState::Answered,
    });
    data.decisions.push(MultiplanDecision {
        question_id: "question".to_owned(),
        option_id: "yes".to_owned(),
        note: Some("first".to_owned()),
        answered_by: "reviewer".to_owned(),
        answered_at_ms: 0,
        question_content_hash: "question-hash".to_owned(),
    });
    store::refresh_multiplan_content_hashes(&mut data).expect("canonical question hash");
    data.decisions[0].question_content_hash = data.questions[0].content_hash.clone();
    store::refresh_multiplan_content_hashes(&mut data).expect("canonical PR hash");
    data.approvals.push(MultiplanApproval {
        pr_id: "a".to_owned(),
        approved_content_hash: data.prs[0].content_hash.clone(),
        approved_by: "reviewer".to_owned(),
        approved_at_ms: 0,
        decisions: vec![MultiplanApprovedDecision {
            question_id: "question".to_owned(),
            option_id: "yes".to_owned(),
            note: Some("first".to_owned()),
            question_content_hash: data.questions[0].content_hash.clone(),
        }],
    });
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["a"]);
    data.decisions[0].option_id = "no".to_owned();
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsApproval), vec!["a"]);
    data.decisions[0].option_id = "yes".to_owned();
    data.decisions[0].note = Some("changed".to_owned());
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsApproval), vec!["a"]);
    data.decisions[0].note = Some("first".to_owned());
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), vec!["a"]);
    data.questions[0].prompt = "Changed question with unchanged receipt hash?".to_owned();
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsAnswer), vec!["a"]);
}

#[test]
fn enabled_window_without_days_is_not_build_eligible() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    approve(&mut data, "a");
    data.build_window.as_mut().expect("window").days.clear();
    assert_eq!(bucket_ids(&data, MultiplanBucket::Waiting), vec!["a"]);
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 1);
    assert_eq!(analysis.next[0].reason.eligible_descendant_count, 0);
}

#[test]
fn transitive_descendants_precede_cheaper_competing_candidates() {
    let mut data = snapshot(vec![
        pr("a-cheap", MultiplanPrStatus::NotStarted),
        pr("z-root", MultiplanPrStatus::NotStarted),
        pr("middle", MultiplanPrStatus::NotStarted),
        pr("leaf", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = Some(1);
    data.prs[1].estimated_minutes = Some(100);
    data.dependencies = vec![
        edge("z-root", "middle", MultiplanDependencyKind::Production),
        edge("middle", "leaf", MultiplanDependencyKind::Production),
        edge("a-cheap", "leaf", MultiplanDependencyKind::Production),
    ];
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 4);
    assert_eq!(analysis.next[0].pr_id, "z-root");
    assert_eq!(analysis.next[0].reason.unblocked_count, 2);
    assert_eq!(analysis.next[1].pr_id, "a-cheap");
    assert_eq!(analysis.next[1].reason.unblocked_count, 1);
    assert_eq!(analysis.next[0].reason.eligible_descendant_count, 0);
    assert_eq!(analysis.next[1].reason.eligible_descendant_count, 0);
}

#[test]
fn critical_path_prefers_minutes_over_longer_competing_path() {
    let mut data = snapshot(vec![
        pr("a-light", MultiplanPrStatus::NotStarted),
        pr("b-light", MultiplanPrStatus::NotStarted),
        pr("z-heavy", MultiplanPrStatus::NotStarted),
        pr("sink", MultiplanPrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = Some(1);
    data.prs[1].estimated_minutes = Some(1);
    data.prs[2].estimated_minutes = Some(100);
    data.prs[3].estimated_minutes = Some(10);
    data.dependencies = vec![
        edge("a-light", "b-light", MultiplanDependencyKind::Production),
        edge("b-light", "sink", MultiplanDependencyKind::Production),
        edge("z-heavy", "sink", MultiplanDependencyKind::Production),
    ];
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.graph.nodes.len(), 4);
    assert_eq!(analysis.graph.blocking_edges.len(), 3);
    let path = analysis.graph.critical_path.expect("weighted path");
    assert_eq!(path.pr_ids, ["z-heavy", "sink"]);
    assert_eq!(path.edge_ids, ["z-heavy-sink-Production"]);
    assert_eq!(path.minutes, 110);
}

#[test]
fn material_edit_with_unchanged_hash_invalidates_approval() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    approve(&mut data, "a");
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), ["a"]);
    let old_hash = data.prs[0].content_hash.clone();
    data.prs[0].title = "Changed material plan".to_owned();
    assert_eq!(data.prs[0].content_hash, old_hash);
    let analysis = analyse_multiplan(&data, None).expect("analysis");
    assert_eq!(analysis.snapshot.prs.len(), 1);
    assert_ne!(analysis.snapshot.prs[0].content_hash, old_hash);
    assert_eq!(analysis.snapshot.approvals[0].approved_content_hash, old_hash);
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsApproval), ["a"]);
}

#[test]
fn invalidated_approval_receipt_cannot_become_current() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    approve(&mut data, "a");
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), ["a"]);
    data.approvals[0].approved_content_hash = format!("invalidated:{}", data.prs[0].content_hash);
    assert_eq!(bucket_ids(&data, MultiplanBucket::NeedsApproval), ["a"]);
}

#[test]
fn invalid_clock_or_zone_cannot_be_ready_to_build() {
    let mut data = snapshot(vec![pr("a", MultiplanPrStatus::NotStarted)]);
    approve(&mut data, "a");
    assert_eq!(bucket_ids(&data, MultiplanBucket::ReadyToBuild), ["a"]);
    data.build_window.as_mut().expect("window").local_start = "99:99".to_owned();
    assert!(analyse_multiplan(&data, None).is_err());
    data.build_window.as_mut().expect("window").local_start = "23:00".to_owned();
    data.build_window.as_mut().expect("window").local_end = Some("24:00".to_owned());
    assert!(analyse_multiplan(&data, None).is_err());
    data.build_window.as_mut().expect("window").local_end = None;
    data.build_window.as_mut().expect("window").zone = "Europe/Not_A_Zone".to_owned();
    assert!(analyse_multiplan(&data, None).is_err());
}

struct PrerequisiteCase {
    kind: MultiplanDependencyKind,
    prerequisite_approved: bool,
    expected: MultiplanBucket,
}

fn stacked(mut pr: MultiplanPr, position: i64) -> MultiplanPr {
    pr.stack_id = Some("stack".to_owned());
    pr.stack_position = Some(position);
    pr
}

#[test]
fn approved_ready_merge_production_prerequisite_unblocks_board_and_build_alike() {
    let cases = [
        PrerequisiteCase {
            kind: MultiplanDependencyKind::Production,
            prerequisite_approved: true,
            expected: MultiplanBucket::NeedsApproval,
        },
        PrerequisiteCase {
            kind: MultiplanDependencyKind::Production,
            prerequisite_approved: false,
            expected: MultiplanBucket::Waiting,
        },
        PrerequisiteCase {
            kind: MultiplanDependencyKind::Stack,
            prerequisite_approved: true,
            expected: MultiplanBucket::Waiting,
        },
    ];
    let mut exercised = BTreeSet::new();
    for case in &cases {
        let mut data = snapshot(vec![
            stacked(pr("prerequisite", MultiplanPrStatus::ReadyMerge), 0),
            stacked(pr("dependent", MultiplanPrStatus::NotStarted), 1),
        ]);
        data.dependencies.push(edge("prerequisite", "dependent", case.kind));
        if case.prerequisite_approved {
            approve(&mut data, "prerequisite");
        }
        store::refresh_multiplan_content_hashes(&mut data).expect("canonical hashes");
        assert_eq!(bucket_ids(&data, case.expected), ["dependent"], "{:?}", case.kind);
        let expected_build = if case.expected == MultiplanBucket::NeedsApproval {
            MultiplanBuildState::Ready
        } else {
            MultiplanBuildState::Queued {
                waiting_on_pr_ids: vec!["prerequisite".to_owned()],
                waiting_on_checks: false,
            }
        };
        assert_eq!(build_state(&data, "dependent").expect("build state"), expected_build);
        exercised.insert(case.expected);
    }
    assert!(exercised.contains(&MultiplanBucket::NeedsApproval));
    assert!(exercised.contains(&MultiplanBucket::Waiting));
}

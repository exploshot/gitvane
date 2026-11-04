use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, ProgrammeRejection};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNode, FlowPackage, ProgrammeFlowApproval,
};
use shared_types::programme::{
    Programme, ProgrammeApprovalState, ProgrammeBuildState, ProgrammeCiStatus, ProgrammeDependency,
    ProgrammeDependencyKind, ProgrammeGroup, ProgrammePr, ProgrammePrSource, ProgrammePrStatus,
    ProgrammeQuestion, ProgrammeQuestionOption, ProgrammeRepositoryState, ProgrammeSize,
    ProgrammeSnapshot,
};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::programme::{
    approval_gate, approval_state, approve_snapshot, build_state, merge_guard,
    programme_build_local_pr_id, programme_local_pr_id, queued_builds, ready_build_package,
    require_flow_merge_identity, require_flow_package, start_ready_build,
};

const PROGRAMME_ID: &str = "programme-1";
const FIRST_ID: &str = "pr-1";
const SECOND_ID: &str = "pr-2";
const FIRST_KEY: &str = "GV-1";
const SECOND_KEY: &str = "GV-2";
const FIRST_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_HASH: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn pr(id: &str, key: &str, repository_id: &str, content_hash: &str) -> ProgrammePr {
    ProgrammePr {
        id: id.to_owned(),
        programme_id: PROGRAMME_ID.to_owned(),
        key: key.to_owned(),
        source: ProgrammePrSource::Local { branch_ref: format!("refs/heads/{key}") },
        repository_id: repository_id.to_owned(),
        repository_state: ProgrammeRepositoryState::Available,
        group_id: "group-1".to_owned(),
        title: key.to_owned(),
        stack_id: None,
        stack_position: None,
        status: ProgrammePrStatus::NotStarted,
        ci: ProgrammeCiStatus::Unknown,
        content_hash: content_hash.to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: ProgrammeSize::S,
        estimated_minutes: None,
        updated_at_ms: 1,
    }
}

fn fixture() -> ProgrammeSnapshot {
    let mut snapshot = ProgrammeSnapshot {
        programme: Programme {
            id: PROGRAMME_ID.to_owned(),
            title: "Release".to_owned(),
            revision: 1,
            content_hash: FIRST_HASH.to_owned(),
            repository_ids: vec!["repo-1".to_owned(), "repo-2".to_owned()],
            agent_questions_enabled: false,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        groups: vec![ProgrammeGroup {
            id: "group-1".to_owned(),
            programme_id: PROGRAMME_ID.to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs: vec![
            pr(FIRST_ID, FIRST_KEY, "repo-1", FIRST_HASH),
            pr(SECOND_ID, SECOND_KEY, "repo-1", SECOND_HASH),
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

fn refresh_hashes(snapshot: &mut ProgrammeSnapshot) {
    store::refresh_programme_content_hashes(snapshot).expect("programme hashes");
}

fn approve_current(
    snapshot: &mut ProgrammeSnapshot,
    key: &str,
    revision: i64,
    at: i64,
) -> shared_errors::Result<shared_types::programme::ProgrammeApprovalReceipt> {
    refresh_hashes(snapshot);
    let pr = snapshot.prs.iter().find(|pr| pr.key == key).expect("fixture PR");
    let hash = pr.content_hash.clone();
    approve_snapshot(snapshot, key, revision, &hash, at)
}

fn dependency(from: &str, to: &str, kind: ProgrammeDependencyKind) -> ProgrammeDependency {
    ProgrammeDependency {
        programme_id: PROGRAMME_ID.to_owned(),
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
    assert_eq!(receipt.programme_revision, 2);
    assert_eq!(receipt.build_state, ProgrammeBuildState::Ready);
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
    snapshot.programme.revision = 3;
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.approvals.len(), 1);
    assert_eq!(
        approval_state(&snapshot, SECOND_ID).expect("approval state"),
        ProgrammeApprovalState::Changed
    );
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 0);
    assert_eq!(snapshot.programme.revision, 3);
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 3, &old_hash, 4);
    assert!(matches!(result, Err(Error::Programme { reason: ProgrammeRejection::Stale })));
}

#[test]
fn blocked_stack_pr_stays_queued() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, ProgrammeDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 1);
    let receipt = approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(
        receipt.build_state,
        ProgrammeBuildState::Queued {
            waiting_on_pr_ids: vec![FIRST_ID.to_owned()],
            waiting_on_checks: false,
        }
    );
    assert_eq!(snapshot.prs[1].status, ProgrammePrStatus::NotStarted);
}

#[test]
fn blocking_cycle_refuses_approval_with_typed_error() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, ProgrammeDependencyKind::Stack));
    snapshot.dependencies.push(dependency(SECOND_ID, FIRST_ID, ProgrammeDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 2);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(
        result,
        Err(Error::Programme { reason: ProgrammeRejection::DependencyCycle })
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
        ProgrammeDependencyKind::Production,
    ));
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.dependencies.len(), 1);
    assert_eq!(
        build_state(&snapshot, SECOND_ID).expect("blocked"),
        ProgrammeBuildState::Queued {
            waiting_on_pr_ids: vec![FIRST_ID.to_owned()],
            waiting_on_checks: false,
        }
    );
    snapshot.prs[0].status = ProgrammePrStatus::ReadyMerge;
    assert_eq!(build_state(&snapshot, SECOND_ID).expect("built"), ProgrammeBuildState::Ready);
}

#[test]
fn cross_repository_stack_refuses_with_typed_error() {
    let mut snapshot = fixture();
    snapshot.prs[0].repository_id = "repo-2".to_owned();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, ProgrammeDependencyKind::Stack));
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.dependencies.len(), 1);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(
        result,
        Err(Error::Programme { reason: ProgrammeRejection::CrossRepositoryStack })
    ));
}

#[test]
fn unanswered_required_question_refuses_approval() {
    let mut snapshot = fixture();
    snapshot.questions.push(ProgrammeQuestion {
        id: "question-1".to_owned(),
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: Some(SECOND_ID.to_owned()),
        prompt: "Ship?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: FIRST_HASH.to_owned(),
        source: shared_types::programme::ProgrammeQuestionSource::Manual,
        rule_id: None,
        state: shared_types::programme::ProgrammeQuestionState::Open,
    });
    assert_eq!(snapshot.questions.len(), 1);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(result, Err(Error::Programme { reason: ProgrammeRejection::QuestionsOpen })));
    assert_eq!(snapshot.approvals.len(), 0);
}

#[test]
fn missing_repository_is_a_typed_unavailable_state() {
    let mut snapshot = fixture();
    snapshot.prs[1].repository_state = ProgrammeRepositoryState::Unavailable {
        reason: shared_types::repository_unavailable::RepositoryUnavailableReason::Missing,
    };
    assert_eq!(snapshot.prs.len(), 2);
    let result = approve_current(&mut snapshot, SECOND_KEY, 1, 2);
    assert!(matches!(
        result,
        Err(Error::Programme { reason: ProgrammeRejection::RepositoryUnavailable })
    ));
}

#[test]
fn failed_ci_keeps_approved_pr_queued() {
    let mut snapshot = fixture();
    snapshot.prs[1].ci = ProgrammeCiStatus::Red;
    assert_eq!(snapshot.prs.len(), 2);
    let receipt = approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(
        receipt.build_state,
        ProgrammeBuildState::Queued { waiting_on_pr_ids: Vec::new(), waiting_on_checks: true }
    );
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 1);
}

#[test]
fn flow_gate_rechecks_current_approval_after_content_change() {
    let mut snapshot = fixture();
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    assert_eq!(snapshot.prs.len(), 2);
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    assert_eq!(approval_gate(&snapshot, &gate).expect("current approval").id, SECOND_ID);
    snapshot.prs[1].steps.push(shared_types::programme::ProgrammeStep {
        id: "step-1".to_owned(),
        label: "Changed implementation".to_owned(),
        done: false,
        evidence: None,
    });
    refresh_hashes(&mut snapshot);
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
}

#[test]
fn flow_gate_refuses_blocked_dependency() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, ProgrammeDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 1);
    approve_current(&mut snapshot, SECOND_KEY, 1, 2).expect("approve");
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Programme { reason: ProgrammeRejection::BuildBlocked })
    ));
}

#[test]
fn flow_package_preserves_programme_gate_on_wire() {
    let snapshot = fixture();
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    let package = FlowPackage {
        repository_path: "/workspace/repository".to_owned(),
        title: "Build".to_owned(),
        brief: "Approved build".to_owned(),
        target_branch: "refs/heads/main".to_owned(),
        plan: None,
        programme_approval: Some(gate.clone()),
    };
    let wire = serde_json::to_vec(&package).expect("flow package JSON");
    let restored: FlowPackage = serde_json::from_slice(&wire).expect("flow package");
    assert_eq!(restored.programme_approval, Some(gate));
}

fn bound_execution(gate: ProgrammeFlowApproval) -> FlowExecution {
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
            programme_approval: Some(gate),
        },
        1,
    )
    .expect("execution")
}

#[test]
fn one_programme_approval_cannot_merge_another_local_pr() {
    let snapshot = fixture();
    assert_eq!(snapshot.prs.len(), 2);
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    let execution = bound_execution(gate);
    let other = programme_local_pr_id(PROGRAMME_ID, FIRST_ID).expect("other PR binding");
    assert!(matches!(
        require_flow_merge_identity(&execution, &other),
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let bound = programme_build_local_pr_id(&execution).expect("local PR binding");
    require_flow_merge_identity(&execution, &bound).expect("same PR");
    let mut changed = execution.clone();
    changed.package.target_branch = "refs/heads/other".to_owned();
    assert_ne!(programme_build_local_pr_id(&changed).expect("target identity"), bound);
    changed = execution.clone();
    changed.package.programme_approval.as_mut().expect("gate").approved_content_hash =
        FIRST_HASH.to_owned();
    assert_ne!(programme_build_local_pr_id(&changed).expect("hash identity"), bound);
    changed = execution;
    changed.id = "22222222222222222222222222222222".to_owned();
    assert_ne!(programme_build_local_pr_id(&changed).expect("build identity"), bound);
}

struct ProgrammeFlowRunner {
    outcomes: Mutex<VecDeque<&'static str>>,
}

impl FlowNodeRunner for ProgrammeFlowRunner {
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
    gate: ProgrammeFlowApproval,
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
    snapshot.programme.repository_ids = vec![REPOSITORY_ID.to_owned()];
    snapshot.prs[0].repository_id = REPOSITORY_ID.to_owned();
    refresh_hashes(&mut snapshot);
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_programme_at_revision(&store, snapshot, None).expect("programme");
    let receipt = workspace_runtime::programme::approve(&store, PROGRAMME_ID, SECOND_KEY, 1, &hash)
        .expect("approval");
    assert_eq!(receipt.build_state, ProgrammeBuildState::Ready);
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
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
    let runner = Arc::new(ProgrammeFlowRunner {
        outcomes: Mutex::new(VecDeque::from([
            "completed",
            "completed",
            "accepted",
            "completed",
            "passed",
            "cleanup",
        ])),
    });
    let other = programme_local_pr_id(PROGRAMME_ID, FIRST_ID).expect("other PR binding");
    assert!(
        merge_guard(&store, &path, &other, "refs/heads/GV-2")
            .await
            .expect("unrelated PR")
            .is_none()
    );
    let bound = programme_local_pr_id(PROGRAMME_ID, SECOND_ID).expect("legacy local PR binding");
    assert!(matches!(
        merge_guard(&store, &path, &bound, "refs/heads/GV-2").await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let ungated = FlowPackage {
        repository_path: path.clone(),
        title: "Unapproved".to_owned(),
        brief: "Unapproved flow".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Unapproved flow".to_owned()]),
        programme_approval: None,
    };
    require_flow_package(&store, &ungated).await.expect("unrelated flow");
    let approved =
        ready_build_package(&store, &gate, path.clone()).await.expect("approved package");
    require_flow_package(&store, &approved).await.expect("approved package");
    let mut changed_plan = approved.clone();
    changed_plan.plan = Some(vec!["other work".to_owned()]);
    assert!(matches!(
        require_flow_package(&store, &changed_plan).await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let mut changed_target = approved;
    changed_target.target_branch = "refs/heads/other".to_owned();
    assert!(matches!(
        require_flow_package(&store, &changed_target).await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let execution = start_ready_build(
        Arc::clone(&store),
        Arc::clone(&runner) as Arc<dyn FlowNodeRunner>,
        gate.clone(),
        path.clone(),
        "refs/heads/GV-2".to_owned(),
        None,
    )
    .await
    .expect("flow execution");
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    assert_eq!(execution.package.programme_approval.as_ref(), Some(&gate));
    let persisted = store.get_flow_execution(execution.id.clone()).await.expect("stored flow");
    assert_eq!(persisted, execution);
    let claimed =
        store::load_programme(&store, PROGRAMME_ID).expect("claimed programme").expect("programme");
    assert_eq!(claimed.prs.len(), 1);
    assert_eq!(claimed.prs[0].status, ProgrammePrStatus::InProgress);
    let repeated = start_ready_build(
        Arc::clone(&store),
        runner,
        gate,
        path,
        "refs/heads/GV-2".to_owned(),
        None,
    )
    .await;
    assert!(matches!(repeated, Err(Error::Programme { reason: ProgrammeRejection::BuildBlocked })));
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
    let id = programme_build_local_pr_id(&execution).expect("binding");
    assert!(!execution.nodes.is_empty());
    execution.nodes[0].local_pull_request_ids.push(id);
    execution.nodes[0]
        .agent_run_ids
        .push(shared_types::agent_runtime::AgentRunId::from_bytes([3; 16]).to_hex());
    let snapshot =
        store::load_programme(&fixture.store, PROGRAMME_ID).expect("snapshot").expect("programme");
    fixture
        .store
        .create_programme_flow_execution(execution, snapshot.programme.revision)
        .await
        .expect("claim")
}

#[tokio::test]
async fn alternate_author_publication_cannot_bypass_current_or_stale_programme_approval() {
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    assert!(!execution.nodes.is_empty());
    assert_eq!(execution.nodes[0].agent_run_ids.len(), 1);
    let alternate = format!("local-{}", execution.nodes[0].agent_run_ids[0]);
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &alternate, &execution.package.target_branch)
            .await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let mut snapshot =
        store::load_programme(&fixture.store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(snapshot.prs.len(), 1);
    let revision = snapshot.programme.revision;
    snapshot.prs[0].title = "Changed approved work".to_owned();
    refresh_hashes(&mut snapshot);
    snapshot.programme.revision += 1;
    store::save_programme_at_revision(&fixture.store, snapshot, revision).expect("change");
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &alternate, &execution.package.target_branch)
            .await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
}

#[tokio::test]
async fn manual_merge_requires_the_artifacts_original_hash_and_target() {
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    let id = programme_build_local_pr_id(&execution).expect("binding");
    let guard = merge_guard(&fixture.store, &fixture.path, &id, &execution.package.target_branch)
        .await
        .expect("guard")
        .expect("programme guard");
    assert_eq!(guard.execution_id, execution.id);
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &id, "refs/heads/other").await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let mut snapshot =
        store::load_programme(&fixture.store, PROGRAMME_ID).expect("snapshot").expect("programme");
    assert_eq!(snapshot.prs.len(), 1);
    let revision = snapshot.programme.revision;
    snapshot.prs[0].title = "Changed requirement".to_owned();
    refresh_hashes(&mut snapshot);
    let changed_hash = snapshot.prs[0].content_hash.clone();
    assert_ne!(changed_hash, fixture.gate.approved_content_hash);
    snapshot.programme.revision += 1;
    store::save_programme_at_revision(&fixture.store, snapshot, revision).expect("edit");
    workspace_runtime::programme::approve(
        &fixture.store,
        PROGRAMME_ID,
        SECOND_KEY,
        revision + 1,
        &changed_hash,
    )
    .expect("reapprove");
    assert!(matches!(
        merge_guard(&fixture.store, &fixture.path, &id, &execution.package.target_branch).await,
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
}

#[tokio::test]
async fn approved_answers_notes_and_verification_reach_the_agent_package() {
    use shared_types::programme::{
        ProgrammeDecision, ProgrammeQuestionSource, ProgrammeQuestionState, ProgrammeVerifyCheck,
        ProgrammeVerifyLocation, ProgrammeVerifyOutcome,
    };
    let fixture = build_fixture().await;
    let mut snapshot =
        store::load_programme(&fixture.store, PROGRAMME_ID).expect("snapshot").expect("programme");
    assert_eq!(snapshot.prs.len(), 1);
    let revision = snapshot.programme.revision;
    snapshot.prs[0].verify_checks.push(ProgrammeVerifyCheck {
        id: "verify-1".to_owned(),
        label: "Verify rollback after cancellation".to_owned(),
        where_to_run: ProgrammeVerifyLocation::Sandbox,
        outcome: ProgrammeVerifyOutcome::Planned,
        evidence: None,
        observed_at_ms: None,
    });
    snapshot.questions.push(ProgrammeQuestion {
        id: "question-1".to_owned(),
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: Some(SECOND_ID.to_owned()),
        prompt: "Which storage mode?".to_owned(),
        options: vec![ProgrammeQuestionOption {
            id: "option-1".to_owned(),
            label: "Transactional".to_owned(),
        }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: FIRST_HASH.to_owned(),
        source: ProgrammeQuestionSource::Manual,
        rule_id: None,
        state: ProgrammeQuestionState::Answered,
    });
    refresh_hashes(&mut snapshot);
    snapshot.decisions.push(ProgrammeDecision {
        question_id: "question-1".to_owned(),
        option_id: "option-1".to_owned(),
        note: Some("Preserve cancellation before commit".to_owned()),
        answered_by: "local".to_owned(),
        answered_at_ms: 3,
        question_content_hash: snapshot.questions[0].content_hash.clone(),
    });
    refresh_hashes(&mut snapshot);
    snapshot.programme.revision += 1;
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_programme_at_revision(&fixture.store, snapshot, revision).expect("save");
    workspace_runtime::programme::approve(
        &fixture.store,
        PROGRAMME_ID,
        SECOND_KEY,
        revision + 1,
        &hash,
    )
    .expect("approve");
    let gate = ProgrammeFlowApproval { approved_content_hash: hash, ..fixture.gate.clone() };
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
async fn provider_source_starts_a_claimed_flow_using_its_linked_head_branch() {
    use shared_types::programme::ProviderPrIdentity;
    let fixture = build_fixture().await;
    let account = store::RecordId::generate().expect("account");
    fixture
        .store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: account.clone(),
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://api.github.com".to_owned(),
            remote_account_id: "account-1".to_owned(),
            credential_reference: store::CredentialReference::parse("credential-1")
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
        store::load_programme(&fixture.store, PROGRAMME_ID).expect("snapshot").expect("programme");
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
    let revision = snapshot.programme.revision;
    snapshot.prs[0].source = ProgrammePrSource::Provider {
        identity: ProviderPrIdentity {
            provider_account_id: account.as_str().to_owned(),
            repository_remote_id: "remote-repo-1".to_owned(),
            remote_pull_request_id: "remote-pr-7".to_owned(),
        },
    };
    refresh_hashes(&mut snapshot);
    snapshot.programme.revision += 1;
    let hash = snapshot.prs[0].content_hash.clone();
    store::save_programme_at_revision(&fixture.store, snapshot, revision)
        .expect("save provider source");
    workspace_runtime::programme::approve(
        &fixture.store,
        PROGRAMME_ID,
        SECOND_KEY,
        revision + 1,
        &hash,
    )
    .expect("approve");
    let gate = ProgrammeFlowApproval { approved_content_hash: hash, ..fixture.gate.clone() };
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
        Err(Error::Programme { reason: ProgrammeRejection::BuildUnavailable })
    ));
    git.find_reference(branch).expect("branch").delete().expect("remove branch");
    assert!(matches!(
        ready_build_package(&fixture.store, &gate, fixture.path.clone()).await,
        Err(Error::Programme { reason: ProgrammeRejection::BuildUnavailable })
    ));
    git.reference(branch, head, false, "restore").expect("restore head");
    let execution = start_ready_build(
        fixture.store.clone(),
        Arc::new(ProgrammeFlowRunner {
            outcomes: Mutex::new(VecDeque::from(["completed", "completed", "accepted"])),
        }),
        gate.clone(),
        fixture.path.clone(),
        "refs/heads/feature/provider".to_owned(),
        None,
    )
    .await
    .expect("provider build");
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    assert_eq!(execution.package.programme_approval, Some(gate));
    assert_eq!(execution.package.target_branch, "refs/heads/feature/provider");
    let snapshot =
        store::load_programme(&fixture.store, PROGRAMME_ID).expect("snapshot").expect("programme");
    assert_eq!(snapshot.prs.len(), 1);
    assert_eq!(snapshot.prs[0].status, ProgrammePrStatus::InProgress);
}

#[tokio::test]
async fn cancellation_during_programme_merge_preparation_preserves_refs() {
    use shared_errors::FlowRejection;
    use shared_types::{
        LocalCheckResult, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
        LocalMergeStrategy, LocalPullRequestId, LocalRepositoryIdentity,
        MergeLocalPullRequestRequest,
    };
    use std::cell::Cell;
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    let id = programme_build_local_pr_id(&execution).expect("binding");
    let repository = git2::Repository::open(&fixture.path).expect("repository");
    let mut config = repository.config().expect("config");
    config.set_str("user.name", "Programme fixture").expect("name");
    config.set_str("user.email", "programme@example.test").expect("email");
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

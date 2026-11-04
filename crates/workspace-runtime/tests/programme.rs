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
use store::pr_content_hash;
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::programme::{
    approval_gate, approval_state, approve_snapshot, build_state, merge_guard,
    programme_local_pr_id, queued_builds, require_flow_merge_identity, require_flow_package,
    start_ready_build,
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
    for question in &mut snapshot.questions {
        question.content_hash = store::question_content_hash(question).expect("question hash");
    }
    let ids: Vec<_> = snapshot.prs.iter().map(|pr| pr.id.clone()).collect();
    for id in ids {
        let hash = pr_content_hash(snapshot, &id).expect("material hash");
        snapshot.prs.iter_mut().find(|pr| pr.id == id).expect("fixture PR").content_hash = hash;
    }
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
    assert!(matches!(result, Err(Error::Programme { reason: ProgrammeRejection::BlockingCycle })));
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

#[test]
fn one_programme_approval_cannot_merge_another_local_pr() {
    let snapshot = fixture();
    assert_eq!(snapshot.prs.len(), 2);
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: snapshot.prs[1].content_hash.clone(),
    };
    let other = programme_local_pr_id(PROGRAMME_ID, FIRST_ID).expect("other PR binding");
    assert!(matches!(
        require_flow_merge_identity(&gate, &other),
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    let bound = programme_local_pr_id(PROGRAMME_ID, SECOND_ID).expect("local PR binding");
    require_flow_merge_identity(&gate, &bound).expect("same PR");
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

#[tokio::test]
async fn ready_approval_enters_the_persisted_flow_execution() {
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
    store::save_programme(&store, snapshot).expect("programme");
    let receipt = workspace_runtime::programme::approve(&store, PROGRAMME_ID, SECOND_KEY, 1, &hash)
        .expect("approval");
    assert_eq!(receipt.build_state, ProgrammeBuildState::Ready);
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: hash,
    };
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
    let path = repository_path.to_str().expect("repository path").to_owned();
    let other = programme_local_pr_id(PROGRAMME_ID, FIRST_ID).expect("other PR binding");
    assert_eq!(merge_guard(&store, &path, &other).await.expect("unrelated PR"), None);
    let bound = programme_local_pr_id(PROGRAMME_ID, SECOND_ID).expect("local PR binding");
    assert_eq!(
        merge_guard(&store, &path, &bound).await.expect("merge guard"),
        Some((PROGRAMME_ID.to_owned(), receipt.programme_revision))
    );
    let ungated = FlowPackage {
        repository_path: path.clone(),
        title: "Unapproved".to_owned(),
        brief: "Unapproved flow".to_owned(),
        target_branch: "main".to_owned(),
        plan: Some(vec!["Unapproved flow".to_owned()]),
        programme_approval: None,
    };
    require_flow_package(&store, &ungated).await.expect("unrelated flow");
    let approved = FlowPackage {
        repository_path: path.clone(),
        title: SECOND_KEY.to_owned(),
        brief: format!(
            "Implement approved programme PR {SECOND_ID} at content hash {}.\n",
            gate.approved_content_hash
        ),
        target_branch: "refs/heads/GV-2".to_owned(),
        plan: Some(vec![format!(
            "Implement approved programme PR {SECOND_ID} at content hash {}.\n",
            gate.approved_content_hash
        )]),
        programme_approval: Some(gate.clone()),
    };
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

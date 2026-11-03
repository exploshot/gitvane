use shared_errors::{Error, ProgrammeRejection};
use shared_types::flow::{FlowPackage, ProgrammeFlowApproval};
use shared_types::programme::{
    Programme, ProgrammeApprovalState, ProgrammeBuildState, ProgrammeCiStatus, ProgrammeDependency,
    ProgrammeDependencyKind, ProgrammeGroup, ProgrammePr, ProgrammePrSource, ProgrammePrStatus,
    ProgrammeQuestion, ProgrammeQuestionOption, ProgrammeRepositoryState, ProgrammeSize,
    ProgrammeSnapshot,
};
use workspace_runtime::programme::{
    approval_gate, approval_state, approve_snapshot, build_state, change_content_hash_snapshot,
    queued_builds,
};

const PROGRAMME_ID: &str = "programme-1";
const FIRST_ID: &str = "pr-1";
const SECOND_ID: &str = "pr-2";
const FIRST_KEY: &str = "GV-1";
const SECOND_KEY: &str = "GV-2";
const FIRST_HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_HASH: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CHANGED_HASH: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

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
    ProgrammeSnapshot {
        programme: Programme {
            id: PROGRAMME_ID.to_owned(),
            title: "Release".to_owned(),
            revision: 1,
            content_hash: FIRST_HASH.to_owned(),
            repository_ids: vec!["repo-1".to_owned(), "repo-2".to_owned()],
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
    }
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
    let receipt = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2).expect("approve");
    assert_eq!(receipt.approval.approved_content_hash, SECOND_HASH);
    assert_eq!(receipt.programme_revision, 2);
    assert_eq!(receipt.build_state, ProgrammeBuildState::Ready);
    assert_eq!(snapshot.approvals.len(), 1);
    assert_eq!(snapshot.approvals[0], receipt.approval);
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 1);
}

#[test]
fn changed_content_drops_approval_and_refuses_old_hash() {
    let mut snapshot = fixture();
    approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2).expect("approve");
    let changed = change_content_hash_snapshot(&mut snapshot, SECOND_ID, 2, CHANGED_HASH, 3)
        .expect("change content");
    assert!(changed);
    assert_eq!(snapshot.prs.len(), 2);
    assert_eq!(snapshot.approvals.len(), 1);
    assert_eq!(
        approval_state(&snapshot, SECOND_ID).expect("approval state"),
        ProgrammeApprovalState::Changed
    );
    assert_eq!(queued_builds(&snapshot).expect("queue").len(), 0);
    assert_eq!(snapshot.programme.revision, 3);
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 3, SECOND_HASH, 4);
    assert!(matches!(result, Err(Error::Programme { reason: ProgrammeRejection::Stale })));
}

#[test]
fn blocked_stack_pr_stays_queued() {
    let mut snapshot = fixture();
    snapshot.dependencies.push(dependency(FIRST_ID, SECOND_ID, ProgrammeDependencyKind::Stack));
    assert_eq!(snapshot.dependencies.len(), 1);
    let receipt = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2).expect("approve");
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
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2);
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
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2);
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
    });
    assert_eq!(snapshot.questions.len(), 1);
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2);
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
    let result = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2);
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
    let receipt = approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2).expect("approve");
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
        approved_content_hash: SECOND_HASH.to_owned(),
    };
    assert_eq!(snapshot.prs.len(), 2);
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Programme { reason: ProgrammeRejection::ApprovalRequired })
    ));
    approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2).expect("approve");
    assert_eq!(approval_gate(&snapshot, &gate).expect("current approval").id, SECOND_ID);
    change_content_hash_snapshot(&mut snapshot, SECOND_ID, 2, CHANGED_HASH, 3)
        .expect("change content");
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
    approve_snapshot(&mut snapshot, SECOND_KEY, 1, SECOND_HASH, 2).expect("approve");
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: SECOND_HASH.to_owned(),
    };
    assert!(matches!(
        approval_gate(&snapshot, &gate),
        Err(Error::Programme { reason: ProgrammeRejection::BuildBlocked })
    ));
}

#[test]
fn flow_package_preserves_programme_gate_on_wire() {
    let gate = ProgrammeFlowApproval {
        programme_id: PROGRAMME_ID.to_owned(),
        pr_id: SECOND_ID.to_owned(),
        approved_content_hash: SECOND_HASH.to_owned(),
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

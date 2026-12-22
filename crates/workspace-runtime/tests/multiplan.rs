use crate::record_seed::SeedStore;

use std::sync::Arc;

use shared_errors::{Error, MultiplanRejection};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowPackage, MultiplanFlowApproval};
use shared_types::multiplan::{
    Multiplan, MultiplanApproval, MultiplanApprovalState, MultiplanApprovedDecision,
    MultiplanAskRequest, MultiplanBucket, MultiplanBuildState, MultiplanBuildWindow,
    MultiplanCiStatus, MultiplanDecision, MultiplanDependency, MultiplanDependencyKind,
    MultiplanEdit, MultiplanGroup, MultiplanPatchOp, MultiplanPr, MultiplanPrSource,
    MultiplanPrStatus, MultiplanQuestion, MultiplanQuestionOption, MultiplanQuestionSource,
    MultiplanQuestionState, MultiplanRepository, MultiplanRepositoryState, MultiplanSize,
    MultiplanSnapshot, MultiplanStandingState, ProviderPrIdentity,
};
use workspace_runtime::multiplan::{
    analyse_multiplan, approval_gate, approval_state, approve_snapshot, build_state, merge_guard,
    mint_build_local_pr_id, multiplan_build_local_pr_id, multiplan_local_pr_id, queued_builds,
    ready_build_package, require_flow_merge_identity, standings,
};
use workspace_runtime::multiplan_edit::edit;
use workspace_runtime::multiplan_questions::ask_question;
use workspace_runtime::space_programmes::{PlanReport, ProgrammeAuthor, SharedProgramme};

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
    store.seed_repository(repository).await.expect("repository record");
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
        .admit_multiplan_flow_execution(execution, snapshot.multiplan.revision, false, |_| Ok(()))
        .await
        .expect("claim")
}

async fn stop_build(fixture: &BuildFixture, execution: &FlowExecution) {
    let mut stopped = execution.clone();
    stopped.revision += 1;
    stopped.state = FlowExecutionState::Stopped;
    fixture
        .store
        .update_multiplan_flow_execution(stopped, execution.revision, MultiplanPrStatus::NotStarted)
        .await
        .expect("stop");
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
    stop_build(&fixture, &execution).await;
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
async fn a_building_pull_request_and_its_order_change_only_after_the_build() {
    let fixture = build_fixture().await;
    let execution = recorded_build(&fixture).await;
    let store = &fixture.store;
    let snapshot = store::load_multiplan(store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let mut revision = snapshot.multiplan.revision;
    let plan = MultiplanEdit::PlanPr {
        title: "Docs".to_owned(),
        repository_id: snapshot.prs[0].repository_id.clone(),
        branch: None,
    };
    let order = MultiplanEdit::Patch(MultiplanPatchOp::AddDependency {
        from_pr_key: SECOND_KEY.to_owned(),
        to_pr_key: "docs".to_owned(),
        kind: MultiplanDependencyKind::MergeFirst,
    });
    let rename = |pr: &str| MultiplanEdit::RenamePr { pr: pr.to_owned(), title: "New".to_owned() };
    for other in [plan, rename("docs")] {
        let edited = edit(store, MULTIPLAN_ID, vec![other], revision, 5).await.expect("edit");
        revision = edited.snapshot.multiplan.revision;
    }
    let question = MultiplanAskRequest {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: Some(SECOND_ID.to_owned()),
        prompt: "Which path?".to_owned(),
        options: vec!["Ship".to_owned(), "Wait".to_owned()],
        recommended_option_index: None,
        recommendation_note: None,
        required: false,
        expected_revision: revision,
    };
    let refusals = [
        edit(store, MULTIPLAN_ID, vec![order.clone()], revision, 6).await.map(drop),
        edit(store, MULTIPLAN_ID, vec![rename(SECOND_KEY)], revision, 6).await.map(drop),
        ask_question(store, question, 6).map(drop),
    ];
    for refusal in refusals {
        let Err(Error::Multiplan { reason: MultiplanRejection::PullRequestBuilding { pr_key } }) =
            refusal
        else {
            panic!("a building pull request was changed");
        };
        assert_eq!(pr_key, SECOND_KEY);
    }

    stop_build(&fixture, &execution).await;
    let stopped = store::load_multiplan(store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let ordered = edit(store, MULTIPLAN_ID, vec![order], stopped.multiplan.revision, 7)
        .await
        .expect("order after the build");
    let approval = approval_state(&ordered.snapshot, SECOND_ID).expect("approval");
    assert_eq!(approval, MultiplanApprovalState::Changed);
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
    stop_build(&fixture, &execution).await;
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
fn standings_name_the_blockers_even_inside_a_cycle() {
    let mut plan = snapshot(vec![
        pr("a", MultiplanPrStatus::NotStarted),
        pr("b", MultiplanPrStatus::NotStarted),
        pr("c", MultiplanPrStatus::Merged),
        pr("d", MultiplanPrStatus::InProgress),
    ]);
    plan.prs[0].ci = MultiplanCiStatus::Red;
    plan.dependencies = vec![
        edge("a", "b", MultiplanDependencyKind::MergeFirst),
        edge("b", "a", MultiplanDependencyKind::MergeFirst),
        edge("c", "b", MultiplanDependencyKind::MergeFirst),
    ];
    let found =
        standings(&analyse_multiplan(&plan, None).expect("analysis"), None).expect("standings");
    let of = |id: &str| found.iter().find(|held| held.pr_id == id).expect("standing");
    assert_eq!(found.len(), 4);
    assert_eq!(
        (of("a").state, of("b").state),
        (MultiplanStandingState::Failing, MultiplanStandingState::Blocked)
    );
    assert_eq!(
        (of("a").waits_on.as_slice(), of("b").waits_on.as_slice()),
        (["b".to_owned()].as_slice(), ["a".to_owned()].as_slice())
    );
    assert_eq!(
        (of("c").state, of("d").state),
        (MultiplanStandingState::Merged, MultiplanStandingState::Running)
    );
}

#[test]
fn a_reported_ready_pull_request_stands_ready_without_a_local_repository() {
    let mut plan = snapshot(vec![
        pr("theirs", MultiplanPrStatus::ReadyMerge),
        pr("ours", MultiplanPrStatus::ReadyMerge),
    ]);
    for pr in &mut plan.prs {
        pr.repository_state = MultiplanRepositoryState::NotOpenedLocally;
    }
    let author = ProgrammeAuthor { device_id: "device".to_owned(), label: None };
    let shared = SharedProgramme {
        snapshot: plan.clone(),
        authors: Vec::new(),
        plans: [("theirs".to_owned(), PlanReport { author, facts: None })].into(),
        cut: false,
    };
    let analysis = analyse_multiplan(&plan, None).expect("analysis");
    let states: Vec<_> = standings(&analysis, Some(&shared))
        .expect("standings")
        .into_iter()
        .map(|held| (held.pr_id, held.state))
        .collect();
    assert_eq!(states.len(), 2);
    assert!(states.contains(&("theirs".to_owned(), MultiplanStandingState::ReadyToMerge)));
    assert!(states.contains(&("ours".to_owned(), MultiplanStandingState::Unavailable)));
}

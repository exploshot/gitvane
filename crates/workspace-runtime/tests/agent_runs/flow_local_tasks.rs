use super::*;
use shared_errors::FlowRejection;
use shared_types::agent_runtime::{
    AgentRun, RunAttempt, RunFailure, RunGroupId, RunState, WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::CliSessionId;
use shared_types::flow::FlowExecution;
use shared_types::flow::FlowNode;
use shared_types::flow::FlowNodeRun;
use shared_types::flow::FlowNodeRunRole;
use shared_types::flow::FlowNodeType;
use workspace_runtime::flow_execution::FlowNodeResult;
use workspace_runtime::flow_execution::FlowNodeRunner;
use workspace_runtime::flow_execution::FlowProgress;

const FLOW_TEST_TITLE: &str = "Flow local task lifecycle";
const FLOW_TEST_BRIEF: &str = "Plan and review the local task";
const FLOW_TEST_TASK: &str = "Implement the local task";

const FLOW_TEST_PLAN_NODE: &str = "plan";

const FLOW_TEST_REVISION_INCREMENT: u64 = 1;

const CLEANUP_NOW_MS: i64 = 1;
const CLEANUP_LEASE_ID: &str = "cleanup-regression-lease";
const CLEANUP_OWNER: &str = "cleanup-regression-owner";
const CLEANUP_LEASE_FENCE: u64 = 1;
pub(super) const CLEANUP_SESSION: &str = "cleanup-regression-session";
pub(super) const CLEANUP_DIRTY_FILE: &str = "untracked-cleanup.txt";
const CLEANUP_DIRTY_CONTENT: &str = "preserve this work\n";
const CLEANUP_REVIEWER_TASK: &str = "cleanup-reviewer-task";
const CLEANUP_AUTHOR_TASK: &str = "cleanup-author-task";
const CLEANUP_REVIEWER_FLOW: &str = "cleanup-reviewer-resume-flow";
const CLEANUP_AUTHOR_FLOW: &str = "cleanup-author-failed-flow";
const CLEANUP_LOCAL_PR: &str = "cleanup-regression-pr";
const CLEANUP_FLOW_TITLE: &str = "Cleanup regression";
const CLEANUP_FLOW_BRIEF: &str = "Guard worktree release at cleanup";

struct LinkedPlannerRunner {
    run_id: AgentRunId,
    fail_plan: bool,
    fail_integration: bool,
}

impl FlowNodeRunner for LinkedPlannerRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            if node.kind == FlowNodeType::AgentsPlan {
                progress
                    .record_run(execution, self.run_id.to_hex(), FlowNodeRunRole::Planner)
                    .await?;
                if self.fail_plan {
                    return Err(Error::Flow { reason: FlowRejection::Package });
                }
                let mut result = FlowNodeResult::new("completed");
                result.plan = Some(vec![FLOW_TEST_TASK.to_owned()]);
                return Ok(result);
            }
            let outcome = match node.kind {
                FlowNodeType::AgentsReview => "accepted",
                FlowNodeType::DeliveryIntegrate => "passed",
                _ => "completed",
            };
            Ok(FlowNodeResult::new(outcome))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if self.fail_integration {
                return Err(Error::Flow { reason: FlowRejection::ExecutionUnavailable });
            }
            Ok(())
        })
    }
}

fn flow_package(fixture: &Fixture) -> FlowPackage {
    FlowPackage {
        repository_path: fixture.path.to_str().expect("repository path").to_owned(),
        title: FLOW_TEST_TITLE.to_owned(),
        brief: FLOW_TEST_BRIEF.to_owned(),
        target_branch: FLOW_TARGET_BRANCH.to_owned(),
        plan: None,
        multiplan_approval: None,
    }
}

async fn assert_missing_cleanup(
    live: &LiveFlowRunner,
    execution: &FlowExecution,
    missing: AgentRunId,
) {
    assert!(!execution.nodes.is_empty());
    assert!(matches!(
        live.cleanup_stopped(execution).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { run_id } })
            if run_id == missing.to_hex()
    ));
}

#[tokio::test]
async fn cleanup_accepts_only_durably_owned_run_registrations() {
    let fixture = fixture().await;
    let missing = AgentRunId::generate().expect("registered planner ID");
    let mut review = linked_review(&fixture, missing).await;
    let live =
        LiveFlowRunner::new(Arc::new(fixture.services.clone()), Arc::clone(&fixture.store), None);
    live.cleanup_stopped(&review).await.expect("registered planner has no worktree to clean");
    let unregistered = AgentRunId::generate().expect("unregistered planner ID");
    let mut unowned = review.clone();
    unowned
        .nodes
        .iter_mut()
        .find(|node| node.node_id == FLOW_TEST_PLAN_NODE)
        .expect("planner node")
        .runs = vec![FlowNodeRun::new(unregistered.to_hex(), FlowNodeRunRole::Planner)];
    assert_missing_cleanup(&live, &unowned, unregistered).await;
    let foreign = AgentRunId::generate().expect("foreign planner ID");
    let foreign_review = linked_review(&fixture, foreign).await;
    unowned.id = foreign_review.id;
    unowned
        .nodes
        .iter_mut()
        .find(|node| node.node_id == FLOW_TEST_PLAN_NODE)
        .expect("planner node")
        .runs = vec![FlowNodeRun::new(missing.to_hex(), FlowNodeRunRole::Planner)];
    assert_missing_cleanup(&live, &unowned, missing).await;
    let nonplanner = AgentRunId::generate().expect("nonplanner run ID");
    assert!(!review.definition.nodes.is_empty());
    let author_node = review
        .definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::AgentsRun)
        .expect("author definition")
        .id
        .clone();
    review
        .nodes
        .iter_mut()
        .find(|node| node.node_id == author_node)
        .expect("author node")
        .runs
        .push(FlowNodeRun::new(nonplanner.to_hex(), FlowNodeRunRole::Author));
    let revision = review.revision;
    review.revision += FLOW_TEST_REVISION_INCREMENT;
    let review = fixture.store.update_flow_execution(review, revision).await.expect("author link");
    live.cleanup_stopped(&review).await.expect("durably recorded author registration");
    let mut moved = review.clone();
    moved
        .nodes
        .iter_mut()
        .find(|node| node.node_id == FLOW_TEST_PLAN_NODE)
        .expect("planner node")
        .runs = vec![FlowNodeRun::new(nonplanner.to_hex(), FlowNodeRunRole::Planner)];
    assert_missing_cleanup(&live, &moved, nonplanner).await;
    assert_eq!(
        fixture.store.get_flow_execution(review.id.clone()).await.expect("stable flow"),
        review
    );
}

async fn linked_review(fixture: &Fixture, run_id: AgentRunId) -> FlowExecution {
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Arc::new(LinkedPlannerRunner { run_id, fail_plan: false, fail_integration: false }),
    );
    let review = service
        .start(workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(), 1, flow_package(fixture))
        .await
        .expect("linked review");
    assert_eq!(review.state, FlowExecutionState::WaitingReview);
    assert!(!review.nodes.is_empty());
    let planner = review.nodes.iter().find(|node| node.node_id == "plan").expect("planner node");
    assert!(!planner.run_ids().next().is_none());
    assert_eq!(planner.run_ids().cloned().collect::<Vec<_>>(), [run_id.to_hex()]);
    let owner = fixture
        .store
        .get_flow_execution_for_run(run_id.to_hex())
        .await
        .expect("run ownership lookup")
        .expect("persisted run owner");
    assert_eq!(owner.id, review.id);
    review
}

pub(super) struct ActiveWorktreeRun {
    pub(super) record: store::AgentRunRecord,
    pub(super) checkout: PathBuf,
}

pub(super) async fn apply_transition(
    store: &Arc<store::SqlStore>,
    current: &store::AgentRunRecord,
    transition: &agents::RunTransition,
) -> store::AgentRunRecord {
    let (next, step) = agents::apply_run_transition(current, transition, CLEANUP_NOW_MS)
        .expect("valid transition");
    store
        .transition_agent_run(current.run.run_id, current.run.revision, next.clone(), step)
        .await
        .expect("persisted transition");
    next
}

pub(super) async fn seed_queued_run(
    fixture: &Fixture,
    repository_path: &str,
    kind: RunKind,
    task_ref: &str,
) -> store::AgentRunRecord {
    seed_queued_run_with_input(fixture, repository_path, kind, task_ref, None).await
}

pub(super) async fn seed_queued_run_with_input(
    fixture: &Fixture,
    repository_path: &str,
    kind: RunKind,
    task_ref: &str,
    input: Option<AgentRunInput>,
) -> store::AgentRunRecord {
    let queued = queued_record(fixture, repository_path, kind, task_ref, input);
    fixture.store.insert_agent_run(queued.clone()).await.expect("queued run");
    queued
}

pub(super) fn queued_record(
    fixture: &Fixture,
    repository_path: &str,
    kind: RunKind,
    task_ref: &str,
    input: Option<AgentRunInput>,
) -> store::AgentRunRecord {
    let run_id = AgentRunId::generate().expect("run id");
    let admission = fixture.scope.admit(&fixture.path).expect("repository admission");
    let repository_id = admission.common().to_str().expect("utf8 common directory").to_owned();
    store::AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new(run_id.to_hex()).expect("run group"),
            repository_id,
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: CLEANUP_NOW_MS,
            updated_at_ms: CLEANUP_NOW_MS,
        },
        resume_session_id: None,
        source_worktree_path: Some(repository_path.to_owned()),
        task_ref: task_ref.to_owned(),
        input,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

pub(super) fn unheld_lease() -> agents::RunTransition {
    agents::RunTransition::Prepare {
        lease_id: CLEANUP_LEASE_ID.to_owned(),
        fence: agents::RepositoryLeaseFence::new(CLEANUP_LEASE_FENCE).expect("lease fence"),
        owner_instance_id: CLEANUP_OWNER.to_owned(),
    }
}

async fn admit_active_worktree_run(
    fixture: &Fixture,
    repository_path: &str,
    kind: RunKind,
    task_ref: &str,
) -> ActiveWorktreeRun {
    let queued = seed_queued_run(fixture, repository_path, kind, task_ref).await;
    seed_worktree(fixture, repository_path, &queued, &unheld_lease()).await
}

pub(super) async fn seed_worktree(
    fixture: &Fixture,
    repository_path: &str,
    queued: &store::AgentRunRecord,
    prepare: &agents::RunTransition,
) -> ActiveWorktreeRun {
    let run_id = queued.run.run_id;
    let preparing = apply_transition(&fixture.store, queued, prepare).await;
    let worktree_id = WorktreeId::generate().expect("worktree id");
    let identity = git_engine::create_agent_worktree(repository_path, run_id, worktree_id)
        .expect("real agent worktree");
    let checkout = identity.canonical_path.clone();
    let active = apply_transition(
        &fixture.store,
        &preparing,
        &agents::RunTransition::WorktreeCreated(identity),
    )
    .await;
    assert_eq!(active.run.disposition, WorktreeDisposition::Active);
    std::fs::write(checkout.join(CLEANUP_DIRTY_FILE), CLEANUP_DIRTY_CONTENT).expect("dirty file");
    ActiveWorktreeRun { record: active, checkout }
}

pub(super) async fn admit_cleanup_execution(
    fixture: &Fixture,
    repository_path: &str,
    flow_id: &str,
    node_id: &str,
    run_id: AgentRunId,
    role: FlowNodeRunRole,
    local_pull_request_id: Option<String>,
) -> FlowExecution {
    let mut definition = workspace_runtime::flows::built_in_definition();
    definition.id = flow_id.to_owned();
    fixture.store.create_flow(definition.clone()).await.expect("created flow");
    fixture
        .store
        .save_flow_version(definition.id.clone(), workspace_runtime::flows::validate)
        .await
        .expect("saved flow version");
    let package = FlowPackage {
        repository_path: repository_path.to_owned(),
        title: CLEANUP_FLOW_TITLE.to_owned(),
        brief: CLEANUP_FLOW_BRIEF.to_owned(),
        target_branch: FLOW_TARGET_BRANCH.to_owned(),
        plan: None,
        multiplan_approval: None,
    };
    let execution = workspace_runtime::flow_execution::start(
        flow_id.to_owned(),
        1,
        definition,
        package,
        CLEANUP_NOW_MS,
    )
    .expect("flow execution start");
    let mut execution = fixture
        .store
        .admit_flow_execution(execution, false, workspace_runtime::flows::validate)
        .await
        .expect("admitted execution");
    let prior_revision = execution.revision;
    execution.revision += 1;
    let node =
        execution.nodes.iter_mut().find(|node| node.node_id == node_id).expect("target node");
    let mut run = FlowNodeRun::new(run_id.to_hex(), role);
    run.local_pull_request_id = local_pull_request_id;
    node.runs.push(run);
    fixture.store.update_flow_execution(execution, prior_revision).await.expect("linked run")
}

#[tokio::test]
async fn cleanup_refuses_a_recorded_reviewer_resumed_after_review() {
    let fixture = fixture().await;
    let repository_path = fixture.path.to_str().expect("repository path").to_owned();
    let ActiveWorktreeRun { record: active, checkout } = admit_active_worktree_run(
        &fixture,
        &repository_path,
        RunKind::Reviewer,
        CLEANUP_REVIEWER_TASK,
    )
    .await;
    let running = apply_transition(
        &fixture.store,
        &active,
        &agents::RunTransition::Started(IsolationClass::MicroVm),
    )
    .await;
    let idle = apply_transition(
        &fixture.store,
        &running,
        &agents::RunTransition::Idle {
            session_id: CliSessionId::new(CLEANUP_SESSION.to_owned()).expect("session id"),
        },
    )
    .await;
    assert_eq!(idle.run.state, RunState::Idle);
    assert_eq!(idle.run.disposition, WorktreeDisposition::Active);
    let execution = admit_cleanup_execution(
        &fixture,
        &repository_path,
        CLEANUP_REVIEWER_FLOW,
        "review",
        idle.run.run_id,
        FlowNodeRunRole::Reviewer,
        None,
    )
    .await;
    let resumed =
        apply_transition(&fixture.store, &idle, &agents::RunTransition::ResumeQueued).await;
    assert_eq!(resumed.run.state, RunState::Queued);
    assert_eq!(resumed.run.disposition, WorktreeDisposition::Active);
    let live =
        LiveFlowRunner::new(Arc::new(fixture.services.clone()), Arc::clone(&fixture.store), None);
    let error = live.cleanup_stopped(&execution).await.expect_err("resumed reviewer refused");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::WorktreeChanged { run_id } }
            if run_id == resumed.run.run_id.to_hex()
    ));
    let retained = fixture.store.get_agent_run(resumed.run.run_id).await.expect("retained run");
    assert_eq!(retained.run.state, RunState::Queued);
    assert_eq!(retained.run.disposition, WorktreeDisposition::Active);
    assert!(checkout.exists());
    assert_eq!(
        std::fs::read_to_string(checkout.join(CLEANUP_DIRTY_FILE)).expect("dirty file present"),
        CLEANUP_DIRTY_CONTENT
    );
}

#[tokio::test]
async fn a_flow_is_refused_at_its_start_without_an_author_name() {
    let fixture = fixture().await;
    git2::Repository::open(&fixture.path)
        .expect("repository")
        .config()
        .expect("repository config")
        .set_str("user.name", "")
        .expect("blank author name");
    let execution = workspace_runtime::flow_execution::start(
        CLEANUP_REVIEWER_FLOW.to_owned(),
        1,
        workspace_runtime::flows::built_in_definition(),
        FlowPackage {
            repository_path: fixture.path.to_str().expect("repository path").to_owned(),
            title: CLEANUP_FLOW_TITLE.to_owned(),
            brief: CLEANUP_FLOW_BRIEF.to_owned(),
            target_branch: FLOW_TARGET_BRANCH.to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        CLEANUP_NOW_MS,
    )
    .expect("flow execution start");
    let live =
        LiveFlowRunner::new(Arc::new(fixture.services.clone()), Arc::clone(&fixture.store), None);
    let refusal = live.admit_agents(&execution).expect_err("missing identity refused");
    assert!(matches!(&refusal, Error::Commit { detail, .. } if detail.contains("user.name")));
}

#[tokio::test]
async fn cleanup_removes_an_idle_reviewer_checkout_once_it_is_unchanged() {
    let fixture = fixture().await;
    let repository_path = fixture.path.to_str().expect("repository path").to_owned();
    let ActiveWorktreeRun { record: active, checkout } = admit_active_worktree_run(
        &fixture,
        &repository_path,
        RunKind::Reviewer,
        CLEANUP_REVIEWER_TASK,
    )
    .await;
    let running = apply_transition(
        &fixture.store,
        &active,
        &agents::RunTransition::Started(IsolationClass::MicroVm),
    )
    .await;
    let idle = apply_transition(
        &fixture.store,
        &running,
        &agents::RunTransition::Idle {
            session_id: CliSessionId::new(CLEANUP_SESSION.to_owned()).expect("session id"),
        },
    )
    .await;
    let execution = admit_cleanup_execution(
        &fixture,
        &repository_path,
        CLEANUP_REVIEWER_FLOW,
        "review",
        idle.run.run_id,
        FlowNodeRunRole::Reviewer,
        None,
    )
    .await;
    let live =
        LiveFlowRunner::new(Arc::new(fixture.services.clone()), Arc::clone(&fixture.store), None);
    let error = live.cleanup_stopped(&execution).await.expect_err("changed checkout stays");
    assert!(matches!(error, Error::WorktreeRemoveDirty { .. }));
    assert!(checkout.join(CLEANUP_DIRTY_FILE).exists());

    std::fs::remove_file(checkout.join(CLEANUP_DIRTY_FILE)).expect("undo the change");
    live.cleanup_stopped(&execution).await.expect("unchanged checkout is removed");
    let removed = fixture.store.get_agent_run(idle.run.run_id).await.expect("reviewer run");
    assert_eq!(removed.run.state, RunState::Cancelled);
    assert_eq!(removed.run.disposition, WorktreeDisposition::Removed);
    assert!(!checkout.exists());
}

#[tokio::test]
async fn cleanup_refuses_a_failed_author_with_an_unreleased_worktree() {
    let fixture = fixture().await;
    let repository_path = fixture.path.to_str().expect("repository path").to_owned();
    let ActiveWorktreeRun { record: active, checkout } =
        admit_active_worktree_run(&fixture, &repository_path, RunKind::Author, CLEANUP_AUTHOR_TASK)
            .await;
    let execution = admit_cleanup_execution(
        &fixture,
        &repository_path,
        CLEANUP_AUTHOR_FLOW,
        "implement",
        active.run.run_id,
        FlowNodeRunRole::Author,
        Some(CLEANUP_LOCAL_PR.to_owned()),
    )
    .await;
    let failed = apply_transition(
        &fixture.store,
        &active,
        &agents::RunTransition::Failed(RunFailure::RunnerLost),
    )
    .await;
    assert_eq!(failed.run.state, RunState::Failed);
    assert_eq!(failed.run.disposition, WorktreeDisposition::Active);
    let live =
        LiveFlowRunner::new(Arc::new(fixture.services.clone()), Arc::clone(&fixture.store), None);
    let error = live.cleanup_stopped(&execution).await.expect_err("failed author refused");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::WorktreeChanged { run_id } }
            if run_id == failed.run.run_id.to_hex()
    ));
    let retained = fixture.store.get_agent_run(failed.run.run_id).await.expect("retained run");
    assert_eq!(retained.run.state, RunState::Failed);
    assert_eq!(retained.run.disposition, WorktreeDisposition::Active);
    assert!(checkout.exists());
    assert_eq!(
        std::fs::read_to_string(checkout.join(CLEANUP_DIRTY_FILE)).expect("dirty file present"),
        CLEANUP_DIRTY_CONTENT
    );
}

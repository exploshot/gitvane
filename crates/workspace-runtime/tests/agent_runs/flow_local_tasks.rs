use super::*;
use shared_errors::FlowRejection;
use shared_types::flow::{FlowExecution, FlowNode, FlowNodeRun, FlowNodeRunRole, FlowNodeType};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};

const FLOW_TEST_TITLE: &str = "Flow local task lifecycle";
const FLOW_TEST_BRIEF: &str = "Plan and review the local task";
const FLOW_TEST_TASK: &str = "Implement the local task";
const FLOW_TEST_SESSION: &str = "01234567-89ab-cdef-0123-456789abcdef";
const FLOW_TEST_PAGE_LIMIT: u32 = 32;
const FLOW_TEST_PLAN_NODE: &str = "plan";
const FLOW_TEST_PLANNER_ATTEMPTS: usize = 2;
const FLOW_TEST_SURVIVING_RUNS: usize = 2;
const FLOW_TEST_REVISION_INCREMENT: u64 = 1;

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

struct SettlingPlannerRunner {
    planner: LinkedPlannerRunner,
    live: LiveFlowRunner,
}

impl FlowNodeRunner for SettlingPlannerRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<FlowNodeResult>> + Send + 'a>> {
        if node.kind == FlowNodeType::DeliveryCleanup {
            return self.live.execute(node, execution, progress);
        }
        self.planner.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.planner.integrate(execution, progress)
    }

    fn settle_local_tasks<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.live.settle_local_tasks(execution)
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.live.cleanup_stopped(execution)
    }
}

struct PendingPlannerRunner {
    run_id: AgentRunId,
    registered: Arc<Notify>,
    live: LiveFlowRunner,
}

impl FlowNodeRunner for PendingPlannerRunner {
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
                self.registered.notify_one();
                progress.cancelled().await;
                return Err(Error::Flow { reason: FlowRejection::ExecutionChanged });
            }
            Ok(FlowNodeResult::new("completed"))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn settle_local_tasks<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.live.settle_local_tasks(execution)
    }

    fn cleanup_stopped<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<()>> + Send + 'a>> {
        self.live.cleanup_stopped(execution)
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

async fn seed_run(fixture: &Fixture, requested: AgentRunRequest, paused: bool) -> AgentRun {
    let isolation = requested.required_isolation;
    let queued = fixture.services.admit_queued_for_test(requested).await.expect("admit task");
    let identity = create_agent_worktree(
        fixture.path.to_str().expect("repository path"),
        queued.run_id,
        WorktreeId::generate().expect("worktree ID"),
    )
    .expect("real agent worktree");
    let transitions = [
        RunTransition::Prepare {
            lease_id: LEASE_ID.to_owned(),
            fence: RepositoryLeaseFence::new(FIRST_FENCE).expect("fence"),
            owner_instance_id: OWNER.to_owned(),
        },
        RunTransition::WorktreeCreated(identity),
        RunTransition::Started(isolation),
    ];
    let mut current = fixture.store.get_agent_run(queued.run_id).await.expect("queued row");
    for transition in transitions {
        let (next, step) = apply_run_transition(&current, &transition, current.run.updated_at_ms)
            .expect("run transition");
        fixture
            .store
            .transition_agent_run(queued.run_id, current.run.revision, next.clone(), step)
            .await
            .expect("persist run transition");
        current = next;
    }
    let final_transitions = if paused {
        vec![RunTransition::PauseRequested, RunTransition::Paused]
    } else {
        vec![RunTransition::Idle {
            session_id: CliSessionId::new(FLOW_TEST_SESSION.to_owned()).expect("session ID"),
        }]
    };
    for transition in final_transitions {
        let (next, step) = apply_run_transition(&current, &transition, current.run.updated_at_ms)
            .expect("terminal setup transition");
        fixture
            .store
            .transition_agent_run(queued.run_id, current.run.revision, next.clone(), step)
            .await
            .expect("persist terminal setup transition");
        current = next;
    }
    assert!(Path::new(current.run.worktree_path.as_deref().expect("worktree path")).exists());
    current.run
}

async fn seed_idle(fixture: &Fixture) -> AgentRun {
    seed_run(fixture, request(&fixture.path), false).await
}

fn planner_ids(execution: &FlowExecution) -> Vec<String> {
    assert!(!execution.nodes.is_empty());
    let planner = execution
        .nodes
        .iter()
        .find(|node| node.node_id == FLOW_TEST_PLAN_NODE)
        .expect("planner node");
    assert!(!planner.run_ids().next().is_none());
    planner.run_ids().cloned().collect()
}

async fn interrupted_planner(fixture: &Fixture) -> (FlowExecution, AgentRunId) {
    let run_id = AgentRunId::generate().expect("unsubmitted planner ID");
    let registered = Arc::new(Notify::new());
    let service = Arc::new(FlowService::new(
        Arc::clone(&fixture.store),
        Arc::new(PendingPlannerRunner {
            run_id,
            registered: Arc::clone(&registered),
            live: LiveFlowRunner::new(
                Arc::new(fixture.services.clone()),
                Arc::clone(&fixture.store),
                None,
            ),
        }),
    ));
    let starting = {
        let service = Arc::clone(&service);
        let package = flow_package(fixture);
        tokio::spawn(async move {
            service
                .start(
                    workspace_runtime::flows::BUILTIN_FLOW_ID.to_owned(),
                    workspace_runtime::flows::BUILTIN_FLOW_VERSION,
                    package,
                )
                .await
        })
    };
    tokio::time::timeout(TEST_OPERATION_DEADLINE, registered.notified())
        .await
        .expect("planner registration deadline");
    let running = fixture
        .store
        .get_flow_execution_for_run(run_id.to_hex())
        .await
        .expect("registered planner lookup")
        .expect("registered planner owner");
    assert_eq!(running.state, FlowExecutionState::Running);
    assert_eq!(planner_ids(&running), [run_id.to_hex()]);
    starting.abort();
    assert!(
        tokio::time::timeout(TEST_OPERATION_DEADLINE, starting)
            .await
            .expect("crashed driver deadline")
            .expect_err("driver aborted before submission")
            .is_cancelled()
    );
    drop(service);
    let restarted = FlowService::new(
        Arc::clone(&fixture.store),
        Arc::new(LiveFlowRunner::new(
            Arc::new(fixture.services.clone()),
            Arc::clone(&fixture.store),
            None,
        )),
    );
    let interrupted = restarted.get(running.id).await.expect("reconcile crashed flow");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    assert_eq!(planner_ids(&interrupted), [run_id.to_hex()]);
    assert_eq!(restarted.get(interrupted.id.clone()).await.expect("reconcile again"), interrupted);
    assert!(matches!(
        fixture.store.get_agent_run(run_id).await,
        Err(Error::AgentRun { reason: AgentRunError::NotFound { run_id: missing } })
            if missing == run_id.to_hex()
    ));
    (interrupted, run_id)
}

async fn resume_planner(
    fixture: &Fixture,
    interrupted: FlowExecution,
    missing: AgentRunId,
    idle: AgentRun,
) -> (FlowService, FlowExecution, AgentRun) {
    let service = FlowService::new(
        Arc::clone(&fixture.store),
        Arc::new(SettlingPlannerRunner {
            planner: LinkedPlannerRunner {
                run_id: idle.run_id,
                fail_plan: false,
                fail_integration: false,
            },
            live: LiveFlowRunner::new(
                Arc::new(fixture.services.clone()),
                Arc::clone(&fixture.store),
                None,
            ),
        }),
    );
    let review = service
        .resume(interrupted.id, interrupted.revision)
        .await
        .expect("resume interrupted planner");
    assert_eq!(review.state, FlowExecutionState::WaitingReview);
    let registered = planner_ids(&review);
    assert!(registered.len() >= FLOW_TEST_PLANNER_ATTEMPTS);
    assert_eq!(registered, [missing.to_hex(), idle.run_id.to_hex()]);
    assert_eq!(fixture.services.get(idle.run_id).await.expect("resumed planner"), idle);
    (service, review, idle)
}

async fn delivery_fixture() -> Fixture {
    let source = idle_author_flow(true).await;
    Fixture {
        _scratch: source._scratch,
        path: PathBuf::from(source.repository_path),
        scope: source._scope,
        services: source.services.as_ref().clone(),
        scheduler: source._scheduler,
        store: source.store,
    }
}

async fn submit_idle_planner(fixture: &Fixture) -> AgentRun {
    let mut submitted = request(&fixture.path);
    submitted.required_isolation = IsolationClass::MicroVm;
    submitted.input = submitted
        .input
        .with_provider_model(ModelField::new(API_MODEL_ID.to_owned()).expect("planner model"));
    let started = fixture.services.submit(submitted).await.expect("submit planner");
    wait_for_state(&fixture.services, started.run_id, RunState::Idle).await
}

#[tokio::test]
async fn crashed_planner_registration_resumes_through_delivery_cleanup() {
    let fixture = delivery_fixture().await;
    let unrelated = submit_idle_planner(&fixture).await;
    let (interrupted, missing) = interrupted_planner(&fixture).await;
    let idle = submit_idle_planner(&fixture).await;
    let (service, review, idle) = resume_planner(&fixture, interrupted, missing, idle).await;
    let delivery = service.approve(review.id, review.revision).await.expect("delivery checkpoint");
    assert_eq!(delivery.state, FlowExecutionState::WaitingDelivery);
    let completed = service.approve(delivery.id, delivery.revision).await.expect("deliver flow");
    assert_eq!(completed.state, FlowExecutionState::Completed);
    let registered = planner_ids(&completed);
    assert!(registered.len() >= FLOW_TEST_PLANNER_ATTEMPTS);
    assert_eq!(registered, [missing.to_hex(), idle.run_id.to_hex()]);
    let cleaned = fixture.store.get_agent_run(idle.run_id).await.expect("cleaned planner");
    assert_eq!(cleaned.run.state, RunState::Cancelled);
    assert_eq!(cleaned.run.disposition, WorktreeDisposition::Removed);
    assert!(!Path::new(idle.worktree_path.as_deref().expect("planner worktree")).exists());
    let live =
        LiveFlowRunner::new(Arc::new(fixture.services.clone()), Arc::clone(&fixture.store), None);
    live.cleanup_stopped(&completed).await.expect("repeat cleanup");
    let report = fixture.services.reconcile().await.expect("reconcile after delivery");
    assert!(report.examined > 0);
    assert_eq!(fixture.store.get_agent_run(idle.run_id).await.expect("stable planner"), cleaned);
    let page = fixture
        .services
        .list(
            fixture.path.to_str().expect("repository path").to_owned(),
            None,
            FLOW_TEST_PAGE_LIMIT,
        )
        .await
        .expect("runs after delivery");
    assert!(page.rows().len() >= FLOW_TEST_SURVIVING_RUNS);
    assert_eq!(fixture.services.get(unrelated.run_id).await.expect("unrelated run"), unrelated);
    assert_eq!(service.get(completed.id.clone()).await.expect("completed flow"), completed);
    eprintln!(
        "flow={} unsubmitted={} resumed={} unrelated={} before=Interrupted after=Completed child=Cancelled disposition=Removed",
        completed.id, missing, idle.run_id, unrelated.run_id
    );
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

async fn store_flow_state(fixture: &Fixture, mut flow: FlowExecution, state: FlowExecutionState) {
    let revision = flow.revision;
    flow.revision += 1;
    flow.state = state;
    fixture.store.update_flow_execution(flow, revision).await.expect("persist flow state");
}

fn assert_retired(before: &AgentRun, after: &AgentRun) {
    assert_eq!(before.state, RunState::Idle);
    assert_eq!(after.run_id, before.run_id);
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.state, RunState::Failed);
    assert_eq!(after.failure, Some(RunFailure::ParentFlowEnded));
    assert_eq!(after.disposition, WorktreeDisposition::RetainedUnknown);
    assert_eq!(after.worktree_path, before.worktree_path);
    assert!(Path::new(after.worktree_path.as_deref().expect("retained worktree")).exists());
}

#[tokio::test]
async fn stopping_live_linked_idle_task_preserves_work_and_records_parent_failure() {
    let fixture = fixture().await;
    let idle = seed_idle(&fixture).await;
    let review = linked_review(&fixture, idle.run_id).await;
    let runner = SettlingPlannerRunner {
        planner: LinkedPlannerRunner {
            run_id: idle.run_id,
            fail_plan: false,
            fail_integration: false,
        },
        live: LiveFlowRunner::new(
            Arc::new(fixture.services.clone()),
            Arc::clone(&fixture.store),
            None,
        ),
    };
    let service = FlowService::new(Arc::clone(&fixture.store), Arc::new(runner));
    let stopped = service.stop(review.id, review.revision).await.expect("stop linked idle task");
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    let retired = fixture.store.get_agent_run(idle.run_id).await.expect("retired task").run;
    assert_retired(&idle, &retired);
}

#[tokio::test]
async fn restart_reconciliation_retires_linked_idle_without_prior_read() {
    let fixture = fixture().await;
    let idle = seed_idle(&fixture).await;
    let review = linked_review(&fixture, idle.run_id).await;
    store_flow_state(&fixture, review.clone(), FlowExecutionState::Rejected).await;
    let restarted = RunServices::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        fixture.scheduler.clone(),
        Arc::new(
            LeaseService::new(AGENT_WORKERS, Arc::new(SystemLeaseClock))
                .expect("restart lease service"),
        ),
        DEFAULT_RUN_CAPACITY,
        launch_without_explicit_profile(),
    )
    .expect("restarted services")
    .with_history_root(fixture._scratch.path().to_path_buf());
    let report = restarted.reconcile().await.expect("restart reconciliation");
    assert!(report.examined >= 1);
    let retired = fixture.store.get_agent_run(idle.run_id).await.expect("settled row").run;
    assert_retired(&idle, &retired);
    let revision = retired.revision;
    restarted.reconcile().await.expect("repeated reconciliation");
    assert_eq!(
        fixture.store.get_agent_run(idle.run_id).await.expect("stable row").run.revision,
        revision
    );
    eprintln!("flow={} run={} before=Idle after={:?}", review.id, idle.run_id, retired.state);
}

#[tokio::test]
async fn live_parent_and_unrelated_idle_task_remain_unchanged() {
    let fixture = fixture().await;
    let linked = seed_idle(&fixture).await;
    let unrelated = seed_idle(&fixture).await;
    let review = linked_review(&fixture, linked.run_id).await;
    let path = fixture.path.to_str().expect("repository path").to_owned();
    let page = fixture.services.list(path, None, FLOW_TEST_PAGE_LIMIT).await.expect("list tasks");
    assert!(page.rows().len() >= 2);
    assert_eq!(fixture.services.get(linked.run_id).await.expect("linked run"), linked);
    assert_eq!(fixture.services.get(unrelated.run_id).await.expect("unrelated run"), unrelated);
    store_flow_state(&fixture, review.clone(), FlowExecutionState::Stopped).await;
    let settled = fixture.services.get(linked.run_id).await.expect("settled linked run");
    assert_retired(&linked, &settled);
    assert_eq!(fixture.services.get(unrelated.run_id).await.expect("unrelated run"), unrelated);
    eprintln!("flow={} linked={} unrelated={}", review.id, linked.run_id, unrelated.run_id);
}

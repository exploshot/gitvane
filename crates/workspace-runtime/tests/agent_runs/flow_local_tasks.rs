use super::*;
use shared_errors::FlowRejection;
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

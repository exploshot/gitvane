use super::{
    API_MODEL_ID, IDLE_AUTHOR_CONTENT, IDLE_AUTHOR_FILE, IDLE_FLOW_TARGET, IdleAuthorFlow,
    TEST_OPERATION_DEADLINE, author_request, idle_author_flow, request, wait_for_state,
};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunKind, RunState, WorktreeDisposition,
};
use shared_types::agent_tooling::ModelField;
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNode, FlowNodeRun, FlowNodeRunRole, FlowNodeState,
    FlowNodeType,
};
use shared_types::{
    LocalCheckResult, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
    LocalPullRequestId, LocalRepositoryIdentity,
};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_service::FlowService;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const PLAN_NODE: &str = "plan";
const REVIEW_NODE: &str = "review";
const IMPLEMENT_NODE: &str = "implement";
const CLEANUP_NODE: &str = "cleanup";
const CHECK_NAME: &str = "NGG-2165 cleanup regression";
const PASSED: &str = "passed";
const GREEN: &str = "Green";
const CHECK_STARTED: i64 = 1;
const CHECK_FINISHED: i64 = 2;
const REVISION_INCREMENT: u64 = 1;
const RUN_POPULATION: usize = 3;
const NODE_POPULATION_FLOOR: usize = 9;
const EVENT_POPULATION_FLOOR: usize = 18;
const AUTHOR_POPULATION_FLOOR: usize = 1;
const DISPLACED_CHECKOUT: &str = "displaced-checkout";
const DIRTY_FILE: &str = "untracked-cleanup.txt";
const DIRTY_CONTENT: &str = "preserve this work\n";

struct CheckedDeliveryRunner {
    live: Arc<LiveFlowRunner>,
}

impl FlowNodeRunner for CheckedDeliveryRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        if node.kind == FlowNodeType::DeliveryIntegrate {
            return Box::pin(async {
                let mut result = FlowNodeResult::new(PASSED);
                result.gate_result = Some(GREEN.to_owned());
                Ok(result)
            });
        }
        self.live.execute(node, execution, progress)
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.live.integrate(execution, progress)
    }
}

struct CleanupFlow {
    source: IdleAuthorFlow,
    live: Arc<LiveFlowRunner>,
    service: FlowService,
}

async fn runs(flow: &CleanupFlow) -> TestResult<Vec<AgentRun>> {
    let page = flow
        .source
        .services
        .list(flow.source.repository_path.clone(), None, store::AGENT_RUN_PAGE_LIMIT)
        .await?;
    assert!(page.rows().len() >= RUN_POPULATION);
    Ok(page.rows().to_vec())
}

async fn prepare_delivery() -> TestResult<CleanupFlow> {
    let mut source = idle_author_flow(true).await;
    assert_eq!(source.execution.state, FlowExecutionState::WaitingReview);
    assert!(source.execution.nodes.len() >= NODE_POPULATION_FLOOR);
    for (node_id, kind, role) in [
        (PLAN_NODE, RunKind::LocalTask, FlowNodeRunRole::Planner),
        (REVIEW_NODE, RunKind::Reviewer, FlowNodeRunRole::Reviewer),
    ] {
        let mut submitted = request(Path::new(&source.repository_path));
        submitted.kind = kind;
        submitted.required_isolation = IsolationClass::MicroVm;
        submitted.input =
            submitted.input.with_provider_model(ModelField::new(API_MODEL_ID.to_owned())?);
        let started = source.services.submit(submitted).await?;
        let idle = wait_for_state(&source.services, started.run_id, RunState::Idle).await;
        assert_eq!(idle.disposition, WorktreeDisposition::Active);
        source
            .execution
            .nodes
            .iter_mut()
            .find(|node| node.node_id == node_id)
            .ok_or("flow node missing")?
            .runs
            .push(FlowNodeRun::new(idle.run_id.to_hex(), role));
    }
    let prior_revision = source.execution.revision;
    source.execution.revision += REVISION_INCREMENT;
    source.execution = source.store.update_flow_execution(source.execution, prior_revision).await?;
    let authors = source
        .execution
        .nodes
        .iter()
        .find(|node| node.node_id == IMPLEMENT_NODE)
        .ok_or("author node missing")?;
    assert!(authors.local_pull_request_ids().count() >= AUTHOR_POPULATION_FLOOR);
    assert!(authors.run_ids().count() >= AUTHOR_POPULATION_FLOOR);
    let common = git_engine::repository_identity(&source.repository_path)?;
    for id in authors.local_pull_request_ids() {
        let id = git_engine::LocalPullRequestId::parse(id)?;
        let git_engine::OpenLocalPullRequestOutcome::Found(pull_request) =
            git_engine::open_local_pull_request(&source.repository_path, &id)?
        else {
            return Err("published pull request missing".into());
        };
        source
            .store
            .record_local_check_run(
                LocalRepositoryIdentity::new(common.to_str().ok_or("common path is not UTF-8")?),
                LocalPullRequestId::new(id.as_str()),
                LocalCheckRun {
                    head_oid: LocalCommitOid::new(pull_request.head_oid),
                    started_at: CHECK_STARTED,
                    finished_at: CHECK_FINISHED,
                    checks: vec![LocalCheckResult {
                        name: CHECK_NAME.to_owned(),
                        status: LocalCheckStatus::Passed,
                        output_excerpt: String::new(),
                    }],
                    verdict: LocalCheckVerdict::Green,
                },
            )
            .await?;
    }
    let live = Arc::new(LiveFlowRunner::new(
        Arc::clone(&source.services),
        Arc::clone(&source.store),
        None,
    ));
    let service = FlowService::new(
        Arc::clone(&source.store),
        Arc::new(CheckedDeliveryRunner { live: Arc::clone(&live) }),
    );
    source.execution =
        service.approve(source.execution.id.clone(), source.execution.revision).await?;
    assert_eq!(source.execution.state, FlowExecutionState::WaitingDelivery);
    let flow = CleanupFlow { source, live, service };
    let before = runs(&flow).await?;
    assert_eq!(before.len(), RUN_POPULATION);
    for run in &before {
        if run.kind == RunKind::Author {
            assert_eq!(run.state, RunState::Cancelled);
            assert_eq!(run.disposition, WorktreeDisposition::Removed);
            assert!(
                !Path::new(run.worktree_path.as_deref().ok_or("author checkout missing")?).exists()
            );
        } else {
            assert_eq!(run.state, RunState::Idle);
            assert_eq!(run.disposition, WorktreeDisposition::Active);
            assert!(
                Path::new(run.worktree_path.as_deref().ok_or("idle checkout missing")?).exists()
            );
        }
    }
    Ok(flow)
}

async fn deliver(flow: &CleanupFlow) -> TestResult<FlowExecution> {
    Ok(flow
        .service
        .approve(flow.source.execution.id.clone(), flow.source.execution.revision)
        .await?)
}

fn delivered_commit(flow: &CleanupFlow) -> TestResult<git2::Oid> {
    let repository = git2::Repository::open(&flow.source.repository_path)?;
    let oid = repository.refname_to_id(IDLE_FLOW_TARGET)?;
    let commit = repository.find_commit(oid)?;
    let tree = commit.tree()?;
    let file = tree.get_name(IDLE_AUTHOR_FILE).ok_or("delivered file missing")?;
    assert_eq!(repository.find_blob(file.id())?.content(), IDLE_AUTHOR_CONTENT.as_bytes());
    Ok(oid)
}

#[tokio::test]
async fn delivery_cleanup_releases_idle_runs_completes_and_is_idempotent() -> TestResult {
    tokio::time::timeout(TEST_OPERATION_DEADLINE, async {
        let flow = prepare_delivery().await?;
        let completed = deliver(&flow).await?;
        assert_eq!(completed.state, FlowExecutionState::Completed);
        assert!(completed.nodes.len() >= NODE_POPULATION_FLOOR);
        assert_eq!(
            completed
                .nodes
                .iter()
                .find(|node| node.node_id == CLEANUP_NODE)
                .ok_or("cleanup node missing")?
                .state,
            FlowNodeState::Completed
        );
        assert!(completed.events.len() >= EVENT_POPULATION_FLOOR);
        assert!(completed.events.iter().all(|event| event.state != FlowNodeState::Failed));
        assert_eq!(flow.source.store.get_flow_execution(completed.id.clone()).await?, completed);
        let merged = delivered_commit(&flow)?;
        let cleaned = runs(&flow).await?;
        for run in &cleaned {
            assert_eq!(run.state, RunState::Cancelled);
            assert_eq!(run.disposition, WorktreeDisposition::Removed);
            assert!(
                !Path::new(run.worktree_path.as_deref().ok_or("checkout path missing")?).exists()
            );
        }
        flow.live.cleanup_stopped(&completed).await?;
        assert_eq!(runs(&flow).await?, cleaned);
        assert_eq!(delivered_commit(&flow)?, merged);
        Ok(())
    })
    .await?
}

async fn refused_delivery(missing: bool) -> TestResult {
    let flow = prepare_delivery().await?;
    let before = runs(&flow).await?;
    let planner =
        before.iter().find(|run| run.kind == RunKind::LocalTask).ok_or("planner missing")?;
    let checkout = Path::new(planner.worktree_path.as_deref().ok_or("planner checkout missing")?);
    let displaced = flow.source._scratch.path().join(DISPLACED_CHECKOUT);
    if missing {
        std::fs::rename(checkout, &displaced)?;
    } else {
        std::fs::write(checkout.join(DIRTY_FILE), DIRTY_CONTENT)?;
    }
    let failed = deliver(&flow).await?;
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    assert_eq!(failed.current_node_id, CLEANUP_NODE);
    assert!(failed.events.len() >= EVENT_POPULATION_FLOOR);
    let event = failed.events.last().ok_or("cleanup failure missing")?;
    assert_eq!(event.state, FlowNodeState::Failed);
    let expected = Error::AgentRun {
        reason: AgentRunError::WorktreeChanged { run_id: planner.run_id.to_hex() },
    };
    assert_eq!(event.outcome.as_deref(), Some(expected.to_string().as_str()));
    let error =
        flow.live.cleanup_stopped(&failed).await.err().ok_or("unreleased worktree accepted")?;
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::WorktreeChanged { run_id } }
            if run_id == planner.run_id.to_hex()
    ));
    let retained = flow.source.store.get_agent_run(planner.run_id).await?;
    assert_eq!(
        retained.run.disposition,
        if missing {
            WorktreeDisposition::RetainedUnknown
        } else {
            WorktreeDisposition::RetainedDirty
        }
    );
    assert_eq!(flow.source.store.get_flow_execution(failed.id.clone()).await?, failed);
    delivered_commit(&flow)?;
    if missing {
        assert!(displaced.is_dir());
        assert!(!checkout.exists());
    } else {
        assert_eq!(std::fs::read_to_string(checkout.join(DIRTY_FILE))?, DIRTY_CONTENT);
    }
    Ok(())
}

#[tokio::test]
async fn delivery_cleanup_preserves_dirty_worktree_and_refuses_completion() -> TestResult {
    tokio::time::timeout(TEST_OPERATION_DEADLINE, refused_delivery(false)).await?
}

#[tokio::test]
async fn cleanup_names_missing_run_instead_of_assuming_release() -> TestResult {
    tokio::time::timeout(TEST_OPERATION_DEADLINE, async {
        let mut source = idle_author_flow(true).await;
        let missing = AgentRunId::generate()?;
        assert!(source.execution.nodes.len() >= NODE_POPULATION_FLOOR);
        source
            .execution
            .nodes
            .iter_mut()
            .find(|node| node.node_id == PLAN_NODE)
            .ok_or("plan node missing")?
            .runs
            .push(FlowNodeRun::new(missing.to_hex(), FlowNodeRunRole::Planner));
        let live =
            LiveFlowRunner::new(Arc::clone(&source.services), Arc::clone(&source.store), None);
        let error =
            live.cleanup_stopped(&source.execution).await.err().ok_or("missing run accepted")?;
        assert!(matches!(
            error,
            Error::AgentRun { reason: AgentRunError::NotFound { run_id } }
                if run_id == missing.to_hex()
        ));
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn cleanup_refuses_a_recorded_reviewer_resumed_after_review() -> TestResult {
    tokio::time::timeout(TEST_OPERATION_DEADLINE, async {
        let flow = prepare_delivery().await?;
        let before = runs(&flow).await?;
        let reviewer =
            before.iter().find(|run| run.kind == RunKind::Reviewer).ok_or("reviewer missing")?;
        let current = flow.source.store.get_agent_run(reviewer.run_id).await?;
        let (queued, step) = agents::apply_run_transition(
            &current,
            &agents::RunTransition::ResumeQueued,
            current.run.updated_at_ms,
        )?;
        flow.source
            .store
            .transition_agent_run(reviewer.run_id, reviewer.revision, queued, step)
            .await?;
        let error = flow
            .live
            .cleanup_stopped(&flow.source.execution)
            .await
            .err()
            .ok_or("resumed reviewer skipped")?;
        assert!(matches!(error, Error::AgentRun {
            reason: AgentRunError::WorktreeChanged { run_id }
        } if run_id == reviewer.run_id.to_hex()));
        let retained = flow.source.store.get_agent_run(reviewer.run_id).await?;
        assert_eq!(retained.run.state, RunState::Queued);
        assert_eq!(retained.run.disposition, WorktreeDisposition::Active);
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn cleanup_refuses_a_failed_author_with_an_unreleased_worktree() -> TestResult {
    tokio::time::timeout(TEST_OPERATION_DEADLINE, async {
        let mut source = idle_author_flow(true).await;
        let authors = source
            .execution
            .nodes
            .iter_mut()
            .find(|node| node.node_id == IMPLEMENT_NODE)
            .ok_or("author node missing")?;
        assert_eq!(authors.runs.len(), 1);
        let author = source
            .store
            .get_agent_run(AgentRunId::try_from(authors.runs[0].run_id.clone())?)
            .await?;
        assert_eq!(author.run.state, RunState::Cancelled);
        assert_eq!(author.run.disposition, WorktreeDisposition::Removed);
        assert!(authors.runs[0].local_pull_request_id.is_some());
        let mut submitted = author_request(Path::new(&source.repository_path));
        submitted.input =
            submitted.input.with_provider_model(ModelField::new(API_MODEL_ID.to_owned())?);
        let started = source.services.submit(submitted).await?;
        let idle = wait_for_state(&source.services, started.run_id, RunState::Idle).await;
        assert_eq!(idle.disposition, WorktreeDisposition::Active);
        authors.runs[0].run_id = idle.run_id.to_hex();
        let author = source.store.get_agent_run(idle.run_id).await?;
        let (failed, step) = agents::apply_run_transition(
            &author,
            &agents::RunTransition::Failed(shared_types::agent_runtime::RunFailure::RunnerLost),
            author.run.updated_at_ms,
        )?;
        source
            .store
            .transition_agent_run(author.run.run_id, author.run.revision, failed, step)
            .await?;
        let live =
            LiveFlowRunner::new(Arc::clone(&source.services), Arc::clone(&source.store), None);
        let error =
            live.cleanup_stopped(&source.execution).await.err().ok_or("failed author skipped")?;
        assert!(matches!(error, Error::AgentRun {
            reason: AgentRunError::WorktreeChanged { run_id }
        } if run_id == author.run.run_id.to_hex()));
        let retained = source.store.get_agent_run(author.run.run_id).await?;
        assert_eq!(retained.run.state, RunState::Failed);
        assert!(
            Path::new(retained.run.worktree_path.as_deref().ok_or("author path missing")?).exists()
        );
        Ok(())
    })
    .await?
}

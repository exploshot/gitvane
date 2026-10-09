use std::future::Future;
use std::pin::Pin;

use shared_errors::{Error, FlowRejection, Result};
use shared_types::agent_runtime::validate_agent_run_repository_path;
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowNode,
    FlowNodeExecution, FlowNodeState, FlowNodeType, FlowPackage,
};

use crate::flows;

const OUTCOME_COMPLETED: &str = "completed";
const OUTCOME_ACCEPTED: &str = "accepted";
const OUTCOME_CHANGES_NEEDED: &str = "changes_needed";
const OUTCOME_PASSED: &str = "passed";
const OUTCOME_RETRY: &str = "retry";
const OUTCOME_EXHAUSTED: &str = "exhausted";
const OUTCOME_RECEIVED: &str = "received";
const MAX_PACKAGE_TEXT_BYTES: usize = 65_536;

fn rejected(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

pub struct FlowNodeResult {
    pub outcome: String,
    pub plan: Option<Vec<String>>,
    pub agent_run_ids: Vec<String>,
    pub local_pull_request_ids: Vec<String>,
    pub review_verdict: Option<String>,
    pub gate_result: Option<String>,
}

impl FlowNodeResult {
    pub fn new(outcome: &str) -> Self {
        Self {
            outcome: outcome.to_owned(),
            plan: None,
            agent_run_ids: Vec::new(),
            local_pull_request_ids: Vec::new(),
            review_verdict: None,
            gate_result: None,
        }
    }
}

pub trait FlowNodeRunner: Send + Sync {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>>;

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

pub trait FlowProgress: Send + Sync {
    fn persist<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

struct NoopProgress;

impl FlowProgress for NoopProgress {
    fn persist<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

pub fn start(
    id: String,
    version: u32,
    definition: FlowDefinition,
    package: FlowPackage,
    now_ms: i64,
) -> Result<FlowExecution> {
    flows::validate(&definition)?;
    if id.is_empty()
        || version == 0
        || validate_agent_run_repository_path(&package.repository_path).is_err()
        || package.title.trim().is_empty()
        || package.title.len() > MAX_PACKAGE_TEXT_BYTES
        || package.brief.trim().is_empty()
        || package.brief.len() > MAX_PACKAGE_TEXT_BYTES
        || package.target_branch.trim().is_empty()
        || package.target_branch.len() > MAX_PACKAGE_TEXT_BYTES
        || package.plan.as_ref().is_some_and(|plan| {
            plan.is_empty()
                || plan.len() > flows::MAX_FLOW_AGENTS as usize
                || plan
                    .iter()
                    .any(|task| task.trim().is_empty() || task.len() > MAX_PACKAGE_TEXT_BYTES)
        })
    {
        return Err(rejected(FlowRejection::Package));
    }
    let trigger = definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::PackageReceived)
        .ok_or_else(|| rejected(FlowRejection::Trigger))?
        .id
        .clone();
    let nodes = definition
        .nodes
        .iter()
        .map(|node| FlowNodeExecution {
            node_id: node.id.clone(),
            state: FlowNodeState::Queued,
            attempts: 0,
            started_at_ms: None,
            finished_at_ms: None,
            agent_run_ids: Vec::new(),
            local_pull_request_ids: Vec::new(),
            review_verdicts: Vec::new(),
            gate_results: Vec::new(),
        })
        .collect();
    Ok(FlowExecution {
        id,
        flow_id: definition.id.clone(),
        version,
        definition,
        package,
        plan: Vec::new(),
        state: FlowExecutionState::Running,
        current_node_id: trigger,
        revision: 0,
        nodes,
        events: Vec::new(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    })
}

fn current_node(execution: &FlowExecution) -> Result<FlowNode> {
    execution
        .definition
        .nodes
        .iter()
        .find(|node| node.id == execution.current_node_id)
        .cloned()
        .ok_or_else(|| rejected(FlowRejection::UnknownNode))
}

fn change_node(
    execution: &mut FlowExecution,
    state: FlowNodeState,
    outcome: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    let entry = execution
        .nodes
        .iter_mut()
        .find(|entry| entry.node_id == execution.current_node_id)
        .ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
    if state == FlowNodeState::Running {
        entry.attempts = entry
            .attempts
            .checked_add(1)
            .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
        entry.started_at_ms = Some(now_ms);
    }
    if matches!(
        state,
        FlowNodeState::Completed | FlowNodeState::Failed | FlowNodeState::NeedsAttention
    ) {
        entry.finished_at_ms = Some(now_ms);
    }
    let sequence = u32::try_from(execution.events.len())
        .map_err(|_| rejected(FlowRejection::SimulationLimit))?
        .checked_add(1)
        .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
    execution.events.push(FlowExecutionEvent {
        sequence,
        node_id: execution.current_node_id.clone(),
        state,
        outcome: outcome.map(str::to_owned),
        attempt: entry.attempts,
        at_ms: now_ms,
    });
    execution.updated_at_ms = now_ms;
    execution.revision = execution
        .revision
        .checked_add(1)
        .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
    Ok(())
}

fn follow(execution: &mut FlowExecution, outcome: &str, now_ms: i64) -> Result<()> {
    let edge = execution
        .definition
        .edges
        .iter()
        .find(|edge| edge.from == execution.current_node_id && edge.outcome == outcome)
        .ok_or_else(|| rejected(FlowRejection::UnwiredOutcome))?;
    let next = edge.to.clone();
    change_node(execution, FlowNodeState::Completed, Some(outcome), now_ms)?;
    execution.current_node_id = next;
    Ok(())
}

pub async fn drive(
    runner: &dyn FlowNodeRunner,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    drive_with_progress(runner, &NoopProgress, execution, now_ms).await
}

pub async fn drive_with_progress(
    runner: &dyn FlowNodeRunner,
    progress: &dyn FlowProgress,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    if execution.state != FlowExecutionState::Running {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    while execution.state == FlowExecutionState::Running {
        if execution.events.len() >= execution.definition.limits.max_steps as usize {
            execution.state = FlowExecutionState::NeedsAttention;
            change_node(execution, FlowNodeState::NeedsAttention, None, now_ms)?;
            progress.persist(execution).await?;
            break;
        }
        let node = current_node(execution)?;
        change_node(execution, FlowNodeState::Running, None, now_ms)?;
        progress.persist(execution).await?;
        match node.kind {
            FlowNodeType::PackageReceived => follow(execution, OUTCOME_RECEIVED, now_ms)?,
            FlowNodeType::ControlRetry => {
                let attempts = execution
                    .nodes
                    .iter()
                    .find(|entry| entry.node_id == node.id)
                    .ok_or_else(|| rejected(FlowRejection::UnknownNode))?
                    .attempts;
                let limit =
                    node.settings.max_attempts.ok_or_else(|| rejected(FlowRejection::Settings))?;
                follow(
                    execution,
                    if attempts <= limit { OUTCOME_RETRY } else { OUTCOME_EXHAUSTED },
                    now_ms,
                )?;
            }
            FlowNodeType::ControlAttention => {
                execution.state = FlowExecutionState::NeedsAttention;
                change_node(execution, FlowNodeState::NeedsAttention, None, now_ms)?;
            }
            FlowNodeType::DeliveryCleanup => {
                let result = runner.execute(&node, execution).await;
                if result.is_err() {
                    execution.state = FlowExecutionState::Unavailable;
                    change_node(execution, FlowNodeState::Failed, None, now_ms)?;
                } else {
                    execution.state = FlowExecutionState::Completed;
                    change_node(execution, FlowNodeState::Completed, None, now_ms)?;
                }
            }
            _ => {
                let result = match runner.execute(&node, execution).await {
                    Ok(result) => result,
                    Err(_) => {
                        execution.state = FlowExecutionState::Unavailable;
                        change_node(execution, FlowNodeState::Failed, None, now_ms)?;
                        progress.persist(execution).await?;
                        break;
                    }
                };
                if !flows::outcomes(node.kind).contains(&result.outcome.as_str()) {
                    return Err(rejected(FlowRejection::UnknownOutcome));
                }
                let entry = execution
                    .nodes
                    .iter_mut()
                    .find(|entry| entry.node_id == node.id)
                    .ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
                entry.agent_run_ids.extend(result.agent_run_ids);
                entry.local_pull_request_ids.extend(result.local_pull_request_ids);
                if let Some(plan) = result.plan {
                    if plan.is_empty() || plan.iter().any(|task| task.trim().is_empty()) {
                        return Err(rejected(FlowRejection::Settings));
                    }
                    execution.plan = plan;
                }
                if let Some(verdict) = result.review_verdict {
                    entry.review_verdicts.push(verdict);
                }
                if let Some(gate) = result.gate_result {
                    entry.gate_results.push(gate);
                }
                if node.kind == FlowNodeType::AgentsReview && result.outcome == OUTCOME_ACCEPTED {
                    execution.state = FlowExecutionState::WaitingReview;
                    change_node(execution, FlowNodeState::Waiting, Some(OUTCOME_ACCEPTED), now_ms)?;
                } else if node.kind == FlowNodeType::DeliveryIntegrate {
                    execution.state = if result.outcome == OUTCOME_PASSED {
                        FlowExecutionState::WaitingDelivery
                    } else {
                        FlowExecutionState::WaitingGateRetry
                    };
                    change_node(execution, FlowNodeState::Waiting, Some(&result.outcome), now_ms)?;
                } else {
                    follow(execution, &result.outcome, now_ms)?;
                }
            }
        }
        progress.persist(execution).await?;
    }
    Ok(())
}

pub async fn approve(
    runner: &dyn FlowNodeRunner,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    approve_with_progress(runner, &NoopProgress, execution, now_ms).await
}

pub async fn approve_with_progress(
    runner: &dyn FlowNodeRunner,
    progress: &dyn FlowProgress,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    match execution.state {
        FlowExecutionState::WaitingReview => {
            follow(execution, OUTCOME_ACCEPTED, now_ms)?;
            execution.state = FlowExecutionState::Running;
            progress.persist(execution).await?;
            drive_with_progress(runner, progress, execution, now_ms).await
        }
        FlowExecutionState::WaitingDelivery => {
            if runner.integrate(execution).await.is_err() {
                execution.state = FlowExecutionState::Unavailable;
                change_node(execution, FlowNodeState::Failed, None, now_ms)?;
                progress.persist(execution).await?;
                return Ok(());
            }
            follow(execution, OUTCOME_PASSED, now_ms)?;
            execution.state = FlowExecutionState::Running;
            progress.persist(execution).await?;
            drive_with_progress(runner, progress, execution, now_ms).await
        }
        FlowExecutionState::WaitingGateRetry => {
            execution.state = FlowExecutionState::Running;
            drive_with_progress(runner, progress, execution, now_ms).await
        }
        _ => Err(rejected(FlowRejection::Checkpoint)),
    }
}

pub async fn reject(
    runner: &dyn FlowNodeRunner,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    reject_with_progress(runner, &NoopProgress, execution, now_ms).await
}

pub async fn reject_with_progress(
    runner: &dyn FlowNodeRunner,
    progress: &dyn FlowProgress,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    match execution.state {
        FlowExecutionState::WaitingReview => {
            follow(execution, OUTCOME_CHANGES_NEEDED, now_ms)?;
            execution.state = FlowExecutionState::Running;
            progress.persist(execution).await?;
            drive_with_progress(runner, progress, execution, now_ms).await
        }
        FlowExecutionState::WaitingDelivery | FlowExecutionState::WaitingGateRetry => {
            execution.state = FlowExecutionState::Rejected;
            change_node(execution, FlowNodeState::Failed, None, now_ms)?;
            progress.persist(execution).await
        }
        _ => Err(rejected(FlowRejection::Checkpoint)),
    }
}

pub fn stop(execution: &mut FlowExecution, now_ms: i64) -> Result<()> {
    if matches!(
        execution.state,
        FlowExecutionState::Completed | FlowExecutionState::Rejected | FlowExecutionState::Stopped
    ) {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    execution.state = FlowExecutionState::Stopped;
    change_node(execution, FlowNodeState::Failed, None, now_ms)
}

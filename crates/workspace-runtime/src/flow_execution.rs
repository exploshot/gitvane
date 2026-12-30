use shared_errors::{AgentRunError, Error, FlowRejection, Result};
use shared_types::agent_runtime::validate_agent_run_repository_path;
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowNode,
    FlowNodeExecution, FlowNodeRun, FlowNodeRunRole, FlowNodeState, FlowNodeType, FlowPackage,
};
use shared_types::release_flow::ReleaseRun;
use std::future::Future;
use std::pin::Pin;

use crate::flows::{self, rejected};

macro_rules! active_result {
    ($progress:expr, $result:ident) => {
        if $progress.cancel_requested() {
            return match $result {
                Err(error) => Err(error),
                Ok(_) => $progress.ensure_active(),
            };
        }
        $progress.ensure_active()?;
    };
}

pub(crate) const OUTCOME_COMPLETED: &str = "completed";
pub(crate) const OUTCOME_ACCEPTED: &str = "accepted";
pub(crate) const OUTCOME_CHANGES_NEEDED: &str = "changes_needed";
pub(crate) const OUTCOME_PASSED: &str = "passed";
pub(crate) const OUTCOME_FAILED: &str = "failed";
const OUTCOME_RETRY: &str = "retry";
const OUTCOME_EXHAUSTED: &str = "exhausted";
const OUTCOME_RECEIVED: &str = "received";
pub(crate) const OUTCOME_TASK_COMPLETED: &str = "task_completed";
const OUTCOME_INTERRUPTED: &str = "interrupted";
const OUTCOME_INTERRUPTED_BEFORE_START: &str = "interrupted_before_start";
const OUTCOME_RESUMED: &str = "resumed";
const OUTCOME_APPROVED: &str = "approved";
pub const MAX_PACKAGE_TEXT_BYTES: usize = 65_536;
const MULTIPLAN_ID_BYTES: usize = 256;
pub(crate) const SHA256_HEX_BYTES: usize = 64;

pub(crate) fn now_ms() -> Result<i64> {
    crate::unix_millis::now().map_err(|_| rejected(FlowRejection::ExecutionUnavailable))
}

fn transition_ms(not_before_ms: i64) -> Result<i64> {
    Ok(now_ms()?.max(not_before_ms))
}

pub struct FlowNodeResult {
    pub outcome: String,
    pub plan: Option<Vec<String>>,
    pub review_verdict: Option<String>,
    pub gate_result: Option<String>,
    pub failure: Option<Error>,
}

impl FlowNodeResult {
    pub fn new(outcome: &str) -> Self {
        Self {
            outcome: outcome.to_owned(),
            plan: None,
            review_verdict: None,
            gate_result: None,
            failure: None,
        }
    }

    pub fn failed(failure: Error) -> Self {
        Self { failure: Some(failure), ..Self::new(OUTCOME_FAILED) }
    }
}

pub trait FlowNodeRunner: Send + Sync {
    fn admit_agents(&self, _execution: &FlowExecution) -> Result<()> {
        Ok(())
    }

    fn admit_repository(&self, _repository_path: &str) -> Result<()> {
        Ok(())
    }

    fn cancel_requested(&self) -> bool {
        false
    }

    fn revoked<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(std::future::pending())
    }

    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>>;

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

    fn cleanup_stopped<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn settle_local_tasks<'a>(
        &'a self,
        _execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

pub trait FlowProgress: Send + Sync {
    fn cancel_requested(&self) -> bool {
        false
    }

    fn ensure_active(&self) -> Result<()> {
        Ok(())
    }

    fn cancelled<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(std::future::pending())
    }

    fn persist<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

    fn record_task<'a>(
        &'a self,
        execution: &'a mut FlowExecution,
        run_id: String,
        local_pull_request_id: String,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_active()?;
            record_task(execution, run_id, local_pull_request_id)?;
            self.persist(execution).await
        })
    }

    fn record_run<'a>(
        &'a self,
        execution: &'a mut FlowExecution,
        run_id: String,
        role: FlowNodeRunRole,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.ensure_active()?;
            shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
            if execution.state != FlowExecutionState::Running
                || current_node(execution)?.kind != node_kind_of(role)
            {
                return Err(rejected(FlowRejection::Checkpoint));
            }
            let entry = current_entry_mut(&mut execution.nodes, &execution.current_node_id)?;
            if entry.state != FlowNodeState::Running || entry.has_run(&run_id) {
                return Err(rejected(FlowRejection::ExecutionChanged));
            }
            entry.runs.push(FlowNodeRun::new(run_id, role));
            execution.revision = execution
                .revision
                .checked_add(1)
                .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
            execution.updated_at_ms = now_ms()?;
            self.persist(execution).await
        })
    }
}

fn node_kind_of(role: FlowNodeRunRole) -> FlowNodeType {
    match role {
        FlowNodeRunRole::Planner => FlowNodeType::AgentsPlan,
        FlowNodeRunRole::Author => FlowNodeType::AgentsRun,
        FlowNodeRunRole::Reviewer => FlowNodeType::AgentsReview,
    }
}

pub(crate) fn local_tasks_ended(execution: &FlowExecution) -> Result<bool> {
    Ok(match execution.state {
        FlowExecutionState::Completed
        | FlowExecutionState::Rejected
        | FlowExecutionState::Stopped
        | FlowExecutionState::NeedsAttention => true,
        FlowExecutionState::Unavailable => {
            current_node(execution)?.kind != FlowNodeType::DeliveryIntegrate
                || !delivery_approved(execution)
        }
        FlowExecutionState::Running
        | FlowExecutionState::Interrupted
        | FlowExecutionState::WaitingReview
        | FlowExecutionState::WaitingDelivery
        | FlowExecutionState::WaitingGateRetry => false,
    })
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
    if definition.nodes.iter().any(|node| node.kind.is_release()) {
        return Err(rejected(FlowRejection::ReleaseNotAvailableHere));
    }
    start_any(id, version, definition, package, now_ms)
}

pub fn start_release(
    id: String,
    version: u32,
    definition: FlowDefinition,
    package: FlowPackage,
    run: ReleaseRun,
    now_ms: i64,
) -> Result<FlowExecution> {
    if !definition.nodes.iter().any(|node| node.kind.is_release()) {
        return Err(rejected(FlowRejection::ReleaseMixed));
    }
    let mut execution = start_any(id, version, definition, package, now_ms)?;
    execution.release = Some(Box::new(run));
    Ok(execution)
}

fn start_any(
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
        || package.multiplan_approval.as_ref().is_some_and(|gate| {
            gate.multiplan_id.is_empty()
                || gate.multiplan_id.len() > MULTIPLAN_ID_BYTES
                || gate.pr_id.is_empty()
                || gate.pr_id.len() > MULTIPLAN_ID_BYTES
                || gate.approved_content_hash.len() != SHA256_HEX_BYTES
                || !gate
                    .approved_content_hash
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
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
            runs: Vec::new(),
            finished_at_ms: None,
            review_verdicts: Vec::new(),
            gate_results: Vec::new(),
        })
        .collect();
    let plan = match &package.plan {
        Some(plan) => plan.clone(),
        None => Vec::new(),
    };
    let multiplan_build_local_pr_id = crate::multiplan::mint_build_local_pr_id(&id, &package)?;
    Ok(FlowExecution {
        id,
        flow_id: definition.id.clone(),
        version,
        definition,
        package,
        release: None,
        multiplan_build_local_pr_id,
        plan,
        state: FlowExecutionState::Running,
        current_node_id: trigger,
        revision: 0,
        nodes,
        events: Vec::new(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    })
}

fn current_entry<'a>(nodes: &'a [FlowNodeExecution], id: &str) -> Result<&'a FlowNodeExecution> {
    nodes
        .iter()
        .find(|entry| entry.node_id == id)
        .ok_or_else(|| rejected(FlowRejection::UnknownNode))
}

fn current_entry_mut<'a>(
    nodes: &'a mut [FlowNodeExecution],
    id: &str,
) -> Result<&'a mut FlowNodeExecution> {
    nodes
        .iter_mut()
        .find(|entry| entry.node_id == id)
        .ok_or_else(|| rejected(FlowRejection::UnknownNode))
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

fn append_event(
    execution: &mut FlowExecution,
    state: FlowNodeState,
    outcome: Option<&str>,
    attempt: u32,
    now_ms: i64,
) -> Result<()> {
    let sequence = u32::try_from(execution.events.len())
        .map_err(|_| rejected(FlowRejection::SimulationLimit))?
        .checked_add(1)
        .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
    execution.events.push(FlowExecutionEvent {
        sequence,
        node_id: execution.current_node_id.clone(),
        state,
        outcome: outcome.map(str::to_owned),
        refusal: None,
        attempt,
        at_ms: now_ms,
    });
    execution.updated_at_ms = now_ms;
    execution.revision = execution
        .revision
        .checked_add(1)
        .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
    Ok(())
}

fn change_node(
    execution: &mut FlowExecution,
    state: FlowNodeState,
    outcome: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    let entry = current_entry_mut(&mut execution.nodes, &execution.current_node_id)?;
    entry.state = state;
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
    let attempt = entry.attempts;
    append_event(execution, state, outcome, attempt, now_ms)
}

fn waits_for_sign_in(error: &Error) -> bool {
    match error {
        Error::Dispatch { source, .. } => waits_for_sign_in(source),
        Error::AgentRun {
            reason:
                AgentRunError::SubscriptionRefreshFailed | AgentRunError::VmSignInRequired { .. },
        } => true,
        _ => false,
    }
}

fn fail_node(execution: &mut FlowExecution, error: &Error, now_ms: i64) -> Result<()> {
    if execution.state == FlowExecutionState::Running && waits_for_sign_in(error) {
        interrupt(execution, now_ms)?;
    } else {
        execution.state = FlowExecutionState::Unavailable;
        change_node(execution, FlowNodeState::Failed, Some(&error.to_string()), now_ms)?;
    }
    let event =
        execution.events.last_mut().ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
    event.refusal = shared_types::ipc_refusal::refusal(error);
    Ok(())
}

fn record_failure(
    execution: &mut FlowExecution,
    failure: &Error,
    attempt: u32,
    now_ms: i64,
) -> Result<()> {
    append_event(execution, FlowNodeState::Failed, Some(&failure.to_string()), attempt, now_ms)?;
    let event =
        execution.events.last_mut().ok_or_else(|| rejected(FlowRejection::ExecutionUnavailable))?;
    event.refusal = shared_types::ipc_refusal::refusal(failure);
    Ok(())
}

fn restart_node(execution: &mut FlowExecution, now_ms: i64) -> Result<()> {
    let entry = current_entry_mut(&mut execution.nodes, &execution.current_node_id)?;
    entry.state = FlowNodeState::Running;
    let attempt = entry.attempts;
    append_event(execution, FlowNodeState::Running, Some(OUTCOME_RESUMED), attempt, now_ms)
}

pub(crate) fn delivery_approved(execution: &FlowExecution) -> bool {
    delivery_approved_for(execution, &execution.current_node_id)
}

pub(crate) fn delivery_approved_for(execution: &FlowExecution, node_id: &str) -> bool {
    let mut passed_gate = false;
    let mut approved = false;
    for event in &execution.events {
        if event.node_id != node_id || event.state != FlowNodeState::Waiting {
            continue;
        }
        match event.outcome.as_deref() {
            Some(OUTCOME_PASSED) => {
                passed_gate = true;
                approved = false;
            }
            Some(OUTCOME_FAILED) => {
                passed_gate = false;
                approved = false;
            }
            Some(OUTCOME_APPROVED) if passed_gate => approved = true,
            _ => {}
        }
    }
    passed_gate && approved
}

pub(crate) fn record_delivery_approval(execution: &mut FlowExecution, now_ms: i64) -> Result<()> {
    if execution.state != FlowExecutionState::WaitingDelivery
        || current_node(execution)?.kind != FlowNodeType::DeliveryIntegrate
        || delivery_approved(execution)
        || !execution
            .events
            .iter()
            .rev()
            .find(|event| {
                event.node_id == execution.current_node_id
                    && event.state == FlowNodeState::Waiting
                    && matches!(event.outcome.as_deref(), Some(OUTCOME_PASSED | OUTCOME_FAILED))
            })
            .is_some_and(|event| event.outcome.as_deref() == Some(OUTCOME_PASSED))
    {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    let attempt = current_entry(&execution.nodes, &execution.current_node_id)?.attempts;
    append_event(execution, FlowNodeState::Waiting, Some(OUTCOME_APPROVED), attempt, now_ms)
}

fn record_task(
    execution: &mut FlowExecution,
    run_id: String,
    local_pull_request_id: String,
) -> Result<()> {
    shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
    git_engine::LocalPullRequestId::parse(&local_pull_request_id)?;
    let entry = current_entry_mut(&mut execution.nodes, &execution.current_node_id)?;
    let attempt_limit = usize::try_from(entry.attempts)
        .map_err(|_| rejected(FlowRejection::SimulationLimit))?
        .checked_mul(execution.plan.len())
        .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
    let delivered = entry.local_pull_request_ids().count();
    if execution.state != FlowExecutionState::Running
        || entry.state != FlowNodeState::Running
        || delivered >= attempt_limit
    {
        return Err(rejected(FlowRejection::ExecutionChanged));
    }
    let run = entry
        .runs
        .iter_mut()
        .find(|run| {
            run.run_id == run_id
                && run.role == FlowNodeRunRole::Author
                && run.local_pull_request_id.is_none()
        })
        .ok_or_else(|| rejected(FlowRejection::ExecutionChanged))?;
    run.local_pull_request_id = Some(local_pull_request_id);
    let attempt = entry.attempts;
    append_event(
        execution,
        FlowNodeState::Running,
        Some(OUTCOME_TASK_COMPLETED),
        attempt,
        now_ms()?,
    )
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
        progress.ensure_active()?;
        if execution
            .events
            .iter()
            .filter(|event| event.state == FlowNodeState::Running && event.outcome.is_none())
            .count()
            >= execution.definition.limits.max_steps as usize
        {
            execution.state = FlowExecutionState::NeedsAttention;
            change_node(execution, FlowNodeState::NeedsAttention, None, transition_ms(now_ms)?)?;
            progress.persist(execution).await?;
            break;
        }
        let node = current_node(execution)?;
        if execution
            .events
            .last()
            .is_some_and(|event| event.outcome.as_deref() == Some(OUTCOME_INTERRUPTED))
        {
            restart_node(execution, transition_ms(now_ms)?)?;
        } else {
            change_node(execution, FlowNodeState::Running, None, transition_ms(now_ms)?)?;
        }
        progress.persist(execution).await?;
        match node.kind {
            FlowNodeType::PackageReceived => {
                follow(execution, OUTCOME_RECEIVED, transition_ms(now_ms)?)?
            }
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
                    transition_ms(now_ms)?,
                )?;
            }
            FlowNodeType::ControlAttention => {
                execution.state = FlowExecutionState::NeedsAttention;
                change_node(
                    execution,
                    FlowNodeState::NeedsAttention,
                    None,
                    transition_ms(now_ms)?,
                )?;
            }
            FlowNodeType::DeliveryCleanup => {
                let result = runner.execute(&node, execution, progress).await;
                active_result!(progress, result);
                match result {
                    Ok(_) => {
                        execution.state = FlowExecutionState::Completed;
                        change_node(
                            execution,
                            FlowNodeState::Completed,
                            None,
                            transition_ms(now_ms)?,
                        )?;
                    }
                    Err(error) => {
                        fail_node(execution, &error, transition_ms(now_ms)?)?;
                    }
                }
            }
            _ => {
                let attempted = runner.execute(&node, execution, progress).await;
                active_result!(progress, attempted);
                let result = match attempted {
                    Ok(result) => result,
                    Err(error) => {
                        fail_node(execution, &error, transition_ms(now_ms)?)?;
                        progress.persist(execution).await?;
                        break;
                    }
                };
                if !flows::outcomes(node.kind).contains(&result.outcome.as_str()) {
                    return Err(rejected(FlowRejection::UnknownOutcome));
                }
                if let Some(plan) = &result.plan
                    && (plan.is_empty()
                        || plan.len() > flows::MAX_FLOW_AGENTS as usize
                        || plan.iter().any(|task| {
                            task.trim().is_empty() || task.len() > MAX_PACKAGE_TEXT_BYTES
                        }))
                {
                    return Err(rejected(FlowRejection::Package));
                }
                let entry = execution
                    .nodes
                    .iter_mut()
                    .find(|entry| entry.node_id == node.id)
                    .ok_or_else(|| rejected(FlowRejection::UnknownNode))?;
                if let Some(plan) = result.plan {
                    execution.plan = plan;
                }
                if let Some(verdict) = result.review_verdict {
                    entry.review_verdicts.push(verdict);
                }
                if let Some(gate) = result.gate_result {
                    entry.gate_results.push(gate);
                }
                let attempt = entry.attempts;
                if let Some(failure) = result.failure {
                    record_failure(execution, &failure, attempt, transition_ms(now_ms)?)?;
                }
                if node.kind == FlowNodeType::AgentsReview && result.outcome == OUTCOME_ACCEPTED {
                    execution.state = FlowExecutionState::WaitingReview;
                    change_node(
                        execution,
                        FlowNodeState::Waiting,
                        Some(OUTCOME_ACCEPTED),
                        transition_ms(now_ms)?,
                    )?;
                } else if node.kind == FlowNodeType::DeliveryIntegrate {
                    execution.state = if result.outcome == OUTCOME_PASSED {
                        FlowExecutionState::WaitingDelivery
                    } else {
                        FlowExecutionState::WaitingGateRetry
                    };
                    change_node(
                        execution,
                        FlowNodeState::Waiting,
                        Some(&result.outcome),
                        transition_ms(now_ms)?,
                    )?;
                } else {
                    follow(execution, &result.outcome, transition_ms(now_ms)?)?;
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
            decide_review(execution, true, transition_ms(now_ms)?)?;
            progress.persist(execution).await?;
            drive_with_progress(runner, progress, execution, now_ms).await
        }
        FlowExecutionState::WaitingDelivery => {
            progress.ensure_active()?;
            if current_node(execution)?.kind != FlowNodeType::DeliveryIntegrate {
                return Err(rejected(FlowRejection::Checkpoint));
            }
            if !delivery_approved(execution) {
                record_delivery_approval(execution, transition_ms(now_ms)?)?;
                progress.persist(execution).await?;
            }
            if !delivery_approved(execution) {
                return Err(rejected(FlowRejection::Checkpoint));
            }
            let integrated = runner.integrate(execution, progress).await;
            active_result!(progress, integrated);
            if let Err(error) = integrated {
                fail_node(execution, &error, transition_ms(now_ms)?)?;
                progress.persist(execution).await?;
                return Ok(());
            }
            follow(execution, OUTCOME_PASSED, transition_ms(now_ms)?)?;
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
            decide_review(execution, false, transition_ms(now_ms)?)?;
            progress.persist(execution).await?;
            drive_with_progress(runner, progress, execution, now_ms).await
        }
        FlowExecutionState::WaitingDelivery | FlowExecutionState::WaitingGateRetry => {
            reject_delivery(execution, transition_ms(now_ms)?)?;
            progress.persist(execution).await
        }
        _ => Err(rejected(FlowRejection::Checkpoint)),
    }
}

pub fn decide_review(execution: &mut FlowExecution, approved: bool, now_ms: i64) -> Result<()> {
    if execution.state != FlowExecutionState::WaitingReview {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    follow(execution, if approved { OUTCOME_ACCEPTED } else { OUTCOME_CHANGES_NEEDED }, now_ms)?;
    execution.state = FlowExecutionState::Running;
    Ok(())
}

pub fn reject_delivery(execution: &mut FlowExecution, now_ms: i64) -> Result<()> {
    if !matches!(
        execution.state,
        FlowExecutionState::WaitingDelivery | FlowExecutionState::WaitingGateRetry
    ) {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    execution.state = FlowExecutionState::Rejected;
    change_node(execution, FlowNodeState::Failed, None, now_ms)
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

pub fn unavailable(execution: &mut FlowExecution, now_ms: i64) -> Result<()> {
    if !settles_unavailable(execution)? {
        return Ok(());
    }
    execution.state = FlowExecutionState::Unavailable;
    change_node(execution, FlowNodeState::Failed, None, now_ms)
}

pub fn unavailable_because(
    execution: &mut FlowExecution,
    cause: &Error,
    now_ms: i64,
) -> Result<()> {
    if !settles_unavailable(execution)? {
        return Ok(());
    }
    fail_node(execution, cause, now_ms)
}

fn settles_unavailable(execution: &FlowExecution) -> Result<bool> {
    if execution.state == FlowExecutionState::Unavailable {
        return Ok(false);
    }
    if matches!(
        execution.state,
        FlowExecutionState::Completed | FlowExecutionState::Rejected | FlowExecutionState::Stopped
    ) {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    Ok(true)
}

pub fn interrupt(execution: &mut FlowExecution, now_ms: i64) -> Result<()> {
    if execution.state != FlowExecutionState::Running {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    let in_flight = current_entry(&execution.nodes, &execution.current_node_id)?.state;
    execution.state = FlowExecutionState::Interrupted;
    let outcome = if matches!(in_flight, FlowNodeState::Running | FlowNodeState::Waiting) {
        OUTCOME_INTERRUPTED
    } else {
        OUTCOME_INTERRUPTED_BEFORE_START
    };
    change_node(execution, FlowNodeState::Waiting, Some(outcome), now_ms)
}

pub const FAILED_STEP_NOTE: &str = "This step cannot be tried again. Its runs and what they \
     changed stay here. Starting the flow again runs every step again and costs again.";

pub fn resumable(execution: &FlowExecution) -> bool {
    match execution.state {
        FlowExecutionState::Interrupted => true,
        FlowExecutionState::Unavailable => current_node(execution).is_ok_and(|node| {
            node.kind.is_release()
                || (node.kind == FlowNodeType::DeliveryCleanup && execution.release.is_none())
                || (node.kind == FlowNodeType::DeliveryIntegrate && delivery_approved(execution))
        }),
        _ => false,
    }
}

pub async fn resume_with_progress(
    runner: &dyn FlowNodeRunner,
    progress: &dyn FlowProgress,
    execution: &mut FlowExecution,
    now_ms: i64,
) -> Result<()> {
    let node = current_node(execution)?;
    let approved_delivery =
        node.kind == FlowNodeType::DeliveryIntegrate && delivery_approved(execution);
    if !resumable(execution) {
        return Err(rejected(FlowRejection::Checkpoint));
    }
    execution.state = FlowExecutionState::Running;
    execution.revision = execution
        .revision
        .checked_add(1)
        .ok_or_else(|| rejected(FlowRejection::SimulationLimit))?;
    execution.updated_at_ms = transition_ms(now_ms)?;
    progress.persist(execution).await?;
    if approved_delivery {
        progress.ensure_active()?;
        let integrated = runner.integrate(execution, progress).await;
        active_result!(progress, integrated);
        if let Err(error) = integrated {
            fail_node(execution, &error, transition_ms(now_ms)?)?;
            progress.persist(execution).await?;
            return Ok(());
        }
        follow(execution, OUTCOME_PASSED, transition_ms(now_ms)?)?;
        progress.persist(execution).await?;
    }
    drive_with_progress(runner, progress, execution, now_ms).await
}

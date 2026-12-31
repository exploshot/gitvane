use crate::symbols;
use std::collections::HashMap;

use shared_types::endpoint::is_remote_endpoint;
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowNode,
    FlowNodeRunRole, FlowNodeState,
};
use shared_types::ipc_refusal::{IpcAgentRunRefusal, IpcRefusal};
use shared_types::local_checks::LocalCheckVerdict;

use workspace_runtime::flow_execution::resumable;

use super::times::{SECONDS_PER_DAY, SECONDS_PER_HOUR, SECONDS_PER_MINUTE};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;
use crate::theme;

pub(super) const MILLIS_PER_SECOND: i64 = 1_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FlowTab {
    #[default]
    Designer,
    Runs,
    Simulate,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FlowDecision {
        Approve => (copy::FLOW_DECISION_APPROVE.as_str(), false),
        Reject => (copy::FLOW_DECISION_REJECT.as_str(), true),
        Resume => (copy::FLOW_DECISION_RESUME.as_str(), false),
        Stop => (copy::FLOW_DECISION_STOP.as_str(), true),
    }
    label: &'static str = 0;
    destructive: bool = 1;
}

pub fn allowed_flow_decisions(execution: &FlowExecution) -> Vec<FlowDecision> {
    let state = execution.state;
    let mut decisions = Vec::new();
    if matches!(
        state,
        FlowExecutionState::WaitingReview
            | FlowExecutionState::WaitingDelivery
            | FlowExecutionState::WaitingGateRetry
    ) {
        decisions.extend([FlowDecision::Approve, FlowDecision::Reject]);
    }
    if resumable(execution) && execution.release.is_none() {
        decisions.push(FlowDecision::Resume);
    }
    let failed_for_good = state == FlowExecutionState::Unavailable && execution.release.is_none();
    if !failed_for_good
        && !matches!(
            state,
            FlowExecutionState::Completed
                | FlowExecutionState::Rejected
                | FlowExecutionState::Stopped
        )
    {
        decisions.push(FlowDecision::Stop);
    }
    decisions
}

impl FlowDecision {
    pub fn label_in(self, state: FlowExecutionState) -> &'static str {
        match (self, state) {
            (Self::Approve, FlowExecutionState::WaitingDelivery) => {
                copy::FLOW_DECISION_MERGE.as_str()
            }
            (Self::Approve, FlowExecutionState::WaitingGateRetry) => {
                copy::FLOW_DECISION_RETRY_CHECKS.as_str()
            }
            _ => self.label(),
        }
    }
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RunFilter {
        #[default]
        All => (copy::FLOW_RUNS_FILTER_ALL.as_str(),),
        Running => (copy::FLOW_RUNS_FILTER_RUNNING.as_str(),),
        Completed => (copy::FLOW_RUNS_FILTER_COMPLETED.as_str(),),
        Failed => (copy::FLOW_RUNS_FILTER_FAILED.as_str(),),
    }
    label: &'static str = 0;
}

impl RunFilter {
    pub const EVERY: [Self; 4] = [Self::All, Self::Running, Self::Completed, Self::Failed];

    pub fn admits(self, state: FlowExecutionState) -> bool {
        match self {
            Self::All => true,
            Self::Running => state != FlowExecutionState::Completed && !is_failure(state),
            Self::Completed => state == FlowExecutionState::Completed,
            Self::Failed => is_failure(state),
        }
    }
}

fn waits_for_sign_in(execution: &FlowExecution) -> bool {
    execution.state == FlowExecutionState::Interrupted
        && execution.events.last().is_some_and(|event| {
            matches!(
                event.refusal,
                Some(IpcRefusal::AgentRun {
                    reason: IpcAgentRunRefusal::SubscriptionRefreshFailed
                        | IpcAgentRunRefusal::VmSignInRequired,
                    ..
                })
            )
        })
}

pub fn is_failure(state: FlowExecutionState) -> bool {
    matches!(
        state,
        FlowExecutionState::Unavailable
            | FlowExecutionState::Rejected
            | FlowExecutionState::Interrupted
            | FlowExecutionState::NeedsAttention
    )
}

pub fn execution_state_label(execution: &FlowExecution) -> ::texts::Text {
    match execution.state {
        FlowExecutionState::Running => copy::FLOW_RUN_STATE_RUNNING,
        FlowExecutionState::Interrupted => copy::FLOW_RUN_STATE_INTERRUPTED,
        FlowExecutionState::WaitingReview => copy::FLOW_RUN_STATE_WAITING_REVIEW,
        FlowExecutionState::WaitingDelivery => copy::FLOW_RUN_STATE_WAITING_DELIVERY,
        FlowExecutionState::WaitingGateRetry
            if gate_reasons(execution) == [copy::FLOW_NO_CHECKS_SET_UP] =>
        {
            copy::FLOW_RUN_STATE_NO_CHECKS
        }
        FlowExecutionState::WaitingGateRetry => copy::FLOW_RUN_STATE_WAITING_GATE_RETRY,
        FlowExecutionState::Completed => copy::FLOW_RUN_STATE_COMPLETED,
        FlowExecutionState::Rejected => copy::FLOW_RUN_STATE_REJECTED,
        FlowExecutionState::Stopped => copy::FLOW_RUN_STATE_STOPPED,
        FlowExecutionState::NeedsAttention => copy::FLOW_RUN_STATE_NEEDS_ATTENTION,
        FlowExecutionState::Unavailable => copy::FLOW_RUN_STATE_UNAVAILABLE,
    }
}

pub fn execution_tone(state: FlowExecutionState) -> BadgeTone {
    if is_failure(state) {
        BadgeTone::Danger
    } else if state == FlowExecutionState::Completed {
        BadgeTone::Success
    } else if state == FlowExecutionState::Stopped {
        BadgeTone::Neutral
    } else if state == FlowExecutionState::Running {
        BadgeTone::Info
    } else {
        BadgeTone::Warning
    }
}

pub fn node_state_label(state: FlowNodeState) -> ::texts::Text {
    match state {
        FlowNodeState::Queued => copy::FLOW_NODE_STATE_QUEUED,
        FlowNodeState::Running => copy::FLOW_NODE_STATE_RUNNING,
        FlowNodeState::Waiting => copy::FLOW_NODE_STATE_WAITING,
        FlowNodeState::Completed => copy::FLOW_NODE_STATE_COMPLETED,
        FlowNodeState::Failed => copy::FLOW_NODE_STATE_FAILED,
        FlowNodeState::NeedsAttention => copy::FLOW_NODE_STATE_NEEDS_ATTENTION,
    }
}

pub fn node_state_tone(state: FlowNodeState) -> BadgeTone {
    match state {
        FlowNodeState::Completed => BadgeTone::Success,
        FlowNodeState::Failed | FlowNodeState::NeedsAttention => BadgeTone::Danger,
        FlowNodeState::Running => BadgeTone::Info,
        FlowNodeState::Waiting => BadgeTone::Warning,
        FlowNodeState::Queued => BadgeTone::Neutral,
    }
}

fn node<'a>(definition: &'a FlowDefinition, node_id: &str) -> Option<&'a FlowNode> {
    definition.nodes.iter().find(|node| node.id == node_id)
}

fn node_name(node: &FlowNode) -> String {
    copy::step_name(&node.id, &node.label)
}

pub fn run_started_label(created_at_ms: i64, now_seconds: i64) -> String {
    let elapsed = now_seconds.saturating_sub(created_at_ms / MILLIS_PER_SECOND).max(0);
    if elapsed < SECONDS_PER_MINUTE {
        copy::FLOW_RUN_TIME_JUST_NOW.to_owned()
    } else if elapsed < SECONDS_PER_HOUR {
        copy::relative_elapsed(elapsed / SECONDS_PER_MINUTE, copy::FLOW_RUN_DURATION_MINUTES)
    } else if elapsed < SECONDS_PER_DAY {
        copy::relative_elapsed(elapsed / SECONDS_PER_HOUR, copy::FLOW_RUN_HOURS_SUFFIX)
    } else {
        copy::relative_elapsed(elapsed / SECONDS_PER_DAY, copy::FLOW_RUN_DAYS_SUFFIX)
    }
}

pub(super) fn elapsed_label(seconds: i64) -> String {
    if seconds >= SECONDS_PER_MINUTE {
        format!("{}{}", seconds / SECONDS_PER_MINUTE, copy::FLOW_RUN_DURATION_MINUTES)
    } else {
        format!("{seconds}{}", copy::FLOW_RUN_DURATION_SECONDS)
    }
}

pub fn run_duration_label(execution: &FlowExecution, now_seconds: i64) -> String {
    let settled =
        matches!(execution.state, FlowExecutionState::Completed | FlowExecutionState::Stopped)
            || is_failure(execution.state);
    let end = if settled { execution.updated_at_ms / MILLIS_PER_SECOND } else { now_seconds };
    elapsed_label(end.saturating_sub(execution.created_at_ms / MILLIS_PER_SECOND).max(0))
}

pub struct ExecutionRow {
    pub id: String,
    pub status: &'static str,
    pub tone: BadgeTone,
    pub title: String,
    pub step: Option<String>,
    pub branch: String,
    pub started: String,
    pub duration: String,
}

pub struct RunEvent {
    pub at: String,
    pub tone: BadgeTone,
    pub text: String,
}

pub struct RunStepRow {
    pub step: String,
    pub state: &'static str,
    pub attempts: u32,
    pub result: String,
}

fn step_label(definition: &FlowDefinition, node_id: &str) -> String {
    node(definition, node_id).map_or_else(|| node_id.to_owned(), node_name)
}

fn event_result(event: &FlowExecutionEvent) -> String {
    let unsaved = matches!(
        event.refusal,
        Some(IpcRefusal::AgentRun { reason: IpcAgentRunRefusal::Persistence, .. })
    );
    if unsaved {
        return copy::FLOW_RUN_NOT_SAVED.to_owned();
    }
    event
        .outcome
        .as_deref()
        .map_or_else(|| node_state_label(event.state).to_owned(), copy::flow_outcome_label)
}

pub fn run_events(execution: &FlowExecution) -> Vec<RunEvent> {
    let since = |at_ms: i64, from_ms: i64| at_ms.saturating_sub(from_ms).max(0) / MILLIS_PER_SECOND;
    execution
        .events
        .chunk_by(|left, right| left.node_id == right.node_id && left.attempt == right.attempt)
        .filter_map(|step| step.first().zip(step.last()))
        .map(|(first, last)| {
            let seconds = since(first.at_ms, execution.created_at_ms);
            let line = copy::labelled(
                step_label(&execution.definition, &last.node_id),
                event_result(last),
            );
            let took = (last.state != FlowNodeState::Running)
                .then(|| elapsed_label(since(last.at_ms, first.at_ms)));
            RunEvent {
                at: copy::flow_clock(seconds / SECONDS_PER_MINUTE, seconds % SECONDS_PER_MINUTE),
                tone: node_state_tone(last.state),
                text: [Some(line), took]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(symbols::DOT_SEPARATOR),
            }
        })
        .collect()
}

pub fn run_step_rows(execution: &FlowExecution) -> Vec<RunStepRow> {
    execution
        .nodes
        .iter()
        .map(|node| RunStepRow {
            step: step_label(&execution.definition, &node.node_id),
            state: node_state_label(node.state).as_str(),
            attempts: node.attempts,
            result: execution
                .events
                .iter()
                .rev()
                .filter(|event| event.node_id == node.node_id)
                .find_map(|event| event.outcome.as_deref())
                .map(copy::flow_outcome_label)
                .into_iter()
                .collect(),
        })
        .collect()
}

pub fn run_verdict(execution: &FlowExecution) -> Option<&str> {
    execution.nodes.iter().rev().find_map(|node| node.review_verdicts.last()).map(String::as_str)
}

pub fn gate_reasons(execution: &FlowExecution) -> Vec<String> {
    if execution.state != FlowExecutionState::WaitingGateRetry {
        return Vec::new();
    }
    let green = LocalCheckVerdict::Green.to_string();
    let red = LocalCheckVerdict::Red { failed: Vec::new() }.to_string();
    let not_run = LocalCheckVerdict::NotRun.to_string();
    let mut reasons: Vec<String> = execution
        .nodes
        .iter()
        .find(|node| node.node_id == execution.current_node_id)
        .and_then(|node| node.gate_results.last())
        .into_iter()
        .flat_map(|result| result.lines())
        .filter(|line| *line != green && !line.starts_with(&red))
        .map(|line| {
            if line == not_run {
                copy::FLOW_NO_CHECKS_SET_UP.to_owned()
            } else {
                escape_control(line)
            }
        })
        .collect();
    reasons.dedup();
    reasons
}

pub fn lacks_checks(execution: &FlowExecution) -> bool {
    !is_remote_endpoint(&execution.package.repository_path)
        && gate_reasons(execution)
            .iter()
            .any(|reason| reason == copy::FLOW_NO_CHECKS_SET_UP.as_str())
}

pub fn failure_reason(execution: &FlowExecution) -> Option<String> {
    let event = execution.events.last().filter(|_| is_failure(execution.state))?;
    let outcome = event.outcome.as_deref().filter(|_| event.state == FlowNodeState::Failed)?;
    Some(escape_control(&copy::flow_outcome_label(outcome)))
}

pub fn run_position(execution: &FlowExecution) -> String {
    copy::flow_at_step(step_label(&execution.definition, &execution.current_node_id))
}

fn run_role_label(role: FlowNodeRunRole) -> ::texts::Text {
    match role {
        FlowNodeRunRole::Planner => copy::FLOW_ROLE_PLANNER,
        FlowNodeRunRole::Author => copy::FLOW_ROLE_AUTHOR,
        FlowNodeRunRole::Reviewer => copy::FLOW_ROLE_REVIEWER,
    }
}

pub struct ExecutionRunLink {
    pub run_id: String,
    pub label: String,
}

pub fn execution_run_links(execution: &FlowExecution) -> Vec<ExecutionRunLink> {
    execution
        .nodes
        .iter()
        .flat_map(|node| {
            let step = step_label(&execution.definition, &node.node_id);
            node.runs.iter().map(move |run| ExecutionRunLink {
                run_id: run.run_id.clone(),
                label: [step.as_str(), run_role_label(run.role).as_str()]
                    .join(symbols::DOT_SEPARATOR),
            })
        })
        .collect()
}

fn execution_row(execution: &FlowExecution, now_seconds: i64) -> ExecutionRow {
    ExecutionRow {
        id: execution.id.clone(),
        status: execution_state_label(execution).as_str(),
        tone: execution_tone(execution.state),
        title: execution.package.title.clone(),
        step: node(&execution.definition, &execution.current_node_id).map(node_name).map(|step| {
            match failure_reason(execution) {
                Some(reason) => copy::labelled(step, reason),
                None => step,
            }
        }),
        branch: theme::branch_name(&execution.package.target_branch).to_owned(),
        started: run_started_label(execution.created_at_ms, now_seconds),
        duration: run_duration_label(execution, now_seconds),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionGate {
    Send(DecisionRequest),
    Stale,
    Ignored,
}

#[derive(Default)]
pub struct FlowRunsModel {
    tab: FlowTab,
    pub filter: RunFilter,
    executions: Vec<FlowExecution>,
    selected: Option<String>,
    open: bool,
    loaded: bool,
    pending_decision: Option<DecisionRequest>,
    starters: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionRequest {
    pub execution_id: String,
    pub revision: u64,
    pub decision: FlowDecision,
}

impl FlowRunsModel {
    pub fn tab(&self) -> FlowTab {
        self.tab
    }

    pub fn select_tab(&mut self, tab: FlowTab) {
        self.tab = tab;
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn set_starters(&mut self, starters: HashMap<String, String>) {
        self.starters = starters;
    }

    pub fn started_from(&self, execution_id: &str) -> Option<String> {
        self.starters.get(execution_id).map(|name| copy::flow_started_from(&escape_control(name)))
    }

    pub fn opened(&self) -> Option<&FlowExecution> {
        self.selected().filter(|_| self.open)
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn count(&self) -> usize {
        self.executions.len()
    }

    pub fn execution(&self, id: &str) -> Option<&FlowExecution> {
        self.executions.iter().find(|execution| execution.id == id)
    }

    pub fn set_executions(&mut self, mut executions: Vec<FlowExecution>) {
        for execution in &mut executions {
            let newer =
                self.execution(&execution.id).filter(|known| known.revision > execution.revision);
            if let Some(known) = newer {
                *execution = known.clone();
            }
        }
        let kept = self
            .selected
            .as_deref()
            .is_some_and(|id| executions.iter().any(|execution| execution.id == id));
        if !kept {
            self.selected = executions.first().map(|execution| execution.id.clone());
        }
        self.executions = executions;
        self.loaded = true;
    }

    pub fn visible(&self) -> Vec<&FlowExecution> {
        self.executions.iter().filter(|execution| self.filter.admits(execution.state)).collect()
    }

    pub fn rows(&self, now_seconds: i64) -> Vec<ExecutionRow> {
        self.visible().into_iter().map(|execution| execution_row(execution, now_seconds)).collect()
    }

    pub fn recent(&self, count: usize, now_seconds: i64) -> Vec<ExecutionRow> {
        let newest = self.executions.iter().take(count);
        newest.map(|execution| execution_row(execution, now_seconds)).collect()
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn selected(&self) -> Option<&FlowExecution> {
        let id = self.selected.as_deref()?;
        self.executions.iter().find(|execution| execution.id == id)
    }

    pub fn select(&mut self, id: &str) {
        if self.executions.iter().any(|execution| execution.id == id) {
            self.selected = Some(id.to_owned());
            self.open = true;
        }
    }

    pub fn waiting_for_sign_in(&self) -> Option<(String, Option<String>)> {
        let execution = self.executions.iter().find(|execution| waits_for_sign_in(execution))?;
        let stopped = execution.events.last().map(|event| &event.node_id);
        let run = execution
            .nodes
            .iter()
            .find(|node| Some(&node.node_id) == stopped)
            .and_then(|node| node.runs.last())
            .map(|run| run.run_id.clone());
        Some((copy::flow_waits_for_sign_in(&execution.package.title), run))
    }

    pub fn apply_execution(&mut self, execution: FlowExecution) {
        if let Some(known) = self.executions.iter_mut().find(|known| known.id == execution.id)
            && known.revision <= execution.revision
        {
            *known = execution;
        }
    }

    fn gate(&self, shown: DecisionRequest) -> DecisionGate {
        let current = self.selected().is_some_and(|execution| {
            execution.id == shown.execution_id
                && execution.revision == shown.revision
                && allowed_flow_decisions(execution).contains(&shown.decision)
        });
        if current { DecisionGate::Send(shown) } else { DecisionGate::Stale }
    }

    pub fn request_decision(&mut self, shown: DecisionRequest) -> DecisionGate {
        match self.gate(shown) {
            DecisionGate::Send(request) if request.decision.destructive() => {
                self.pending_decision = Some(request);
                DecisionGate::Ignored
            }
            gate => gate,
        }
    }

    pub fn confirm_decision(&mut self) -> DecisionGate {
        match self.pending_decision.take() {
            Some(shown) => self.gate(shown),
            None => DecisionGate::Ignored,
        }
    }

    pub fn cancel_decision(&mut self) {
        self.pending_decision = None;
    }

    pub fn pending_decision(&self) -> Option<(&FlowExecution, FlowDecision)> {
        let pending = self.pending_decision.as_ref()?;
        self.selected()
            .filter(|execution| execution.id == pending.execution_id)
            .map(|execution| (execution, pending.decision))
    }

    pub fn show_started(&mut self, execution: FlowExecution) {
        self.tab = FlowTab::Runs;
        self.filter = RunFilter::All;
        self.selected = Some(execution.id.clone());
        self.open = true;
        self.executions.retain(|existing| existing.id != execution.id);
        self.executions.insert(0, execution);
        self.loaded = true;
    }
}

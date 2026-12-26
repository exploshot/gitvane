use std::collections::HashMap;

use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowNodeExecution, FlowNodeRunRole,
    FlowNodeState,
};

use workspace_runtime::flow_execution::resumable;

use super::flow_workspace::FlowDetailRow;
use super::times::{SECONDS_PER_DAY, SECONDS_PER_HOUR, SECONDS_PER_MINUTE};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::messages::escape_control;

pub(super) const MILLIS_PER_SECOND: i64 = 1_000;
const SHORT_RUN_ID_CHARS: usize = 8;
const OUTPUT_EXCERPT_LINES: usize = 8;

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
        Approve => (copy::FLOW_DECISION_APPROVE, false),
        Reject => (copy::FLOW_DECISION_REJECT, true),
        Resume => (copy::FLOW_DECISION_RESUME, false),
        Stop => (copy::FLOW_DECISION_STOP, true),
    }
    label: &'static str = 0;
    destructive: bool = 1;
}

pub fn allowed_flow_decisions(execution: &FlowExecution) -> Vec<FlowDecision> {
    let state = execution.state;
    let mut decisions = Vec::new();
    if state == FlowExecutionState::WaitingReview {
        decisions.extend([FlowDecision::Approve, FlowDecision::Reject]);
    }
    if resumable(execution) && execution.release.is_none() {
        decisions.push(FlowDecision::Resume);
    }
    if !matches!(
        state,
        FlowExecutionState::Completed | FlowExecutionState::Rejected | FlowExecutionState::Stopped
    ) {
        decisions.push(FlowDecision::Stop);
    }
    decisions
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RunFilter {
        #[default]
        All => (copy::FLOW_RUNS_FILTER_ALL,),
        Running => (copy::FLOW_RUNS_FILTER_RUNNING,),
        Completed => (copy::FLOW_RUNS_FILTER_COMPLETED,),
        Failed => (copy::FLOW_RUNS_FILTER_FAILED,),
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

pub fn is_failure(state: FlowExecutionState) -> bool {
    matches!(
        state,
        FlowExecutionState::Unavailable
            | FlowExecutionState::Rejected
            | FlowExecutionState::Interrupted
            | FlowExecutionState::NeedsAttention
    )
}

pub fn execution_state_label(state: FlowExecutionState) -> &'static str {
    match state {
        FlowExecutionState::Running => copy::FLOW_RUN_STATE_RUNNING,
        FlowExecutionState::Interrupted => copy::FLOW_RUN_STATE_INTERRUPTED,
        FlowExecutionState::WaitingReview => copy::FLOW_RUN_STATE_WAITING_REVIEW,
        FlowExecutionState::WaitingDelivery => copy::FLOW_RUN_STATE_WAITING_DELIVERY,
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
    } else {
        BadgeTone::Warning
    }
}

pub fn node_state_label(state: FlowNodeState) -> &'static str {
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
        FlowNodeState::Running | FlowNodeState::Waiting => BadgeTone::Warning,
        FlowNodeState::Queued => BadgeTone::Neutral,
    }
}

fn node_label<'a>(definition: &'a FlowDefinition, node_id: &str) -> Option<&'a str> {
    definition.nodes.iter().find(|node| node.id == node_id).map(|node| node.label.as_str())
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
    pub short_id: String,
    pub status: &'static str,
    pub tone: BadgeTone,
    pub title: String,
    pub subtitle: Option<String>,
    pub branch: String,
    pub started: String,
    pub duration: String,
    pub meta: String,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct TimelineRow {
    pub label: String,
    pub state: Option<&'static str>,
    pub tone: BadgeTone,
    pub timing: Option<String>,
    pub absolute: Option<String>,
}

fn step_duration(node: &FlowNodeExecution, now_seconds: i64) -> Option<String> {
    let started = node.started_at_ms? / MILLIS_PER_SECOND;
    let end = node.finished_at_ms.map_or(now_seconds, |finished| finished / MILLIS_PER_SECOND);
    Some(elapsed_label(end.saturating_sub(started).max(0)))
}

pub fn execution_step_rows(execution: &FlowExecution, now_seconds: i64) -> Vec<TimelineRow> {
    execution
        .nodes
        .iter()
        .map(|node| TimelineRow {
            label: node_label(&execution.definition, &node.node_id)
                .map_or_else(|| node.node_id.clone(), str::to_owned),
            state: Some(node_state_label(node.state)),
            tone: node_state_tone(node.state),
            timing: step_duration(node, now_seconds),
            absolute: None,
        })
        .collect()
}

fn run_role_label(role: FlowNodeRunRole) -> &'static str {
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
            let step = node_label(&execution.definition, &node.node_id)
                .map_or_else(|| node.node_id.clone(), str::to_owned);
            node.runs.iter().map(move |run| ExecutionRunLink {
                run_id: run.run_id.clone(),
                label: [step.as_str(), run_role_label(run.role)].join(copy::DOT_SEPARATOR),
            })
        })
        .collect()
}

pub fn execution_output_lines(execution: &FlowExecution, now_seconds: i64) -> Vec<String> {
    let lines = execution_event_lines(execution, now_seconds);
    let skipped = lines.len().saturating_sub(OUTPUT_EXCERPT_LINES);
    lines.into_iter().skip(skipped).collect()
}

fn execution_row(execution: &FlowExecution, selected: bool, now_seconds: i64) -> ExecutionRow {
    let started = run_started_label(execution.created_at_ms, now_seconds);
    let duration = run_duration_label(execution, now_seconds);
    ExecutionRow {
        id: execution.id.clone(),
        short_id: execution.id.chars().take(SHORT_RUN_ID_CHARS).collect(),
        status: execution_state_label(execution.state),
        tone: execution_tone(execution.state),
        title: execution.package.title.clone(),
        subtitle: node_label(&execution.definition, &execution.current_node_id).map(str::to_owned),
        meta: [started.as_str(), duration.as_str()].join(copy::DOT_SEPARATOR),
        branch: execution.package.target_branch.clone(),
        started,
        duration,
        selected,
    }
}

pub fn execution_detail_rows(execution: &FlowExecution, now_seconds: i64) -> Vec<FlowDetailRow> {
    vec![
        FlowDetailRow::new(copy::FLOW_RUN_DETAIL_PACKAGE, escape_control(&execution.package.title)),
        FlowDetailRow::new(
            copy::FLOW_RUN_DETAIL_VERSION,
            copy::flow_version_saved(execution.version),
        ),
        FlowDetailRow::new(copy::FLOW_RUN_DETAIL_BRANCH, execution.package.target_branch.clone()),
        FlowDetailRow::new(
            copy::FLOW_RUN_DETAIL_STARTED,
            run_started_label(execution.created_at_ms, now_seconds),
        ),
        FlowDetailRow::new(
            copy::FLOW_RUN_DETAIL_DURATION,
            run_duration_label(execution, now_seconds),
        ),
    ]
}

pub fn execution_event_lines(execution: &FlowExecution, now_seconds: i64) -> Vec<String> {
    execution
        .events
        .iter()
        .map(|event| {
            let mut parts = vec![event.sequence.to_string()];
            parts.extend(node_label(&execution.definition, &event.node_id).map(str::to_owned));
            parts.push(node_state_label(event.state).to_owned());
            parts.push(copy::flow_event_attempt(event.attempt));
            parts.push(run_started_label(event.at_ms, now_seconds));
            parts.extend(event.outcome.as_deref().map(copy::flow_event_outcome));
            parts.join(copy::DOT_SEPARATOR)
        })
        .collect()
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
    filter: RunFilter,
    executions: Vec<FlowExecution>,
    selected: Option<String>,
    step: Option<String>,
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

    pub fn filter(&self) -> RunFilter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: RunFilter) {
        self.filter = filter;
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

    pub fn count(&self) -> usize {
        self.executions.len()
    }

    pub fn execution(&self, id: &str) -> Option<&FlowExecution> {
        self.executions.iter().find(|execution| execution.id == id)
    }

    pub fn set_executions(&mut self, executions: Vec<FlowExecution>) {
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

    pub fn row_of(&self, execution: &FlowExecution, now_seconds: i64) -> ExecutionRow {
        execution_row(
            execution,
            self.selected.as_deref() == Some(execution.id.as_str()),
            now_seconds,
        )
    }

    pub fn rows(&self, now_seconds: i64) -> Vec<ExecutionRow> {
        self.visible().into_iter().map(|execution| self.row_of(execution, now_seconds)).collect()
    }

    pub fn rail_order(&self) -> Vec<&FlowExecution> {
        let mut order: Vec<&FlowExecution> = self.executions.iter().collect();
        order.sort_by_key(|execution| execution_tone(execution.state) != BadgeTone::Warning);
        order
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
        }
    }

    pub fn step(&self) -> Option<&str> {
        let step = self.step.as_deref()?;
        self.selected()?.definition.nodes.iter().any(|node| node.id == step).then_some(step)
    }

    pub fn select_step(&mut self, id: String) {
        self.step = if self.step() == Some(id.as_str()) { None } else { Some(id) };
    }

    pub fn apply_execution(&mut self, execution: FlowExecution) {
        if let Some(known) = self.executions.iter_mut().find(|known| known.id == execution.id) {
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
        self.executions.retain(|existing| existing.id != execution.id);
        self.executions.insert(0, execution);
        self.loaded = true;
    }
}

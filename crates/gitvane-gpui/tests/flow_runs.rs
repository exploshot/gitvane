use gitvane_gpui::model::{
    DecisionGate, DecisionRequest, FlowDecision, FlowLibraryModel, FlowTab, RunFilter,
    execution_detail_rows, execution_event_lines,
};
use shared_types::flow::{
    FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowNodeState, FlowPackage,
};
use workspace_runtime::{flow_execution, flows};

const FLOW_ID: &str = "11111111111111111111111111111111";
const OTHER_FLOW_ID: &str = "22222222222222222222222222222222";
const STATE_COUNT: usize = 10;
const FAILED_COUNT: usize = 4;
const COMPLETED_COUNT: usize = 1;
const RUNNING_COUNT: usize = 5;
const TWO_MINUTES_MS: i64 = 120_000;
const TWO_HOURS_SECONDS: i64 = 7_200;

const EVERY_STATE: [FlowExecutionState; STATE_COUNT] = [
    FlowExecutionState::Running,
    FlowExecutionState::Interrupted,
    FlowExecutionState::WaitingReview,
    FlowExecutionState::WaitingDelivery,
    FlowExecutionState::WaitingGateRetry,
    FlowExecutionState::Completed,
    FlowExecutionState::Rejected,
    FlowExecutionState::Stopped,
    FlowExecutionState::NeedsAttention,
    FlowExecutionState::Unavailable,
];

fn execution(id: &str, flow_id: &str, state: FlowExecutionState) -> FlowExecution {
    let mut execution = flow_execution::start(
        flow_id.to_owned(),
        1,
        flows::built_in_definition(),
        FlowPackage {
            repository_path: "/workspace/repository".to_owned(),
            title: format!("Package {id}"),
            brief: "Implement".to_owned(),
            target_branch: "refs/heads/main".to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        0,
    )
    .expect("execution");
    execution.id = id.to_owned();
    execution.flow_id = flow_id.to_owned();
    execution.state = state;
    execution.updated_at_ms = TWO_MINUTES_MS;
    execution
}

fn selected_model(executions: Vec<FlowExecution>) -> FlowLibraryModel {
    let mut model = FlowLibraryModel::default();
    model.select(FLOW_ID.to_owned());
    model.apply_executions(FLOW_ID, executions);
    model
}

#[test]
fn filters_partition_every_execution_state() {
    let counts: Vec<usize> = [RunFilter::Running, RunFilter::Completed, RunFilter::Failed]
        .into_iter()
        .map(|filter| EVERY_STATE.iter().filter(|state| filter.admits(**state)).count())
        .collect();
    assert_eq!(counts, [RUNNING_COUNT, COMPLETED_COUNT, FAILED_COUNT]);
    assert_eq!(counts.iter().sum::<usize>(), STATE_COUNT);
    assert_eq!(
        EVERY_STATE.iter().filter(|state| RunFilter::All.admits(**state)).count(),
        STATE_COUNT
    );
}

#[test]
fn rows_show_status_title_subtitle_and_meta() {
    let model = selected_model(vec![execution("a", FLOW_ID, FlowExecutionState::Completed)]);
    let rows = model.runs().rows(TWO_HOURS_SECONDS);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.status, "Completed");
    assert_eq!(row.title, "Package a");
    assert!(row.subtitle.as_deref().is_some_and(|label| !label.is_empty()));
    assert_eq!(row.meta, "2h ago · 2m");
    assert!(row.selected);
}

#[test]
fn filter_narrows_the_visible_rows() {
    let mut model = selected_model(
        EVERY_STATE
            .iter()
            .enumerate()
            .map(|(index, state)| execution(&index.to_string(), FLOW_ID, *state))
            .collect(),
    );
    assert_eq!(model.runs().rows(0).len(), STATE_COUNT);
    model.set_run_filter(RunFilter::Failed);
    assert_eq!(model.runs().rows(0).len(), FAILED_COUNT);
}

#[test]
fn first_execution_is_selected_and_kept_across_reloads() {
    let mut model = selected_model(vec![
        execution("a", FLOW_ID, FlowExecutionState::Running),
        execution("b", FLOW_ID, FlowExecutionState::Completed),
    ]);
    assert_eq!(model.runs().selected_id(), Some("a"));
    model.select_execution("b");
    model.apply_executions(
        FLOW_ID,
        vec![
            execution("a", FLOW_ID, FlowExecutionState::Running),
            execution("b", FLOW_ID, FlowExecutionState::Completed),
        ],
    );
    assert_eq!(model.runs().selected_id(), Some("b"));
}

#[test]
fn started_execution_switches_to_runs_with_the_new_execution_selected() {
    let mut model = selected_model(vec![execution("a", FLOW_ID, FlowExecutionState::Completed)]);
    model.set_run_filter(RunFilter::Failed);
    assert_eq!(model.runs().tab(), FlowTab::Designer);
    model.show_started(execution("fresh", FLOW_ID, FlowExecutionState::Running));
    assert_eq!(model.runs().tab(), FlowTab::Runs);
    assert_eq!(model.runs().filter(), RunFilter::All);
    assert_eq!(model.runs().selected_id(), Some("fresh"));
    let rows = model.runs().rows(0);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "fresh");
}

#[test]
fn executions_of_another_flow_are_ignored() {
    let mut model = selected_model(vec![execution("a", FLOW_ID, FlowExecutionState::Running)]);
    model.apply_executions(
        OTHER_FLOW_ID,
        vec![execution("x", OTHER_FLOW_ID, FlowExecutionState::Running)],
    );
    model.show_started(execution("y", OTHER_FLOW_ID, FlowExecutionState::Running));
    assert_eq!(model.runs().count(), 1);
    assert_eq!(model.runs().selected_id(), Some("a"));
}

#[test]
fn details_list_package_version_branch_started_and_duration() {
    let mut record = execution("a", FLOW_ID, FlowExecutionState::Completed);
    record.events.push(FlowExecutionEvent {
        sequence: 0,
        node_id: record.current_node_id.clone(),
        state: FlowNodeState::Completed,
        outcome: Some("approved".to_owned()),
        refusal: None,
        attempt: 1,
        at_ms: 0,
    });
    let label = record
        .definition
        .nodes
        .iter()
        .find(|node| node.id == record.current_node_id)
        .map(|node| node.label.clone())
        .expect("current node");
    let rows = execution_detail_rows(&record, TWO_HOURS_SECONDS);
    let labels: Vec<&str> = rows.iter().map(|row| row.label).collect();
    assert_eq!(
        labels,
        ["Package title", "Version details", "Target branch", "Started", "Duration"]
    );
    assert_eq!(rows[1].value, "Saved version 1");
    assert_eq!(rows[4].value, "2m");
    assert_eq!(
        execution_event_lines(&record, TWO_HOURS_SECONDS),
        [format!("0 · {label} · Completed · Attempt 1 · 2h ago · Outcome Approved")]
    );
}

#[test]
fn a_decision_is_sent_once_and_only_for_the_shown_revision() {
    let waiting = execution("run", FLOW_ID, FlowExecutionState::WaitingReview);
    let revision = waiting.revision;
    let mut model = selected_model(vec![waiting.clone()]);
    let shown = DecisionRequest {
        execution_id: "run".to_owned(),
        revision,
        decision: FlowDecision::Approve,
    };
    let other = DecisionRequest { execution_id: "other".to_owned(), ..shown.clone() };
    assert_eq!(model.request_decision(other), DecisionGate::Stale);
    assert_eq!(model.request_decision(shown.clone()), DecisionGate::Send(shown.clone()));
    assert_eq!(model.request_decision(shown.clone()), DecisionGate::Ignored);
    model.settle_decision("run");
    let reject = DecisionRequest { decision: FlowDecision::Reject, ..shown };
    assert_eq!(model.request_decision(reject), DecisionGate::Ignored);
    model.apply_execution(FlowExecution { revision: revision + 1, ..waiting });
    assert_eq!(model.confirm_decision(), DecisionGate::Stale);
}

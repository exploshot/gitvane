use gitvane_gpui::model::{DecisionGate, DecisionRequest, FlowDecision, FlowLibraryModel};
use shared_types::flow::{FlowExecution, FlowExecutionState, FlowPackage};
use workspace_runtime::{flow_execution, flows};

const FLOW_ID: &str = "11111111111111111111111111111111";
const TWO_MINUTES_MS: i64 = 120_000;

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

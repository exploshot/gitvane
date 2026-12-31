use std::path::PathBuf;
use std::sync::Arc;

use crate::git_fixture::git;
use gitvane_gpui::agent_run_backend::AgentRunBackend;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ChecksField, ChecksForm, DecisionGate, DecisionRequest, FlowDecision, FlowLibraryModel,
    ReleaseSubject, RepositoryChoice, RunAnswer, allowed_flow_decisions, execution_state_label,
    failure_reason, gate_reasons, review_answers, run_events,
};
use shared_types::flow::{
    FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowNodeState, FlowPackage,
};
use shared_types::release_flow::{
    ReleaseEffect, ReleasePlan, ReleasePreview, ReleaseResult, ReleaseRun,
};
use workspace_runtime::{flow_execution, flows};

const FLOW_ID: &str = "11111111111111111111111111111111";
const TWO_MINUTES_MS: i64 = 120_000;

fn execution(id: &str, flow_id: &str, state: FlowExecutionState) -> FlowExecution {
    let mut execution = flow_execution::start(
        flow_id.to_owned(),
        flows::BUILTIN_FLOW_VERSION,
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

fn released(results: Vec<ReleaseEffect>) -> FlowExecution {
    let mut execution = execution("1", FLOW_ID, FlowExecutionState::Unavailable);
    execution.release = Some(Box::new(ReleaseRun {
        tag_name: Some("v1".to_owned()),
        approvals: Vec::new(),
        results: results
            .into_iter()
            .map(|effect| ReleaseResult { node_id: "step".to_owned(), at_ms: 0, effect })
            .collect(),
    }));
    execution
}

fn attempted(reference: &str) -> ReleaseEffect {
    ReleaseEffect::PushUnknown {
        remote: "origin".to_owned(),
        ref_name: reference.to_owned(),
        after: Some("bbbbbbbbbb".to_owned()),
    }
}

#[test]
fn stopping_an_open_release_names_what_was_done_and_offers_the_local_part_back() {
    let mut model = selected_model(vec![released(vec![
        ReleaseEffect::Promoted {
            target_ref: "refs/heads/release".to_owned(),
            before: Some("aaaaaaaaaa".to_owned()),
            after: "bbbbbbbbbb".to_owned(),
        },
        ReleaseEffect::Tagged {
            name: "v1".to_owned(),
            object: "cccccccccc".to_owned(),
            target: "bbbbbbbbbb".to_owned(),
            created: true,
        },
        attempted("refs/heads/release"),
        ReleaseEffect::Pushed {
            remote: "origin".to_owned(),
            ref_name: "refs/heads/release".to_owned(),
            before: None,
            after: "bbbbbbbbbb".to_owned(),
            found_done: false,
        },
        attempted("refs/tags/v1"),
        ReleaseEffect::PushRefused {
            remote: "origin".to_owned(),
            ref_name: "refs/tags/v1".to_owned(),
            detail: "protected".to_owned(),
        },
    ])]);
    model.continue_release("1");
    model.ask_release_stop().expect("stop");
    let stop = model.release.stopping().expect("asked");
    assert_eq!(stop.done.len(), 3);
    assert_eq!(stop.put_back, vec!["Remove the local tag v1".to_owned()]);
    assert!(stop.pushed);
    let request = model.release.begin_stop(true).expect("request");
    assert_eq!((request.id.as_str(), request.put_back), ("1", true));
    assert!(model.release.is_open());
}

#[test]
fn a_preview_of_another_tag_is_dropped_and_asked_again() {
    let mut model = FlowLibraryModel::default();
    let path = PathBuf::from("/workspace/repository");
    model.set_repositories(vec![RepositoryChoice { path, label: "repository".to_owned() }], None);
    model.open_release(ReleaseSubject::New { flow_id: FLOW_ID.to_owned(), version: 1 });
    model.release.set_tag("v1".to_owned());
    let asked = model.release.begin_load().expect("asked");
    model.release.set_tag("v2".to_owned());
    let preview = ReleasePreview {
        plan: ReleasePlan { steps: Vec::new() },
        blocks: Vec::new(),
        notices: Vec::new(),
        commits: Vec::new(),
        suggested_tag: None,
    };
    assert!(model.receive_release_preview(&asked, preview, "digest".to_owned()));
    assert!(!model.release.can_approve());
    let again = model.release.begin_load().expect("asked again");
    assert_eq!(again.tag_name.as_deref(), Some("v2"));
}

#[test]
fn a_release_without_a_repository_asks_for_one() {
    let mut model = FlowLibraryModel::default();
    model.open_release(ReleaseSubject::New { flow_id: FLOW_ID.to_owned(), version: 1 });
    assert!(model.release.is_open());
    assert_eq!(model.release.path(), None);
    assert!(model.release.begin_load().is_none());
}

#[test]
fn a_step_is_one_row_with_its_final_state() {
    let mut run = execution("one", "flow", FlowExecutionState::Unavailable);
    run.events = [(FlowNodeState::Running, 0), (FlowNodeState::Failed, 3_000)]
        .into_iter()
        .zip(1..)
        .map(|((state, at_ms), sequence)| FlowExecutionEvent {
            sequence,
            node_id: run.current_node_id.clone(),
            state,
            outcome: None,
            refusal: None,
            attempt: 1,
            at_ms,
        })
        .collect();
    assert_eq!(run_events(&run).len(), 1);
    assert!(!allowed_flow_decisions(&run).contains(&FlowDecision::Stop));
}

#[test]
fn a_flow_waiting_after_its_checks_offers_a_decision_that_says_what_happens() {
    let cases = [
        (FlowExecutionState::WaitingDelivery, copy::FLOW_DECISION_MERGE),
        (FlowExecutionState::WaitingGateRetry, copy::FLOW_DECISION_RETRY_CHECKS),
    ];
    for (state, label) in cases {
        let decisions = allowed_flow_decisions(&execution("run", FLOW_ID, state));
        assert!(decisions.contains(&FlowDecision::Approve));
        assert!(decisions.contains(&FlowDecision::Reject));
        assert_eq!(FlowDecision::Approve.label_in(state), label);
    }
}

#[test]
fn the_decision_says_why_the_checks_did_not_pass() {
    let gated = |result: &str| {
        let mut run = execution("run", FLOW_ID, FlowExecutionState::WaitingGateRetry);
        let node = run
            .nodes
            .iter_mut()
            .find(|node| node.node_id == run.current_node_id)
            .expect("current node");
        node.gate_results.push(result.to_owned());
        gate_reasons(&run)
    };
    let mut unchecked = execution("run", FLOW_ID, FlowExecutionState::WaitingGateRetry);
    for node in &mut unchecked.nodes {
        node.gate_results.push("not run".to_owned());
    }
    assert_eq!(execution_state_label(&unchecked), copy::FLOW_RUN_STATE_NO_CHECKS.as_str());
    assert_eq!(gated("not run"), [copy::FLOW_NO_CHECKS_SET_UP]);
    assert_eq!(gated("not run\nnot run"), [copy::FLOW_NO_CHECKS_SET_UP]);
    assert_eq!(
        gated("red: test\ntest: failed with exit code 1"),
        ["test: failed with exit code 1"]
    );
    assert_eq!(gated("the check VM is unavailable"), ["the check VM is unavailable"]);
}

#[test]
fn a_review_answer_is_read_as_a_report_and_anything_else_stays_text() {
    let report = serde_json::json!({
        "runId": "0".repeat(32),
        "sourceRevisionOid": "1".repeat(40),
        "dependencyAudit": "no new dependencies",
        "apiAudit": "no API change",
        "suggestions": []
    });
    let answers = review_answers(&format!("accepted: {report}"));
    assert!(matches!(
        answers.as_slice(),
        [RunAnswer::Report(read)] if read.api_audit == "no API change"
    ));
    assert_eq!(review_answers("looks fine"), [RunAnswer::Text("looks fine".to_owned())]);
}

#[test]
fn an_older_reading_never_replaces_what_the_page_already_shows() {
    let older = execution("run", FLOW_ID, FlowExecutionState::Running);
    let mut newer = older.clone();
    newer.state = FlowExecutionState::WaitingDelivery;
    newer.revision += 1;
    let mut model = selected_model(vec![newer]);

    model.apply_executions(FLOW_ID, vec![older.clone()]);
    model.apply_execution(older);

    let shown = model.runs().selected().expect("selected");
    assert_eq!(shown.state, FlowExecutionState::WaitingDelivery);
}

#[test]
fn a_failed_step_says_why_and_a_merge_that_was_approved_can_be_resumed() {
    const REASON: &str =
        "commit failed: configure valid user.name and user.email before committing";
    let mut run = execution("run", FLOW_ID, FlowExecutionState::Unavailable);
    run.current_node_id = "integrate".to_owned();
    for (sequence, (state, outcome)) in (1..).zip([
        (FlowNodeState::Waiting, "passed"),
        (FlowNodeState::Waiting, "approved"),
        (FlowNodeState::Failed, REASON),
    ]) {
        run.events.push(FlowExecutionEvent {
            sequence,
            node_id: "integrate".to_owned(),
            state,
            outcome: Some(outcome.to_owned()),
            refusal: None,
            attempt: 1,
            at_ms: 0,
        });
    }

    assert_eq!(failure_reason(&run).as_deref(), Some(REASON));
    assert!(allowed_flow_decisions(&run).contains(&FlowDecision::Resume));
    let model = selected_model(vec![run]);
    let rows = model.runs().rows(0);
    assert!(rows[0].step.as_ref().is_some_and(|step| step.ends_with(REASON)));
}

#[tokio::test]
async fn a_check_saved_from_the_form_is_stored_as_a_shell_command() {
    let directory = tempfile::tempdir().expect("scratch directory");
    let repository = tempfile::tempdir().expect("repository directory");
    git(repository.path(), &["init", "--quiet"]);
    let path = repository.path().to_str().expect("repository path").to_owned();
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let backend = AgentRunBackend::new(tokio::runtime::Handle::current(), store, None);
    let mut form = ChecksForm::new(path.clone());
    form.type_text(ChecksField::Name, "tests".to_owned());
    form.type_text(ChecksField::Command, "make test".to_owned());

    let definition = form.definition().expect("a complete form");
    let stored = backend.save_local_check(path, definition).await.expect("saved check");

    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].program, "sh");
    assert_eq!(stored[0].args, ["-c", "make test"]);
    assert_eq!(stored[0].timeout_secs, 300);
}

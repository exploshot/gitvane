use gitvane_gpui::copy;
use gitvane_gpui::model::{AgentRunsModel, RunAnswer, usage_view};
use shared_types::agent_history::{AgentArtifact, AgentRunDetail};
use shared_types::agent_runtime::{RunAttempt, RunKind};
use shared_types::repository_insights::{AgentTypeRunStats, RepositoryAgentRunStats};
use shared_types::{AgentRunId, RunState, RunStepKind};

use crate::support;

const RUN_BYTE: u8 = 7;

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_BYTE; 16])
}

fn page(sequences: &[u64], next_step_sequence: Option<u64>) -> AgentRunDetail {
    let step = |sequence| support::run_step(run_id(), sequence, RunStepKind::Execution);
    let steps = sequences.iter().copied().map(step).collect();
    AgentRunDetail { next_step_sequence, ..support::run_detail(run_id(), RunState::Running, steps) }
}

fn first_page_loaded() -> AgentRunsModel {
    let mut model = AgentRunsModel::default();
    model.select(run_id());
    model.apply_detail(page(&[1, 2], Some(2)));
    model
}

#[test]
fn a_run_refresh_keeps_the_history_pages_already_loaded() {
    let mut model = first_page_loaded();
    let request = model.history_request().expect("more history");
    model.apply_history(&request, page(&[3, 4], None));

    model.apply_detail(page(&[1, 2], Some(2)));

    assert_eq!(model.history_notices(), [copy::agent_runs_partial_steps(4)]);
    assert_eq!(model.history_request().and_then(|request| request.1), Some(4));
}

#[test]
fn a_history_page_for_outdated_cursors_is_not_appended() {
    let mut model = first_page_loaded();
    let request = model.history_request().expect("more history");
    model.apply_history(&request, page(&[3], Some(3)));

    model.apply_history(&request, page(&[3], Some(3)));

    assert_eq!(model.history_notices(), [copy::agent_runs_partial_steps(3)]);
}

#[test]
fn a_run_with_stored_output_only_shows_its_answer() {
    let mut model = AgentRunsModel::default();
    model.select(run_id());
    let mut detail = page(&[1], None);
    detail.run.state = RunState::Idle;
    model.apply_detail(detail);
    assert!(model.answer_pending());

    model.apply_output_text(run_id(), "The sum is correct now.");

    assert!(!model.answer_pending());
    let answer = RunAnswer::Text("The sum is correct now.".to_owned());
    assert_eq!(model.answer(), Some(&answer));
    let shown = model.log_content().lines;
    assert!(shown.iter().any(|line| line.as_ref() == "The sum is correct now."), "{shown:?}");
}

#[test]
fn a_later_turn_does_not_replace_the_first_result() {
    let mut model = AgentRunsModel::default();
    model.select(run_id());
    let mut first = support::run_step(run_id(), 1, RunStepKind::GuestExit);
    first.run_state = RunState::Idle;
    let mut detail = support::run_detail(run_id(), RunState::Idle, vec![first]);
    detail.run.attempt = RunAttempt::new(2);
    detail.artifacts = vec![AgentArtifact {
        id: "first".to_owned(),
        run_id: run_id(),
        kind: "run-output-1-final".to_owned(),
        step_sequence: None,
        sha256_hex: String::new(),
        size_bytes: 1,
        created_at_ms: 0,
        expires_at_ms: None,
    }];
    model.apply_detail(detail);
    model.apply_output_text(run_id(), "The inbox is empty.");

    assert_eq!(model.request_first_result(), Some((run_id(), "first".to_owned())));
    model.release_first_result(run_id());
    assert_eq!(model.request_first_result(), Some((run_id(), "first".to_owned())));
    model.apply_first_result(run_id(), "Committed five files.");

    assert_eq!(model.answer(), Some(&RunAnswer::Text("Committed five files.".to_owned())));
    assert_eq!(model.later_answer(), Some(&RunAnswer::Text("The inbox is empty.".to_owned())));
    assert_eq!(model.request_first_result(), None);
}

#[test]
fn a_cancelled_run_is_neither_a_success_nor_a_failure() {
    let mut model = AgentRunsModel::default();
    model.apply_stats(vec![RepositoryAgentRunStats {
        repository_id: "repository".to_owned(),
        by_agent_type: vec![AgentTypeRunStats {
            kind: RunKind::Author,
            run_count: 5,
            completed_count: 1,
            failed_count: 1,
            cancelled_count: 3,
            active_count: 0,
            total_duration_ms: 0,
            measured_duration_count: 0,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cache_creation_input_tokens: None,
            measured_usage_count: 0,
            cost_micros_usd: None,
            measured_cost_count: 0,
            subscription_run_count: 0,
        }],
        by_agent: Vec::new(),
    }]);

    let usage = usage_view(&model).expect("usage");

    assert_eq!(usage.kinds[0][2], copy::percent_label(50));
}

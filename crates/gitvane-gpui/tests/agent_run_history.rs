use gitvane_gpui::copy;
use gitvane_gpui::model::{AgentRunsModel, RunAnswer};
use shared_types::agent_history::{AgentHistoryWorktreeAvailability, AgentRunDetail};
use shared_types::agent_run_metrics::{AgentRunMetrics, RunProgress, RunTokenUsage};
use shared_types::agent_runtime::{
    AgentRunStep, IsolationClass, RunAttempt, RunGroupId, WorktreeDisposition,
};
use shared_types::{AgentRun, AgentRunId, RunKind, RunState, RunStepKind, RunStepState};

const RUN_BYTE: u8 = 7;

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_BYTE; 16])
}

fn step(sequence: u64) -> AgentRunStep {
    AgentRunStep {
        run_id: run_id(),
        sequence,
        event_sequence: sequence,
        attempt: RunAttempt::new(1),
        revision: sequence,
        run_state: RunState::Running,
        kind: RunStepKind::Execution,
        state: RunStepState::Succeeded,
        started_at_ms: 0,
        finished_at_ms: Some(0),
        failure: None,
    }
}

fn page(sequences: &[u64], next_step_sequence: Option<u64>) -> AgentRunDetail {
    AgentRunDetail {
        run: AgentRun {
            run_id: run_id(),
            run_group_id: RunGroupId::new("group".to_owned()).expect("run group id"),
            repository_id: "/workspace/repository".to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Author,
            state: RunState::Running,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(1),
            revision: 1,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        repository_conflict_run_id: None,
        queue_wait: None,
        user_layer: None,
        worktree_availability: AgentHistoryWorktreeAvailability::None,
        steps: sequences.iter().copied().map(step).collect(),
        metrics: AgentRunMetrics {
            progress: RunProgress::Unknown,
            tokens: RunTokenUsage::NotReported,
        },
        artifacts: Vec::new(),
        next_step_sequence,
        next_artifact_id: None,
        egress_denials: Vec::new(),
        egress_denial_overflow: 0,
        egress_allowed: Vec::new(),
        egress_allowed_overflow: 0,
    }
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

use gitvane_gpui::model::{
    ActivityKind, AgentWork, ChangesTarget, RunControl, activity_rows, changes_target,
    cli_exit_reason, run_controls,
};
use shared_types::DiffFileStatus;
use shared_types::agent_history::{AgentEgressDenial, AgentRunDetail};
use shared_types::agent_run_changes::{
    AgentRunChangeSet, AgentRunChangedCommit, AgentRunChangedFile,
};
use shared_types::agent_runtime::{AgentRunStep, RunAttempt, RunFailure};
use shared_types::agent_tooling::{
    ToolCallRecord, ToolCallRecordInput, ToolDecision, ToolDecisionSource,
};
use shared_types::microvm::EgressDenyReason;
use shared_types::{AgentRunId, RunKind, RunState, RunStepKind, RunStepState};

use crate::support;

const RUN_BYTE: u8 = 9;
const REFUSALS_PER_HOST: u64 = 3;
const DIGEST_CHARS: usize = 64;
const PREPARING_MS: i64 = 3_000;
const CONTINUED_AT_MS: i64 = 5_520_000;

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_BYTE; 16])
}

fn step(sequence: u64, kind: RunStepKind) -> AgentRunStep {
    support::run_step(run_id(), sequence, kind)
}

fn call(sequence: u64, decision: ToolDecision) -> ToolCallRecord {
    ToolCallRecord::new(ToolCallRecordInput {
        run_id: run_id(),
        fence: 1,
        sequence,
        server: "gitvane".to_owned(),
        tool: "push".to_owned(),
        decision,
        argument_sha256: "a".repeat(DIGEST_CHARS),
        result_sha256: None,
        elapsed_ms: 0,
    })
    .expect("tool call record")
}

fn denial(host: &str) -> AgentEgressDenial {
    AgentEgressDenial {
        host: host.to_owned(),
        port: None,
        reason: EgressDenyReason::HostNotAllowed,
        count: REFUSALS_PER_HOST,
        first_seen_at_ms: 0,
        last_seen_at_ms: 0,
    }
}

fn detail(state: RunState, kinds: &[RunStepKind], hosts: &[&str]) -> AgentRunDetail {
    let steps = (1..).zip(kinds).map(|(sequence, kind)| step(sequence, *kind)).collect();
    AgentRunDetail {
        egress_denials: hosts.iter().copied().map(denial).collect(),
        ..support::run_detail(run_id(), state, steps)
    }
}

fn kinds(detail: &AgentRunDetail) -> Vec<ActivityKind> {
    activity_rows(detail, [], [], &AgentWork::default()).into_iter().map(|row| row.kind).collect()
}

#[test]
fn preparation_steps_and_refused_addresses_fold_into_one_row_each() {
    let steps = [
        RunStepKind::Admission,
        RunStepKind::WorktreeCreate,
        RunStepKind::RunnerStart,
        RunStepKind::EgressDenied,
        RunStepKind::EgressDenied,
    ];
    let detail = detail(RunState::Running, &steps, &["one.example", "two.example"]);

    assert_eq!(kinds(&detail), [ActivityKind::Prepared, ActivityKind::Refused]);
    let rows = activity_rows(&detail, [], [], &AgentWork::default());
    assert!(rows[1].text.starts_with(&(2 * REFUSALS_PER_HOST).to_string()));

    let mut failed = detail;
    failed.steps.truncate(3);
    failed.egress_denials.clear();
    failed.steps[2].state = RunStepState::Failed;
    assert_eq!(kinds(&failed), [ActivityKind::StepFailed]);
}

#[test]
fn the_preparation_time_of_a_continued_attempt_leaves_out_what_came_before_it() {
    let prepared = |steps: &[(RunState, RunStepKind, u64, i64)]| {
        let mut detail = detail(RunState::Running, &[], &[]);
        detail.steps = (1..)
            .zip(steps)
            .map(|(sequence, (run_state, kind, attempt, at_ms))| AgentRunStep {
                run_state: *run_state,
                attempt: RunAttempt::new(*attempt),
                started_at_ms: *at_ms,
                finished_at_ms: Some(*at_ms),
                ..step(sequence, *kind)
            })
            .collect();
        activity_rows(&detail, [], [], &AgentWork::default()).remove(0).text
    };
    let continued = [
        (RunState::Preparing, RunStepKind::Admission, 2, CONTINUED_AT_MS),
        (RunState::Running, RunStepKind::RunnerStart, 2, CONTINUED_AT_MS + PREPARING_MS),
    ];
    let earlier = [
        (RunState::Preparing, RunStepKind::Admission, 1, 0),
        (RunState::Running, RunStepKind::RunnerStart, 1, PREPARING_MS),
        (RunState::Queued, RunStepKind::Admission, 2, PREPARING_MS),
    ];

    assert_eq!(prepared(&[&earlier[..], &continued[..]].concat()), prepared(&continued));
}

#[test]
fn a_refused_address_is_never_reported_as_a_success() {
    let steps = [RunStepKind::EgressDenied, RunStepKind::Execution];
    let detail = detail(RunState::Running, &steps, &["one.example"]);

    assert_eq!(kinds(&detail), [ActivityKind::Refused]);
    let denied = ToolDecision::Denied { source: ToolDecisionSource::Role };
    let calls = [call(1, ToolDecision::Attempted), call(2, denied)];
    let kinds: Vec<ActivityKind> = activity_rows(&detail, &calls, [], &AgentWork::default())
        .into_iter()
        .map(|row| row.kind)
        .collect();
    assert_eq!(kinds, [ActivityKind::Refused, ActivityKind::ToolCall { refused: true }]);
}

#[test]
fn the_reason_of_an_exit_is_the_short_error_as_one_plain_line() {
    let reason = |diagnostic: &str| {
        let failure: RunFailure = serde_json::from_value(serde_json::json!({
            "agentCliExited": {
                "code": 3,
                "diagnostic": diagnostic,
                "stderrTail": "error: something else",
                "relayReason": "eof"
            }
        }))
        .expect("failure");
        cli_exit_reason(&failure)
    };
    let short = "TOOL_ERROR: {\"short_error\":\"Request refused.\\n\\u001f detail\"}";
    let foreign = "API Error: 403 {\"error\":{\"message\":\"Not allowed.\"}}";
    let cut = "TOOL_ERROR: {\"short_error\":\"Request ref";

    assert_eq!(reason(short).as_deref(), Some("Request refused."));
    assert_eq!(reason(foreign).as_deref(), Some("Not allowed."));
    assert_eq!(reason(cut).as_deref(), Some(cut));
}

#[test]
fn one_end_is_one_row() {
    let steps = [RunStepKind::GuestExit, RunStepKind::Reconcile];
    let mut detail = detail(RunState::Failed, &steps, &[]);
    for step in &mut detail.steps {
        step.state = RunStepState::Failed;
    }

    assert_eq!(kinds(&detail), [ActivityKind::Failed]);
}

#[test]
fn a_cancelled_run_ends_with_the_stop() {
    let detail = detail(RunState::Cancelled, &[RunStepKind::Execution], &[]);

    assert_eq!(kinds(&detail), [ActivityKind::Stopped]);
}

#[test]
fn every_run_control_is_offered_in_some_state() {
    let states = [
        RunState::Queued,
        RunState::Running,
        RunState::Idle,
        RunState::Paused,
        RunState::Completed,
        RunState::Failed,
        RunState::Cancelled,
    ];
    let offered: Vec<RunControl> =
        states.into_iter().flat_map(|state| run_controls(state, RunKind::Author)).collect();

    for control in [
        RunControl::Pause,
        RunControl::Resume,
        RunControl::CheckInbox,
        RunControl::Cancel,
        RunControl::RunAgain,
        RunControl::Publish,
        RunControl::Finish,
    ] {
        assert!(offered.contains(&control), "{control:?} is not offered");
    }
}

#[test]
fn an_idle_author_run_offers_its_work_first_and_is_never_cancelled() {
    assert_eq!(
        run_controls(RunState::Idle, RunKind::Author),
        [RunControl::Publish, RunControl::Finish, RunControl::CheckInbox]
    );
}

fn change_set() -> AgentRunChangeSet {
    AgentRunChangeSet {
        start_commit: "start".to_owned(),
        commits: vec![AgentRunChangedCommit {
            oid: "head".to_owned(),
            short_id: "head".to_owned(),
            subject: "Add a file".to_owned(),
            committed_at_ms: 1,
            files: Vec::new(),
            total_files: 0,
        }],
        commits_cut: false,
        files: Vec::new(),
        files_cut: false,
        total_files: 1,
        added: 1,
        removed: 0,
        uncommitted: Some(false),
    }
}

#[test]
fn a_commit_of_the_run_is_a_row_before_the_end() {
    let detail = detail(RunState::Cancelled, &[RunStepKind::Execution], &[]);
    let commits = change_set().commits;
    let kinds: Vec<ActivityKind> =
        activity_rows(&detail, [], [], &AgentWork { commits: &commits, ..AgentWork::default() })
            .into_iter()
            .map(|row| row.kind)
            .collect();

    assert_eq!(kinds, [ActivityKind::Commit, ActivityKind::Stopped]);
}

#[test]
fn each_turn_lists_only_the_files_of_its_own_commit() {
    let detail = detail(RunState::Cancelled, &[RunStepKind::Execution], &[]);
    let file = |path: &str| AgentRunChangedFile {
        path: path.to_owned(),
        status: DiffFileStatus::Modified,
        added: None,
        removed: None,
        binary: false,
    };
    let turn = |path: &str, at_ms| AgentRunChangedCommit {
        files: vec![file(path)],
        total_files: 1,
        committed_at_ms: at_ms,
        ..change_set().commits.remove(0)
    };
    let commits = [turn("one", 1), turn("two", 2)];
    let files = [file("one"), file("two")];
    let worked =
        AgentWork { commits: &commits, files: &files, total_files: 2, ..AgentWork::default() };
    let rows = activity_rows(&detail, [], [], &worked);
    let listed: Vec<&str> = rows
        .iter()
        .filter(|row| row.kind == ActivityKind::File)
        .map(|row| row.text.as_str())
        .collect();

    assert_eq!(listed, ["one", "two"]);
    assert_eq!(rows[1].kind, ActivityKind::File);

    let cut = [AgentRunChangedCommit { files: Vec::new(), total_files: 3, ..turn("one", 1) }];
    let worked = AgentWork { commits: &cut, ..AgentWork::default() };
    let rows = activity_rows(&detail, [], [], &worked);
    assert_eq!(rows.iter().filter(|row| row.kind == ActivityKind::File).count(), 1);
}

#[test]
fn changes_open_in_the_copy_of_the_run_or_between_commits_once_it_is_gone() {
    let set = change_set();
    let path = std::path::PathBuf::from("/workspace/copy");

    assert_eq!(
        changes_target(&set, Some(path.clone())),
        Some(ChangesTarget::Worktree { path, start: "start".to_owned() })
    );
    assert_eq!(
        changes_target(&set, None),
        Some(ChangesTarget::Commits { old: "start".to_owned(), new: "head".to_owned() })
    );
}

#[test]
fn the_preparation_stands_before_tool_rows_that_have_no_time() {
    let steps = [RunStepKind::Admission, RunStepKind::RunnerStart];
    let detail = detail(RunState::Running, &steps, &[]);
    let calls = [call(1, ToolDecision::Denied { source: ToolDecisionSource::Role })];

    let kinds: Vec<ActivityKind> = activity_rows(&detail, &calls, [], &AgentWork::default())
        .into_iter()
        .map(|row| row.kind)
        .collect();

    assert_eq!(kinds, [ActivityKind::Prepared, ActivityKind::ToolCall { refused: true }]);
}

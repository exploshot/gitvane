use serde_json::{Value, json};
use shared_types::{
    AgentRun, AgentRunEvent, AgentRunId, AgentRunInput, AgentRunPage, AgentRunRequest,
    AgentRunStep, AgentWorktreeOwner, BoundedText, IsolationClass, RunAttempt, RunFailure,
    RunGroupId, RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition, WorktreeId,
};

const RUN_HEX: &str = "0123456789abcdef0123456789abcdef";
const WORKTREE_HEX: &str = "fedcba9876543210fedcba9876543210";
fn run_id() -> AgentRunId {
    AgentRunId::try_from(RUN_HEX.to_owned()).unwrap()
}

fn worktree_id() -> WorktreeId {
    WorktreeId::try_from(WORKTREE_HEX.to_owned()).unwrap()
}

fn run() -> AgentRun {
    AgentRun {
        run_id: run_id(),
        run_group_id: RunGroupId::new("group-1".to_owned()).unwrap(),
        repository_id: "directory:1:2".to_owned(),
        display_name: None,
        provider: None,
        ticket_ref: None,
        worktree_id: Some(worktree_id()),
        worktree_path: Some("/repo/.gitvane/run".to_owned()),
        kind: RunKind::Reviewer,
        state: RunState::Running,
        required_isolation: IsolationClass::MicroVm,
        actual_isolation: Some(IsolationClass::MicroVm),
        attempt: RunAttempt::new(1),
        revision: 2,
        disposition: WorktreeDisposition::Active,
        failure: None,
        waiting_reset_at_ms: None,
        created_at_ms: 1_700_000_000_000,
        updated_at_ms: 1_700_000_000_100,
    }
}

#[test]
fn run_id_round_trip_rejects_malformed() {
    let run = run_id();
    let worktree = worktree_id();
    assert_eq!(run.to_hex(), RUN_HEX);
    assert_eq!(worktree.to_hex(), WORKTREE_HEX);
    assert_eq!(run.bytes(), AgentRunId::from_bytes(run.bytes()).bytes());
    assert_eq!(serde_json::to_value(run).unwrap(), json!(RUN_HEX));
    assert_eq!(serde_json::from_value::<AgentRunId>(json!(RUN_HEX)).unwrap(), run);
    assert_eq!(serde_json::from_value::<WorktreeId>(json!(WORKTREE_HEX)).unwrap(), worktree);
    let malformed = [
        "",
        "a",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcdeg",
    ];
    assert!(malformed.contains(&""));
    assert!(malformed.iter().any(|value| value.len() > RUN_HEX.len()));
    let rejected = malformed
        .iter()
        .filter(|value| {
            serde_json::from_value::<AgentRunId>(json!(value)).is_err()
                && serde_json::from_value::<WorktreeId>(json!(value)).is_err()
        })
        .count();
    assert_eq!(rejected, malformed.len());
    assert!(serde_json::from_value::<AgentRunId>(json!(null)).is_err());
    let generated_run = AgentRunId::generate().unwrap();
    let generated_worktree = WorktreeId::generate().unwrap();
    assert_eq!(AgentRunId::try_from(generated_run.to_hex()).unwrap(), generated_run);
    assert_eq!(WorktreeId::try_from(generated_worktree.to_hex()).unwrap(), generated_worktree);
}

#[test]
fn run_request_validates_before_and_during_deserialization() {
    let request = AgentRunRequest::new(
        run_id(),
        "/repo".to_owned(),
        RunKind::LocalTask,
        "PROJ-1426".to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Review the changes".to_owned()).unwrap(), vec![])
            .unwrap(),
    )
    .unwrap();
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["runId"], json!(RUN_HEX));
    assert_eq!(value["requiredIsolation"], json!("microVm"));
    assert_eq!(serde_json::from_value::<AgentRunRequest>(value.clone()).unwrap(), request);
    let mut invalid = Vec::new();
    for (field, replacement) in [
        ("runId", json!("bad")),
        ("repositoryPath", json!("relative/repo")),
        ("repositoryPath", json!("/repo/../other")),
        ("repositoryPath", json!("/".repeat(4_097))),
        ("taskRef", json!(" ")),
        ("taskRef", json!("prompt\nnext")),
        ("taskRef", json!("x".repeat(4_097))),
    ] {
        let mut document = value.clone();
        document[field] = replacement;
        invalid.push(document);
    }
    assert!(invalid.iter().any(|document| document["repositoryPath"] == json!("relative/repo")));
    assert!(invalid.iter().any(|document| document["taskRef"] == json!(" ")));
    assert_eq!(
        invalid
            .iter()
            .filter(
                |document| serde_json::from_value::<AgentRunRequest>((*document).clone()).is_err()
            )
            .count(),
        invalid.len()
    );
    let mut unknown = value;
    unknown["untrusted"] = json!(true);
    assert!(serde_json::from_value::<AgentRunRequest>(unknown).is_err());
    for group in ["", "with space", "../escape", "a\n"] {
        assert!(RunGroupId::new(group.to_owned()).is_err());
    }
    assert!(serde_json::from_value::<RunGroupId>(json!("../escape")).is_err());
    assert!(serde_json::from_value::<RunGroupId>(json!("x".repeat(129))).is_err());
}

#[test]
fn run_dtos_round_trip_with_nested_validated_ids() {
    let row = run();
    let step = AgentRunStep {
        run_id: row.run_id,
        sequence: 1,
        event_sequence: 7,
        attempt: row.attempt,
        revision: row.revision,
        run_state: RunState::Failed,
        kind: RunStepKind::RunnerStart,
        state: RunStepState::Failed,
        started_at_ms: row.created_at_ms,
        finished_at_ms: Some(row.updated_at_ms),
        failure: Some(RunFailure::RunnerFailed),
    };
    let page = AgentRunPage::new(vec![row.clone()], Some("cursor".to_owned())).unwrap();
    let event = AgentRunEvent {
        run_id: row.run_id,
        state: RunState::Failed,
        revision: 2,
        sequence: 7,
        failure: Some(RunFailure::OutputInvalid {
            cause: Box::new(shared_errors::AgentRunOutputInvalidCause::TextBudget),
        }),
    };
    let owner = AgentWorktreeOwner {
        repository_id: row.repository_id.clone(),
        worktree_id: worktree_id(),
        worktree_path: row.worktree_path.clone().unwrap(),
        run_id: row.run_id,
        state: row.state,
    };
    let encoded = [
        serde_json::to_value(&row).unwrap(),
        serde_json::to_value(&step).unwrap(),
        serde_json::to_value(&page).unwrap(),
        serde_json::to_value(&event).unwrap(),
        serde_json::to_value(&owner).unwrap(),
    ];
    let dto_population = encoded.iter().filter(|value| value.is_object()).count();
    assert!(dto_population >= 5);
    assert_eq!(serde_json::from_value::<AgentRun>(encoded[0].clone()).unwrap(), row);
    assert_eq!(serde_json::from_value::<AgentRunStep>(encoded[1].clone()).unwrap(), step);
    assert_eq!(serde_json::from_value::<AgentRunPage>(encoded[2].clone()).unwrap(), page);
    assert_eq!(serde_json::from_value::<AgentRunEvent>(encoded[3].clone()).unwrap(), event);
    assert_eq!(serde_json::from_value::<AgentWorktreeOwner>(encoded[4].clone()).unwrap(), owner);
    let malformed: Vec<Value> = encoded
        .into_iter()
        .enumerate()
        .map(|(index, mut document)| {
            if index == 2 {
                document["rows"][0]["runId"] = json!("bad");
            } else {
                document["runId"] = json!("bad");
            }
            document
        })
        .collect();
    assert_eq!(malformed.len(), dto_population);
    assert!(serde_json::from_value::<AgentRun>(malformed[0].clone()).is_err());
    assert!(serde_json::from_value::<AgentRunStep>(malformed[1].clone()).is_err());
    assert!(serde_json::from_value::<AgentRunPage>(malformed[2].clone()).is_err());
    assert!(serde_json::from_value::<AgentRunEvent>(malformed[3].clone()).is_err());
    assert!(serde_json::from_value::<AgentWorktreeOwner>(malformed[4].clone()).is_err());
}

#[test]
fn invalid_request_failure_keeps_its_site_and_legacy_rows_still_decode() {
    let site = shared_errors::InvalidRequestSite::GuestTaskInputTooLarge;
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::InvalidRequestAt(site));
    let encoded = serde_json::to_value(&failed).expect("typed invalid request failure");
    assert_eq!(encoded["failure"], json!({"invalidRequestAt": "guestTaskInputTooLarge"}));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded invalid request");
    assert_eq!(decoded.failure, Some(RunFailure::InvalidRequestAt(site)));
    let legacy: RunFailure = serde_json::from_value(json!("invalidRequest")).expect("legacy row");
    assert_eq!(legacy, RunFailure::InvalidRequest);
    let sites = shared_errors::InvalidRequestSite::ALL;
    assert!(!sites.is_empty());
    for site in sites {
        let encoded =
            serde_json::to_value(RunFailure::InvalidRequestAt(*site)).expect("site encodes");
        let decoded: RunFailure = serde_json::from_value(encoded).expect("site decodes");
        assert_eq!(decoded, RunFailure::InvalidRequestAt(*site));
    }
}

#[test]
fn cli_stderr_tail_validates_its_boundary_and_rejects_credentials() {
    use shared_types::agent_runtime::{CliStderrTail, MAX_CLI_STDERR_TAIL_BYTES};

    let text = "x".repeat(MAX_CLI_STDERR_TAIL_BYTES);
    let tail = CliStderrTail::try_from(text.clone()).expect("bounded tail");
    assert_eq!(tail.as_str().len(), MAX_CLI_STDERR_TAIL_BYTES);
    assert!(CliStderrTail::try_from(text + "x").is_err());
    assert!(CliStderrTail::try_from("Authorization: Bearer secret".to_owned()).is_err());
    assert!(CliStderrTail::try_from("\u{1b}[31merror".to_owned()).is_err());
}

#[test]
fn the_run_table_permits_exactly_the_known_steps() {
    use RunState::*;
    use RunStepKind::*;
    let states = [
        Queued,
        WaitingForAccount,
        Preparing,
        Running,
        Idle,
        Pausing,
        Paused,
        Cancelling,
        Completed,
        Failed,
        Cancelled,
        RecoveryBlocked,
    ];
    let steps = [
        Admission,
        WorktreeCreate,
        RunnerStart,
        Execution,
        EgressDenied,
        GuestExit,
        OutputArtifact,
        Pause,
        Stop,
        Reconcile,
        WorktreeCleanup,
    ];
    let permitted = |from: RunState, to: RunState| -> Vec<RunStepKind> {
        steps.into_iter().filter(|step| from.permits(*step, to)).collect()
    };
    let total: usize =
        states.iter().flat_map(|from| states.map(|to| permitted(*from, to).len())).sum();

    assert_eq!(total, 212);
    for from in states {
        let over = matches!(from, Completed | Failed | Cancelled);
        let to_failed = if over { 0 } else { steps.len() - 1 };
        if from != Failed {
            assert_eq!(permitted(from, Failed).len(), to_failed, "{from:?}");
        }
        let left = states.into_iter().filter(|to| *to != from && !permitted(from, *to).is_empty());
        assert_eq!(left.count() == 0, over, "{from:?}");
        assert_eq!(permitted(from, from).contains(&WorktreeCleanup), over, "{from:?}");
    }
    assert_eq!(permitted(Queued, Preparing), [Admission]);
    assert_eq!(permitted(Preparing, Running), [RunnerStart]);
    assert_eq!(permitted(Running, Idle), [GuestExit]);
    assert_eq!(permitted(Running, Completed), [GuestExit]);
    assert_eq!(permitted(Idle, Completed), [Reconcile]);
    assert_eq!(permitted(Pausing, Paused), [Pause, Stop]);
    assert_eq!(permitted(Pausing, Cancelling), [Stop]);
    assert_eq!(permitted(Queued, Cancelled), [Stop]);
    assert_eq!(permitted(Cancelling, Cancelled), [Stop, Reconcile]);
    assert_eq!(permitted(Pausing, Cancelled), []);
    assert_eq!(permitted(Queued, Running), []);
}

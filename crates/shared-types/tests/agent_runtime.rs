use std::collections::BTreeSet;

use serde_json::{Value, json};
use shared_errors::{AgentRunError, AgentRunRequestField, Error, InvalidRequestSite};
use shared_types::agent_runtime::{
    CliExitDiagnostic, MAX_AGENT_CONTEXT_REFS, MAX_AGENT_RUN_TEXT_BYTES,
    MAX_CLI_EXIT_DIAGNOSTIC_BYTES, MAX_PAGE_ROWS, RelayEndReason, RelayExitSignal,
};
use shared_types::ipc_refusal::{IpcAgentRunRefusal, IpcRefusal, refusal};
use shared_types::{
    AgentRun, AgentRunEvent, AgentRunId, AgentRunInput, AgentRunPage, AgentRunRequest,
    AgentRunStep, AgentWorktreeOwner, BoundedText, IsolationClass, RunAttempt, RunFailure,
    RunGroupId, RunKind, RunState, RunStepKind, RunStepState, WorktreeDisposition, WorktreeId,
};

const RUN_HEX: &str = "0123456789abcdef0123456789abcdef";
const WORKTREE_HEX: &str = "fedcba9876543210fedcba9876543210";
const LIMIT_ATTEMPTS: u64 = 3;
const DISPLAY_NAME: &str = "Ada Reviewer";
const PROVIDER: &str = "OpenAI";
const TICKET_REF: &str = "NGG-1729";
const AUTHOR_TASK_REF_WITH_NUMBER: &str =
    "author:ec49b7166617d78af738d6ac002b2ef420d3c5b9:microVM smoke run 10";

#[test]
fn author_task_ref_with_number_is_valid_and_invalid_task_ref_names_field() {
    let input =
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).expect("instructions"), vec![])
            .expect("run input");
    let valid = AgentRunRequest::new(
        run_id(),
        "/repo".to_owned(),
        RunKind::Author,
        AUTHOR_TASK_REF_WITH_NUMBER.to_owned(),
        IsolationClass::MicroVm,
        input.clone(),
    )
    .expect("numbered author task reference");
    assert_eq!(valid.task_ref, AUTHOR_TASK_REF_WITH_NUMBER);
    assert!(matches!(
        AgentRunRequest::new(
            run_id(),
            "/repo".to_owned(),
            RunKind::Author,
            " ".to_owned(),
            IsolationClass::MicroVm,
            input,
        ),
        Err(shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::InvalidRequestField {
                field: AgentRunRequestField::TaskRef
            }
        })
    ));
}

#[test]
fn run_origin_metadata_serializes_and_validates() {
    let request = AgentRunRequest::new(
        run_id(),
        "/repo".to_owned(),
        RunKind::LocalTask,
        "task-internal".to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Review".to_owned()).unwrap(), vec![]).unwrap(),
    )
    .unwrap()
    .with_origin(
        Some(DISPLAY_NAME.to_owned()),
        Some(PROVIDER.to_owned()),
        Some(TICKET_REF.to_owned()),
    )
    .unwrap();
    let request_json = serde_json::to_value(&request).unwrap();
    assert_eq!(request_json["displayName"], json!(DISPLAY_NAME));
    assert_eq!(request_json["provider"], json!(PROVIDER));
    assert_eq!(request_json["ticketRef"], json!(TICKET_REF));
    assert_eq!(serde_json::from_value::<AgentRunRequest>(request_json.clone()).unwrap(), request);

    let mut row = run();
    row.display_name = request.display_name.clone();
    row.provider = request.provider.clone();
    row.ticket_ref = request.ticket_ref.clone();
    let row_json = serde_json::to_value(&row).unwrap();
    assert_eq!(row_json["displayName"], json!(DISPLAY_NAME));
    assert_eq!(row_json["provider"], json!(PROVIDER));
    assert_eq!(row_json["ticketRef"], json!(TICKET_REF));
    assert_eq!(serde_json::from_value::<AgentRun>(row_json.clone()).unwrap(), row);

    let mut without_ticket = row_json.clone();
    without_ticket["ticketRef"] = Value::Null;
    assert_eq!(serde_json::from_value::<AgentRun>(without_ticket).unwrap().ticket_ref, None);
    let invalid_fields = [
        ("displayName", json!(" ")),
        ("provider", json!("bad\nprovider")),
        ("ticketRef", json!("x".repeat(4_097))),
    ];
    let field_population =
        invalid_fields.iter().filter(|(field, _)| row_json.get(*field).is_some()).count();
    assert!(field_population > 0);
    for (field, value) in invalid_fields {
        let mut invalid_request = request_json.clone();
        invalid_request[field] = value.clone();
        assert!(serde_json::from_value::<AgentRunRequest>(invalid_request).is_err());
        let mut invalid_run = row_json.clone();
        invalid_run[field] = value;
        assert!(serde_json::from_value::<AgentRun>(invalid_run).is_err());
    }
}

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
fn os_sandbox_run_serializes_its_weaker_isolation_class() {
    let mut sandbox = run();
    sandbox.required_isolation = IsolationClass::OsSandbox;
    sandbox.actual_isolation = Some(IsolationClass::OsSandbox);
    sandbox.validate().expect("valid OS sandbox run");
    let wire = serde_json::to_value(&sandbox).expect("serialized run");
    assert_eq!(wire["requiredIsolation"], json!("osSandbox"));
    assert_eq!(wire["actualIsolation"], json!("osSandbox"));
    assert_eq!(serde_json::from_value::<AgentRun>(wire).expect("round trip"), sandbox);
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
        "NGG-1426".to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Review the changes".to_owned()).unwrap(), vec![])
            .unwrap(),
    )
    .unwrap();
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["runId"], json!(RUN_HEX));
    assert_eq!(value["requiredIsolation"], json!("directProcess"));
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
fn launch_request_names_invalid_task_ref_and_unsupported_kind() {
    let input = AgentRunInput::new(
        BoundedText::new("Review".to_owned()).expect("instructions"),
        Vec::new(),
    )
    .expect("run input");
    let invalid_task_ref = AgentRunRequest::new(
        run_id(),
        "/repo".to_owned(),
        RunKind::LocalTask,
        " ".to_owned(),
        IsolationClass::DirectProcess,
        input.clone(),
    )
    .expect_err("invalid task reference");
    assert!(matches!(
        &invalid_task_ref,
        shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::InvalidRequestField {
                field: AgentRunRequestField::TaskRef
            }
        }
    ));
    assert!(invalid_task_ref.to_string().contains("taskRef"));

    let unsupported_kind = AgentRunRequest::new(
        run_id(),
        "/repo".to_owned(),
        RunKind::UserLayerBuild,
        "task-a".to_owned(),
        IsolationClass::DirectProcess,
        input,
    )
    .expect_err("unsupported run kind");
    assert!(matches!(
        &unsupported_kind,
        shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::InvalidRequest {
                site: shared_errors::InvalidRequestSite::RunKindUnsupported
            }
        }
    ));
    assert!(
        unsupported_kind
            .to_string()
            .contains(shared_errors::InvalidRequestSite::RunKindUnsupported.name())
    );
}

fn assert_invalid_site(error: Error, expected: InvalidRequestSite) {
    assert!(error.to_string().contains(expected.name()));
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::InvalidRequest { site } } if site == expected
    ));
}

#[test]
fn launch_request_names_invalid_repository_origin_and_input() {
    let input = AgentRunInput::new(
        BoundedText::new("Review".to_owned()).expect("instructions"),
        Vec::new(),
    )
    .expect("run input");
    let mut path_cases = 0;
    for path in ["relative/repo", "/repo/../other"] {
        let error = AgentRunRequest::new(
            run_id(),
            path.to_owned(),
            RunKind::LocalTask,
            "task-a".to_owned(),
            IsolationClass::DirectProcess,
            input.clone(),
        )
        .expect_err("invalid repository path");
        assert_invalid_site(error, InvalidRequestSite::RepositoryPathInvalid);
        path_cases += 1;
    }
    assert_eq!(path_cases, 2);

    let request = AgentRunRequest::new(
        run_id(),
        "/repo".to_owned(),
        RunKind::LocalTask,
        "task-a".to_owned(),
        IsolationClass::DirectProcess,
        input,
    )
    .expect("valid request");
    let mut origin_cases = 0;
    for (display_name, provider, ticket_ref, site) in [
        (Some(" ".to_owned()), None, None, InvalidRequestSite::OriginDisplayNameInvalid),
        (None, Some("bad\nprovider".to_owned()), None, InvalidRequestSite::OriginProviderInvalid),
        (None, None, Some(" ".to_owned()), InvalidRequestSite::OriginTicketRefInvalid),
    ] {
        let error = request
            .clone()
            .with_origin(display_name, provider, ticket_ref)
            .expect_err("invalid origin field");
        assert_invalid_site(error, site);
        origin_cases += 1;
    }
    assert_eq!(origin_cases, 3);

    let empty = BoundedText::new(String::new()).expect("bounded empty text");
    assert_invalid_site(
        AgentRunInput::new(empty, Vec::new()).expect_err("empty instructions"),
        InvalidRequestSite::RunInputInstructionsInvalid,
    );
    let reference = shared_types::AgentContextRef::try_from("host:context".to_owned())
        .expect("context reference");
    assert_invalid_site(
        AgentRunInput::new(
            BoundedText::new("Review".to_owned()).expect("instructions"),
            vec![reference; MAX_AGENT_CONTEXT_REFS + 1],
        )
        .expect_err("too many context references"),
        InvalidRequestSite::RunInputContextRefsInvalid,
    );
    assert_invalid_site(
        BoundedText::new("x".repeat(MAX_AGENT_RUN_TEXT_BYTES + 1)).expect_err("oversized run text"),
        InvalidRequestSite::AgentRunTextInvalid,
    );
    assert_invalid_site(
        shared_types::AgentContextRef::try_from("host:".to_owned())
            .expect_err("invalid context reference"),
        InvalidRequestSite::AgentContextRefInvalid,
    );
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
fn waiting_run_ipc_requires_a_positive_reset_time() {
    const RESET_AT_MS: i64 = 1_700_000_100_000;
    let mut waiting = run();
    waiting.state = RunState::WaitingForAccount;
    waiting.waiting_reset_at_ms = Some(RESET_AT_MS);
    let encoded = serde_json::to_value(&waiting).unwrap();
    assert_eq!(encoded["state"], json!("waitingForAccount"));
    assert_eq!(encoded["waitingResetAtMs"], json!(RESET_AT_MS));
    assert_eq!(serde_json::from_value::<AgentRun>(encoded.clone()).unwrap(), waiting);
    let mut missing = encoded.clone();
    missing["waitingResetAtMs"] = Value::Null;
    assert!(serde_json::from_value::<AgentRun>(missing).is_err());
    let mut invalid = encoded;
    invalid["waitingResetAtMs"] = json!(0);
    assert!(serde_json::from_value::<AgentRun>(invalid).is_err());
}

#[test]
fn run_records_reject_unbounded_or_invalid_identity_fields() {
    let value = serde_json::to_value(run()).unwrap();
    let mut invalid = Vec::new();
    for (field, replacement) in [
        ("repositoryId", json!(" ")),
        ("repositoryId", json!("x".repeat(4_097))),
        ("worktreePath", json!("relative/worktree")),
        ("worktreePath", json!("/repo/../escape")),
        ("worktreePath", json!("/repo/\nworktree")),
        ("worktreePath", json!("/".repeat(4_097))),
        ("worktreeId", Value::Null),
        ("actualIsolation", json!("directProcess")),
        ("updatedAtMs", json!(0)),
    ] {
        let mut document = value.clone();
        document[field] = replacement;
        invalid.push(document);
    }
    assert!(!invalid.is_empty());
    assert_eq!(
        invalid
            .iter()
            .filter(|document| serde_json::from_value::<AgentRun>((*document).clone()).is_err())
            .count(),
        invalid.len()
    );
}

#[test]
fn run_page_and_worktree_owner_reject_unbounded_or_invalid_fields() {
    let row = run();
    let page = AgentRunPage::new(vec![row.clone()], Some("cursor".to_owned())).unwrap();
    assert!(AgentRunPage::new(vec![row.clone(); MAX_PAGE_ROWS + 1], None).is_err());
    let page_value = serde_json::to_value(page).unwrap();
    let mut invalid_pages = Vec::new();
    for cursor in [json!(""), json!("has space"), json!("x".repeat(4_097))] {
        let mut document = page_value.clone();
        document["nextCursor"] = cursor;
        invalid_pages.push(document);
    }
    let mut oversized_page = page_value;
    oversized_page["rows"] = json!(vec![row.clone(); 1_001]);
    invalid_pages.push(oversized_page);
    assert!(!invalid_pages.is_empty());
    assert_eq!(
        invalid_pages
            .iter()
            .filter(|document| serde_json::from_value::<AgentRunPage>((*document).clone()).is_err())
            .count(),
        invalid_pages.len()
    );

    let owner = AgentWorktreeOwner {
        repository_id: row.repository_id,
        worktree_id: worktree_id(),
        worktree_path: row.worktree_path.unwrap(),
        run_id: row.run_id,
        state: row.state,
    };
    let owner_value = serde_json::to_value(owner).unwrap();
    let mut invalid_owners = Vec::new();
    for (field, replacement) in [
        ("repositoryId", json!("x".repeat(4_097))),
        ("worktreePath", json!("relative/worktree")),
        ("worktreePath", json!("/repo/../escape")),
    ] {
        let mut document = owner_value.clone();
        document[field] = replacement;
        invalid_owners.push(document);
    }
    assert!(!invalid_owners.is_empty());
    assert_eq!(
        invalid_owners
            .iter()
            .filter(|document| {
                serde_json::from_value::<AgentWorktreeOwner>((*document).clone()).is_err()
            })
            .count(),
        invalid_owners.len()
    );
}

#[test]
fn run_refusal_uses_typed_ipc_reason() {
    let error = shared_errors::Error::invalid_agent_run(
        shared_errors::InvalidRequestSite::AgentRunDtoValidation,
    );
    let value = refusal(&error).unwrap();
    assert_eq!(
        value,
        IpcRefusal::AgentRun { reason: IpcAgentRunRefusal::InvalidRequest, micro_vm_refusal: None }
    );
    assert!(value.matches_code(error.code()));
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        json!({"kind":"agentRun","reason":"invalidRequest"})
    );
    let field_error = shared_errors::Error::AgentRun {
        reason: shared_errors::AgentRunError::InvalidRequestField {
            field: AgentRunRequestField::TaskRef,
        },
    };
    let field_refusal = refusal(&field_error).expect("field refusal");
    assert_eq!(field_error.code(), "agent_run_invalid_request_field");
    assert!(field_error.to_string().contains("taskRef"));
    assert_eq!(
        field_refusal,
        IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::InvalidRequestField,
            micro_vm_refusal: None,
        }
    );
    assert!(field_refusal.matches_code(field_error.code()));
}

#[test]
fn model_required_refusal_uses_typed_ipc_reason() {
    let error =
        shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::ModelRequired };
    let value = refusal(&error).expect("model refusal must be mapped");
    assert_eq!(
        value,
        IpcRefusal::AgentRun { reason: IpcAgentRunRefusal::ModelRequired, micro_vm_refusal: None }
    );
    assert!(value.matches_code(error.code()));
    assert_eq!(
        serde_json::to_value(value).expect("model refusal serializes"),
        json!({"kind":"agentRun","reason":"modelRequired"})
    );
}

#[test]
fn agent_run_refusals_preserve_code() {
    use shared_errors::{AgentRunError, RunHostUnavailableReason};

    let reasons = [
        AgentRunError::InvalidRequest {
            site: shared_errors::InvalidRequestSite::AgentRunDtoValidation,
        },
        AgentRunError::InvalidRequestField { field: AgentRunRequestField::TaskRef },
        AgentRunError::ModelRequired,
        AgentRunError::NotFound { run_id: RUN_HEX.into() },
        AgentRunError::InvalidTransition { from: "queued".into(), to: "running".into() },
        AgentRunError::RevisionConflict { run_id: RUN_HEX.into() },
        AgentRunError::AlreadyAdmitted { run_id: RUN_HEX.into() },
        AgentRunError::StepConflict { run_id: RUN_HEX.into() },
        AgentRunError::Capacity,
        AgentRunError::PoolCooling,
        AgentRunError::PoolNoAccounts,
        AgentRunError::AccountCredentialUnavailable,
        AgentRunError::SubscriptionRefreshFailed,
        AgentRunError::LimitAttemptsExhausted { run_id: RUN_HEX.into(), attempts: LIMIT_ATTEMPTS },
        AgentRunError::PoolBindingCapExceeded { run_id: RUN_HEX.into(), bindings: LIMIT_ATTEMPTS },
        AgentRunError::IsolationUnavailable { required: "microVm".into(), micro_vm_refusal: None },
        AgentRunError::FilteredWorktreeUnavailable { driver: "filter".into(), path_count: 1 },
        AgentRunError::SessionUnavailable { run_id: RUN_HEX.into() },
        AgentRunError::LeaseOccupied { owner: "owner".into(), task_id: "task".into() },
        AgentRunError::LeaseFenced { run_id: RUN_HEX.into(), attempt: 1 },
        AgentRunError::WorktreeChanged { run_id: RUN_HEX.into() },
        AgentRunError::RunnerLost { run_id: RUN_HEX.into() },
        AgentRunError::RunFailed { run_id: RUN_HEX.into(), failure: "runnerFailed".into() },
        AgentRunError::InputUnavailable { run_id: RUN_HEX.into() },
        AgentRunError::ArtifactReferenceRequired { run_id: RUN_HEX.into() },
        AgentRunError::OutputTerminalMissing { run_id: RUN_HEX.into() },
        AgentRunError::NoOutput { run_id: RUN_HEX.into() },
        AgentRunError::OutputInvalid {
            run_id: RUN_HEX.into(),
            cause: Box::new(shared_errors::AgentRunOutputInvalidCause::TextBudget),
        },
        AgentRunError::OutputUnread { run_id: RUN_HEX.into() },
        AgentRunError::OutputRetentionCapacity,
        AgentRunError::StopUnconfirmed { run_id: RUN_HEX.into() },
        AgentRunError::Persistence,
        AgentRunError::RandomUnavailable,
    ];
    let host_reasons = [
        (RunHostUnavailableReason::StoreBusy, "agent_run_host_busy"),
        (RunHostUnavailableReason::Starting, "agent_run_host_starting"),
        (RunHostUnavailableReason::InitializationFailed, "agent_run_host_unavailable"),
    ];
    let mapped_codes: BTreeSet<_> = shared_errors::ERROR_CODES
        .iter()
        .copied()
        .filter(|code| code.starts_with("agent_run_"))
        .collect();
    assert!(!reasons.is_empty());
    assert_eq!(reasons.len() + host_reasons.len(), mapped_codes.len());
    let mut observed_codes = BTreeSet::new();
    let offenders: Vec<_> = reasons
        .into_iter()
        .filter_map(|reason| {
            let error = shared_errors::Error::AgentRun { reason };
            assert!(observed_codes.insert(error.code()));
            let mapped = refusal(&error).expect("agent run refusal must be mapped");
            (!mapped.matches_code(error.code())).then_some(error.code())
        })
        .collect();
    assert!(offenders.is_empty(), "mismatched IPC codes: {offenders:?}");
    for (reason, code) in host_reasons {
        let error = shared_errors::Error::AgentRunHostUnavailable { reason };
        assert_eq!(error.code(), code);
        assert!(refusal(&error).is_none());
        assert!(observed_codes.insert(error.code()));
    }
    assert_eq!(observed_codes, mapped_codes);
}

#[test]
fn source_unavailable_failure_round_trips_as_typed_state() {
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::SourceUnavailable);
    let encoded = serde_json::to_value(&failed).expect("typed failed run");
    assert_eq!(encoded["failure"], json!("sourceUnavailable"));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded failed run");
    assert_eq!(decoded.failure, Some(RunFailure::SourceUnavailable));
}

#[test]
fn parent_flow_ended_failure_round_trips_as_typed_state() {
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::ParentFlowEnded);
    failed.disposition = WorktreeDisposition::RetainedUnknown;
    let encoded = serde_json::to_value(&failed).expect("typed orphaned run");
    assert_eq!(encoded["failure"], json!("parentFlowEnded"));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded orphaned run");
    assert_eq!(decoded, failed);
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
fn validation_failure_keeps_the_original_reason() {
    const REASON: &str = "worker profile contains an invalid environment name";
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::Validation { reason: REASON.to_owned() });
    let encoded = serde_json::to_value(&failed).expect("validation failure serializes");
    assert_eq!(encoded["failure"], json!({"validation": {"reason": REASON}}));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("validation failure decodes");
    assert_eq!(decoded.failure, Some(RunFailure::Validation { reason: REASON.to_owned() }));
}

#[test]
fn cli_exit_failure_round_trips_with_code_diagnostic_and_relay_cause() {
    let diagnostic = CliExitDiagnostic::try_from("workspace routing discovery failed".to_owned())
        .expect("bounded diagnostic");
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::AgentCliExited {
        code: 1,
        diagnostic: Some(diagnostic),
        stderr_tail: Some(
            shared_types::agent_runtime::CliStderrTail::try_from(
                "first stderr line\nlast stderr line".to_owned(),
            )
            .expect("stderr tail"),
        ),
        relay_reason: Some(RelayEndReason::Eof),
    });
    let encoded = serde_json::to_value(&failed).expect("typed CLI failure");
    assert_eq!(encoded["failure"]["agentCliExited"]["code"], 1);
    assert_eq!(
        encoded["failure"]["agentCliExited"]["diagnostic"],
        "workspace routing discovery failed"
    );
    assert_eq!(encoded["failure"]["agentCliExited"]["relayReason"], "eof");
    assert_eq!(
        encoded["failure"]["agentCliExited"]["stderrTail"],
        "first stderr line\nlast stderr line"
    );
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded CLI failure");
    assert_eq!(decoded.failure, failed.failure);
    assert!(CliExitDiagnostic::try_from("x".repeat(MAX_CLI_EXIT_DIAGNOSTIC_BYTES + 1)).is_err());
}

#[test]
fn environment_setup_failure_round_trips_as_typed_state() {
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::EnvironmentSetupFailed);
    let encoded = serde_json::to_value(&failed).expect("typed setup failure");
    assert_eq!(encoded["failure"], json!("environmentSetupFailed"));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded setup failure");
    assert_eq!(decoded.failure, Some(RunFailure::EnvironmentSetupFailed));
}

#[test]
fn environment_overlay_failure_round_trips_as_typed_state() {
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::EnvironmentOverlayUnavailable);
    let encoded = serde_json::to_value(&failed).expect("typed overlay failure");
    assert_eq!(encoded["failure"], json!("environmentOverlayUnavailable"));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded overlay failure");
    assert_eq!(decoded.failure, Some(RunFailure::EnvironmentOverlayUnavailable));
}

#[test]
fn environment_setup_unsupported_round_trips_as_typed_state() {
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::EnvironmentSetupUnsupported);
    let encoded = serde_json::to_value(&failed).expect("typed unsupported setup");
    assert_eq!(encoded["failure"], json!("environmentSetupUnsupported"));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded setup refusal");
    assert_eq!(decoded.failure, Some(RunFailure::EnvironmentSetupUnsupported));
}

#[test]
fn environment_setup_timeout_round_trips_as_typed_state() {
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::EnvironmentSetupTimedOut);
    let encoded = serde_json::to_value(&failed).expect("typed setup timeout");
    assert_eq!(encoded["failure"], json!("environmentSetupTimedOut"));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded setup timeout");
    assert_eq!(decoded.failure, Some(RunFailure::EnvironmentSetupTimedOut));
}

#[test]
fn staged_bundle_mismatch_round_trips_with_path_and_both_digests() {
    const STAGED_PATH: &str = "/worktree/.gitvane-conflict-bundle.json";
    const EXPECTED_DIGEST: &str =
        "1111111111111111111111111111111111111111111111111111111111111111";
    const ACTUAL_DIGEST: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const EXPECTED_BYTES: usize = 17;
    const ACTUAL_BYTES: usize = 19;
    let mut failed = run();
    failed.state = RunState::Failed;
    failed.failure = Some(RunFailure::StagedBundleMismatch {
        path: STAGED_PATH.to_owned(),
        expected_sha256: EXPECTED_DIGEST.to_owned(),
        actual_sha256: ACTUAL_DIGEST.to_owned(),
        expected_bytes: EXPECTED_BYTES,
        actual_bytes: ACTUAL_BYTES,
    });
    let encoded = serde_json::to_value(&failed).expect("typed bundle failure");
    assert_eq!(encoded["failure"]["stagedBundleMismatch"]["path"], STAGED_PATH);
    assert_eq!(encoded["failure"]["stagedBundleMismatch"]["expectedSha256"], EXPECTED_DIGEST);
    assert_eq!(encoded["failure"]["stagedBundleMismatch"]["actualSha256"], ACTUAL_DIGEST);
    assert_eq!(encoded["failure"]["stagedBundleMismatch"]["expectedBytes"], json!(EXPECTED_BYTES));
    assert_eq!(encoded["failure"]["stagedBundleMismatch"]["actualBytes"], json!(ACTUAL_BYTES));
    let decoded: AgentRun = serde_json::from_value(encoded).expect("decoded bundle failure");
    assert_eq!(decoded.failure, failed.failure);
}

#[test]
fn pool_refusals_match_their_error_codes() {
    let cases = [
        (shared_errors::AgentRunError::PoolCooling, IpcAgentRunRefusal::PoolCooling),
        (shared_errors::AgentRunError::PoolNoAccounts, IpcAgentRunRefusal::PoolNoAccounts),
        (
            shared_errors::AgentRunError::PoolBindingCapExceeded {
                run_id: RUN_HEX.into(),
                bindings: LIMIT_ATTEMPTS,
            },
            IpcAgentRunRefusal::PoolBindingCapExceeded,
        ),
        (
            shared_errors::AgentRunError::AccountCredentialUnavailable,
            IpcAgentRunRefusal::AccountCredentialUnavailable,
        ),
    ];
    let expected = cases.len();
    let matched = cases
        .into_iter()
        .filter(|(reason, expected)| {
            let error = shared_errors::Error::AgentRun { reason: reason.clone() };
            let value = refusal(&error).unwrap();
            value == IpcRefusal::AgentRun { reason: *expected, micro_vm_refusal: None }
                && value.matches_code(error.code())
        })
        .count();
    assert_eq!(matched, expected);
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
fn relay_eof_without_guest_exit_is_a_distinct_wire_reason() {
    let eof = RelayExitSignal::default();
    eof.mark_eof();
    eof.mark_guest_exit_missing();
    assert_eq!(eof.reason(), Some(RelayEndReason::EofWithoutGuestExit));
    assert_eq!(
        serde_json::to_value(RelayEndReason::EofWithoutGuestExit).expect("relay reason json"),
        json!("eofWithoutGuestExit")
    );

    let open = RelayExitSignal::default();
    open.mark_guest_exit_missing();
    assert_eq!(open.reason(), None);

    let write_error = RelayExitSignal::default();
    write_error.mark_write_error();
    write_error.mark_guest_exit_missing();
    assert_eq!(write_error.reason(), Some(RelayEndReason::WriteError));
}

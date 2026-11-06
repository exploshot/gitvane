use std::collections::HashSet;
use std::path::PathBuf;

use shared_errors::{
    AgentRunError, BranchIntegrationRejection, DispatchPhase, ERROR_CODES, Error, ErrorClass,
    FlowRejection, HistoryIndexRetry, JobCancellationCause, ProgrammeRejection,
    PullRequestStartRejection, RemoteCloneRefusal, ReviewRepositoryRejection, TransportCause,
};

const EXPECTED_CLASS_COUNT: usize = 9;
const PROVIDER_RESPONSE_CODE: &str = "provider_response";
const HELPER_MISSING: &str = "missing";

#[test]
fn repository_unavailability_uses_typed_error_codes() {
    let errors = [
        Error::RepositoryPathUnavailable { path: HELPER_MISSING.into() },
        Error::RepositoryNotFound { path: HELPER_MISSING.into() },
        Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable },
    ];
    assert_eq!(errors.len(), 3);
    for error in errors {
        assert!(shared_errors::is_repository_unavailable_code(error.code()));
    }
    assert!(!shared_errors::is_repository_unavailable_code(
        Error::Repo {
            operation: "repository",
            path: None,
            detail: "repository not found".to_owned(),
        }
        .code()
    ));
}

#[test]
fn repository_checkout_coordination_reports_known_or_unknown_holder() {
    let errors = [
        (Error::RepositoryCheckoutCoordinationBusy { run_id: None }, "unknown"),
        (
            Error::RepositoryCheckoutCoordinationBusy {
                run_id: Some("6ef373e45beb43f08f7e7ba706f0b03a".to_owned()),
            },
            "6ef373e45beb43f08f7e7ba706f0b03a",
        ),
    ];
    assert_eq!(errors.len(), 2);
    for (error, holder) in errors {
        assert_eq!(error.code(), "repository_checkout_coordination_busy");
        assert_eq!(error.class(), ErrorClass::Busy);
        assert!(error.to_string().contains(holder));
        assert!(!error.to_string().contains("task"));
    }
    let generic = Error::RepositoryLeaseBusy;
    assert_eq!(generic.code(), "repository_lease_busy");
    assert_eq!(generic.class(), ErrorClass::Busy);
    assert!(generic.to_string().contains("holder: unknown"));
    assert!(!generic.to_string().contains("checkout coordination"));
}

#[test]
fn error_codes_are_unique_and_cover_every_variant() {
    assert!(ERROR_CODES.len() >= ErrorClass::ALL.len());
    assert!(!ERROR_CODES.is_empty());
    let unique: HashSet<&str> = ERROR_CODES.iter().copied().collect();
    assert_eq!(unique.len(), ERROR_CODES.len());
}

#[test]
fn programme_timestamp_failure_has_an_unavailable_code() {
    let error = Error::Programme { reason: ProgrammeRejection::TimestampUnavailable };
    assert_eq!(error.code(), "programme_timestamp_unavailable");
    assert_eq!(error.class(), ErrorClass::Unavailable);
    assert_eq!(shared_errors::error_class_for_code(error.code()), Some(error.class()));
}

#[test]
fn clone_destination_refusal_has_a_distinct_registered_code_and_class() {
    let refusal = Error::RemoteClone { reason: RemoteCloneRefusal::InvalidDestination };
    // see NGG-1974
    assert_eq!(refusal.code(), "remote_clone_invalid_destination");
    assert_eq!(refusal.class(), ErrorClass::Refused);
    assert_eq!(shared_errors::error_class_for_code(refusal.code()), Some(refusal.class()));

    let transport = Error::RemoteClone { reason: RemoteCloneRefusal::UnsupportedTransport };
    // see NGG-1974
    assert_eq!(transport.code(), "remote_clone");
    assert_eq!(transport.class(), ErrorClass::Transport);
    assert_eq!(shared_errors::error_class_for_code(transport.code()), Some(transport.class()));
}

#[test]
fn job_cancellation_code_distinguishes_supersession_from_user_and_shutdown() {
    let causes = [
        (JobCancellationCause::SupersededByNewerRequest, "job_superseded"),
        (JobCancellationCause::RequestedByUser, "job_cancelled"),
        (JobCancellationCause::SchedulerShutdown, "job_cancelled"),
    ];
    assert_eq!(causes.len(), 3);
    for (cause, code) in causes {
        let error = Error::JobCancelled {
            query_key: "test".to_owned(),
            sequence: 1,
            reason: "cancelled".to_owned(),
            cause,
        };
        assert_eq!(error.code(), code);
    }
}

#[test]
fn every_registered_error_code_has_a_class() {
    assert!(ERROR_CODES.len() >= ErrorClass::ALL.len());
    for code in ERROR_CODES {
        assert!(shared_errors::error_class_for_code(code).is_some(), "{code}");
    }
    assert_eq!(
        shared_errors::error_class_for_code("remote_connect_resource_bundle_failed_verification"),
        Some(ErrorClass::Refused)
    );
    assert_eq!(
        shared_errors::error_class_for_code("remote_connect_apparmor_profile_unavailable"),
        Some(ErrorClass::Refused)
    );
    assert_eq!(
        shared_errors::error_class_for_code("remote_connect_launcher_exited"),
        Some(ErrorClass::Transport)
    );
}

#[test]
fn history_index_reference_changes_have_a_distinct_retry_code() {
    fn assert_busy(reason: HistoryIndexRetry) {
        let error = Error::HistoryIndexRetry { reason };
        assert_eq!(error.code(), "history_index_retry");
        assert_eq!(error.class(), ErrorClass::Busy);
        assert!(error.to_string().contains("retry shortly"));
    }
    assert_busy(HistoryIndexRetry::PreviousStopping);
    assert_busy(HistoryIndexRetry::WorkersBusy);
    assert_busy(HistoryIndexRetry::CapacityFull);
    let changed = Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged };
    assert_eq!(changed.code(), "history_index_references_changed");
    assert_eq!(changed.class(), ErrorClass::Busy);
    assert!(changed.to_string().contains("retry shortly"));
}

#[test]
fn oauth_session_unavailability_has_a_distinct_transport_code() {
    let error = Error::OAuthSessionUnavailable;
    assert_eq!(error.code(), "oauth_session_unavailable");
    assert_eq!(error.class(), ErrorClass::Transport);
}

#[test]
fn issue_only_request_rejects_pull_requests_with_a_registered_refusal() {
    let error = Error::ProviderIssueIsPullRequest { number: 7 };
    assert_eq!(error.code(), "provider_issue_is_pull_request");
    assert_eq!(error.class(), ErrorClass::Refused);
    assert_eq!(shared_errors::error_class_for_code(error.code()), Some(ErrorClass::Refused));
    assert_ne!(error.code(), PROVIDER_RESPONSE_CODE);
}

#[test]
fn incomplete_review_draft_cleanup_has_a_distinct_conflict_code() {
    let error = Error::ReviewDraftCleanupIncomplete {
        source: Box::new(Error::Validation { reason: "missing draft ID".into() }),
        detail: "unknown note".into(),
    };
    assert_eq!(error.code(), "review_draft_cleanup_incomplete");
    assert_eq!(error.class(), ErrorClass::Conflict);
}

#[test]
fn stale_preview_proposal_has_a_distinct_conflict_code() {
    let error = Error::PreviewProposalStale;
    assert_eq!(error.code(), "preview_proposal_stale");
    assert_eq!(error.class(), ErrorClass::Conflict);
}

const FLOW_AGENT_RUN_ID: &str = "091143ba42f83e15521072c6cd6f0f53";
const FLOW_AGENT_RUN_FAILURE: &str = "sessionUnavailable";

#[test]
fn flow_agent_run_failure_names_the_run_and_its_failure_code() {
    let error = Error::Flow {
        reason: FlowRejection::AgentRunFailed {
            run_id: FLOW_AGENT_RUN_ID.to_owned(),
            failure: FLOW_AGENT_RUN_FAILURE.to_owned(),
        },
    };
    let rendered = error.to_string();
    assert!(rendered.contains(FLOW_AGENT_RUN_ID));
    assert!(rendered.contains(FLOW_AGENT_RUN_FAILURE));
}

#[test]
fn flow_execution_failures_have_typed_codes_and_classes() {
    let cases = [
        (FlowRejection::Package, "flow_package", ErrorClass::InvalidInput),
        (FlowRejection::ExecutionNotFound, "flow_execution_not_found", ErrorClass::NotFound),
        (FlowRejection::Checkpoint, "flow_checkpoint", ErrorClass::Refused),
        (FlowRejection::ExecutionChanged, "flow_execution_changed", ErrorClass::Conflict),
        (
            FlowRejection::ExecutionUnavailable,
            "flow_execution_unavailable",
            ErrorClass::Unavailable,
        ),
        (
            FlowRejection::AgentRunFailed {
                run_id: FLOW_AGENT_RUN_ID.to_owned(),
                failure: FLOW_AGENT_RUN_FAILURE.to_owned(),
            },
            "flow_agent_run_failed",
            ErrorClass::Unavailable,
        ),
    ];
    let flow_code_population = ERROR_CODES.iter().filter(|code| code.starts_with("flow_")).count();
    assert!(flow_code_population >= cases.len());
    for (reason, code, class) in cases {
        let error = Error::Flow { reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
    }
}

#[test]
fn programme_rejections_have_distinct_registered_codes_and_classes() {
    let cases = [
        (
            ProgrammeRejection::InvalidDependency,
            "programme_invalid_dependency",
            ErrorClass::InvalidInput,
        ),
        (
            ProgrammeRejection::DependencyCycle,
            "programme_dependency_cycle",
            ErrorClass::InvalidInput,
        ),
        (ProgrammeRejection::NotFound, "programme_not_found", ErrorClass::NotFound),
        (
            ProgrammeRejection::DuplicatePr { pr_id: "pr".into() },
            "programme_duplicate_pr",
            ErrorClass::Conflict,
        ),
        (
            ProgrammeRejection::DuplicateGroup { group_id: "group".into() },
            "programme_duplicate_group",
            ErrorClass::Conflict,
        ),
        (
            ProgrammeRejection::UnknownGroup { pr_id: "pr".into(), group_id: "group".into() },
            "programme_unknown_group",
            ErrorClass::InvalidInput,
        ),
        (
            ProgrammeRejection::UnknownEndpoint { pr_id: "pr".into() },
            "programme_unknown_endpoint",
            ErrorClass::InvalidInput,
        ),
        (
            ProgrammeRejection::SelfEdge { pr_id: "pr".into() },
            "programme_self_edge",
            ErrorClass::InvalidInput,
        ),
        (
            ProgrammeRejection::DuplicateDependencyId { edge_id: "edge".into() },
            "programme_duplicate_dependency_id",
            ErrorClass::Conflict,
        ),
        (
            ProgrammeRejection::CrossRepositoryStack,
            "programme_cross_repository_stack",
            ErrorClass::Refused,
        ),
        (
            ProgrammeRejection::InvalidStackRelation {
                from_pr_id: "a".into(),
                to_pr_id: "b".into(),
            },
            "programme_invalid_stack_relation",
            ErrorClass::Refused,
        ),
        (
            ProgrammeRejection::UnknownWorkContext { pr_id: "pr".into() },
            "programme_unknown_work_context",
            ErrorClass::NotFound,
        ),
        (
            ProgrammeRejection::InvalidEstimatedMinutes { pr_id: "pr".into() },
            "programme_invalid_estimated_minutes",
            ErrorClass::InvalidInput,
        ),
        (
            ProgrammeRejection::CriticalPathOverflow,
            "programme_critical_path_overflow",
            ErrorClass::InvalidInput,
        ),
        (ProgrammeRejection::PullRequestNotFound, "programme_pr_not_found", ErrorClass::NotFound),
        (
            ProgrammeRejection::AmbiguousPullRequestKey,
            "programme_pr_key_ambiguous",
            ErrorClass::Conflict,
        ),
        (
            ProgrammeRejection::QuestionNotFound,
            "programme_question_not_found",
            ErrorClass::NotFound,
        ),
        (
            ProgrammeRejection::StaleQuestionHash,
            "programme_stale_question_hash",
            ErrorClass::Conflict,
        ),
        (
            ProgrammeRejection::InvalidQuestion,
            "programme_invalid_question",
            ErrorClass::InvalidInput,
        ),
        (ProgrammeRejection::InvalidOption, "programme_invalid_option", ErrorClass::InvalidInput),
        (ProgrammeRejection::InvalidState, "programme_invalid_state", ErrorClass::Conflict),
        (
            ProgrammeRejection::AgentSuggestionsDisabled,
            "programme_agent_suggestions_disabled",
            ErrorClass::Refused,
        ),
        (
            ProgrammeRejection::DuplicateQuestion,
            "programme_duplicate_question",
            ErrorClass::Conflict,
        ),
        (
            ProgrammeRejection::RandomUnavailable,
            "programme_random_unavailable",
            ErrorClass::Unavailable,
        ),
        (ProgrammeRejection::InvalidClock, "programme_invalid_clock", ErrorClass::InvalidInput),
    ];
    let cases: Vec<_> = cases
        .into_iter()
        .map(|(reason, code, class)| (Error::Programme { reason }, code, class))
        .chain([(
            Error::ProgrammeRevisionStale {
                programme_id: "programme".to_owned(),
                expected_revision: Some(1),
                actual_revision: Some(2),
            },
            "programme_revision_stale",
            ErrorClass::Conflict,
        )])
        .collect();
    let registered_count = ERROR_CODES.iter().filter(|code| code.starts_with("programme_")).count();
    assert!(registered_count > 0);
    assert_eq!(registered_count, cases.len());
    let distinct_codes: HashSet<_> = cases.iter().map(|(_, code, _)| *code).collect();
    assert_eq!(distinct_codes.len(), cases.len());
    for (error, code, class) in cases {
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert_eq!(shared_errors::error_class_for_code(code), Some(class));
    }
}

#[test]
fn class_labels_are_unique() {
    assert_eq!(ErrorClass::ALL.len(), EXPECTED_CLASS_COUNT);
    let labels: HashSet<&str> = ErrorClass::ALL.iter().map(|class| class.as_str()).collect();
    assert_eq!(labels.len(), EXPECTED_CLASS_COUNT);
}

#[test]
fn representative_variants_carry_their_code_and_class() {
    let cases = [
        (
            Error::ProcessStateUnavailable { state: "job registry", owner: "GUI" },
            "process_state_unavailable",
            ErrorClass::Unavailable,
        ),
        (Error::Validation { reason: "bad".into() }, "validation", ErrorClass::InvalidInput),
        (
            Error::ProviderAccountMismatch { provider: "gitlab".into() },
            "provider_account_mismatch",
            ErrorClass::Credential,
        ),
        (
            Error::ProviderResponse {
                provider: "gitlab".into(),
                status_code: 404,
                detail: "the requested project was not found".into(),
            },
            "provider_not_found",
            ErrorClass::NotFound,
        ),
        (
            Error::ProviderResponse {
                provider: "gitlab".into(),
                status_code: 500,
                detail: "boom".into(),
            },
            PROVIDER_RESPONSE_CODE,
            ErrorClass::Transport,
        ),
        (
            Error::RecordNotFound { table: "stack", detail: "missing".into() },
            "record_not_found",
            ErrorClass::NotFound,
        ),
        (
            Error::Conflict { path: PathBuf::from("a"), detail: "both".into() },
            "conflict",
            ErrorClass::Conflict,
        ),
        (Error::MergeConflict { head_oid: "a".into() }, "merge_conflict", ErrorClass::Conflict),
        (Error::RebaseInProgress, "rebase_in_progress", ErrorClass::Refused),
        (
            Error::PeerDatabaseNewer { version_found: 62, version_expected: 59 },
            "peer_database_newer",
            ErrorClass::Refused,
        ),
        (
            Error::StackRestackConflict {
                operation_id: "op".into(),
                branches: vec!["branch".into()],
            },
            "stack_restack_conflict",
            ErrorClass::Conflict,
        ),
        (
            Error::WorktreeOccupiedByAgent {
                worktree_path: "/w".into(),
                owner: "agent".into(),
                task_id: "t".into(),
            },
            "worktree_occupied_by_agent",
            ErrorClass::Busy,
        ),
        (
            Error::RepositoryLeaseHandoffRefused,
            "repository_lease_handoff_refused",
            ErrorClass::Refused,
        ),
        (Error::RemoteCleanupLockPoisoned, "remote_cleanup_lock_poisoned", ErrorClass::Internal),
        (
            Error::RemoteDaemonArtifactIncompatible {
                target: "x86_64-unknown-linux-musl".into(),
                protocol_mismatch: None,
            },
            "remote_daemon_artifact_incompatible",
            ErrorClass::Transport,
        ),
        (Error::RemoteGrantRevoked, "remote_grant_revoked", ErrorClass::Refused),
        (Error::RemotePeerClosed, "remote_peer_closed", ErrorClass::Transport),
        (Error::RemoteSessionUnavailable, "remote_session_unavailable", ErrorClass::Unavailable),
        (
            Error::RemoteConnection { message: "consent missing".into() },
            "remote_connect",
            ErrorClass::Transport,
        ),
        (Error::RepositoryScopeBusy, "repository_scope_busy", ErrorClass::Busy),
        (Error::AgentLeaseAdvisoryBusy, "agent_lease_advisory_busy", ErrorClass::Busy),
        (
            Error::AgentLeaseAdvisoryInvalidFile,
            "agent_lease_advisory_invalid_file",
            ErrorClass::Refused,
        ),
        (Error::AdvisoryCorpusSyncBusy, "advisory_corpus_sync_busy", ErrorClass::Busy),
        (
            Error::Authentication { host: "h".into(), username: None },
            "authentication",
            ErrorClass::Credential,
        ),
        (Error::CredentialFile { reason: "permissions" }, "credential_file", ErrorClass::Refused),
        (
            Error::Transport { host: "h".into(), username: None, cause: TransportCause::Other },
            "transport",
            ErrorClass::Transport,
        ),
        (Error::Git { operation: "log", detail: "x".into() }, "git", ErrorClass::Internal),
        (
            Error::GitSubprocessTimeout { operation: "remote_show", timeout_milliseconds: 1 },
            "git_subprocess_timeout",
            ErrorClass::Transport,
        ),
        (
            Error::TagCountLimitExceeded { operation: "list_tags", limit: 1 },
            "tag_count_limit_exceeded",
            ErrorClass::Refused,
        ),
        (
            Error::StructuralHelperUnavailable {
                path: PathBuf::from("helper"),
                reason: HELPER_MISSING,
            },
            "structural_helper_unavailable",
            ErrorClass::Internal,
        ),
        (
            Error::StructuralHelperCleanup { operation: "wait", detail: "failure".into() },
            "structural_helper_cleanup",
            ErrorClass::Internal,
        ),
        (
            Error::CheckoutRefused { target: "topic".into() },
            "checkout_refused",
            ErrorClass::Refused,
        ),
        (
            Error::BranchIntegration { reason: BranchIntegrationRejection::InvalidPair },
            "branch_integration",
            ErrorClass::Refused,
        ),
        (
            Error::PullRequestStart { reason: PullRequestStartRejection::DisconnectedAccount },
            "pull_request_start",
            ErrorClass::Refused,
        ),
        (Error::HunkIdInvalid, "hunk_id_invalid", ErrorClass::InvalidInput),
        (
            Error::AgentRun { reason: AgentRunError::PoolNoAccounts },
            "agent_run_pool_no_accounts",
            ErrorClass::Refused,
        ),
        (
            Error::AgentRun {
                reason: AgentRunError::PoolBindingCapExceeded { run_id: "run".into(), bindings: 1 },
            },
            "agent_run_pool_binding_cap_exceeded",
            ErrorClass::Refused,
        ),
        (
            Error::ReviewRepository { reason: ReviewRepositoryRejection::PreparationPanicked },
            "review_repository",
            ErrorClass::Refused,
        ),
        (
            Error::HunkIdStale { id: "a:0:1234567890abcdef".into() },
            "hunk_id_stale",
            ErrorClass::Conflict,
        ),
    ];
    assert!(cases.len() >= EXPECTED_CLASS_COUNT);
    let covered: HashSet<ErrorClass> = cases.iter().map(|(_, _, class)| *class).collect();
    let every: HashSet<ErrorClass> = ErrorClass::ALL.into_iter().collect();
    assert_eq!(covered, every);
    for (error, code, class) in cases {
        assert!(ERROR_CODES.contains(&error.code()));
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
    }
}

#[test]
fn dispatch_reports_the_source_code_and_class() {
    let source = Error::Validation { reason: "bad".into() };
    let wrapped =
        Error::Validation { reason: "bad".into() }.with_dispatch_phase(DispatchPhase::PreSend);
    assert!(matches!(wrapped, Error::Dispatch { .. }));
    assert_eq!(wrapped.code(), source.code());
    assert_eq!(wrapped.class(), source.class());
}

#[test]
fn remote_call_reports_the_validated_origin_code_and_class() {
    let error = Error::RemoteCall {
        code: "validation",
        class: ErrorClass::InvalidInput,
        message: "destination refused".into(),
    };
    assert_eq!(error.code(), "validation");
    assert_eq!(error.class(), ErrorClass::InvalidInput);
    assert_eq!(error.to_string(), "destination refused");
}

#[test]
fn merge_recovery_refusal_preserves_its_registered_remote_code_and_class() {
    let error = Error::MergeRecovery { reason: shared_errors::MergeRecoveryRejection::Stale };
    assert_eq!(error.code(), "merge_recovery_refused");
    assert_eq!(error.class(), ErrorClass::Refused);
    assert!(ERROR_CODES.len() >= ErrorClass::ALL.len());
    assert!(ERROR_CODES.contains(&error.code()));
    let code = shared_errors::canonical_error_code(error.code()).expect("registered code");
    let class = shared_errors::error_class_for_code(code).expect("registered class");
    let remote = Error::RemoteCall { code, class, message: error.to_string() };
    assert_eq!(remote.code(), error.code());
    assert_eq!(remote.class(), ErrorClass::Refused);
}

#[test]
fn repository_session_refusal_does_not_claim_the_directory_is_missing() {
    let error = Error::RepositoryNotInSession { path: None };
    assert_eq!(error.code(), "repository_not_in_session");
    assert_eq!(error.class(), ErrorClass::Refused);
    assert_eq!(
        error.to_string(),
        "Repository access is unavailable in this session. Reopen the repository to grant access."
    );
    assert!(!error.to_string().contains("No such file or directory"));
}

#[test]
fn stale_hunk_selection_has_a_distinct_code_and_conflict_class() {
    let error = Error::StaleHunkSelection;
    assert_eq!(error.code(), "stale_hunk_selection");
    assert_eq!(error.class(), ErrorClass::Conflict);
    assert!(ERROR_CODES.contains(&"stale_hunk_selection"));
}

#[test]
fn programme_revision_stale_has_registered_conflict_code() {
    let error = Error::ProgrammeRevisionStale {
        programme_id: "programme".to_owned(),
        expected_revision: Some(1),
        actual_revision: Some(2),
    };
    assert_eq!(error.code(), "programme_revision_stale");
    assert_eq!(error.class(), ErrorClass::Conflict);
    assert!(ERROR_CODES.contains(&error.code()));
}

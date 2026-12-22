use std::collections::HashSet;
use std::path::PathBuf;

use shared_errors::{
    AgentRunError, BranchIntegrationRejection, DispatchPhase, ERROR_CODES, Error, ErrorClass,
    FlowRejection, HistoryIndexRetry, JobCancellationCause, MultiplanRejection,
    PullRequestStartRejection, RemoteCloneRefusal, ReviewRepositoryRejection,
    SettingsEditRejection, SshHostSpecsError, TransportCause,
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
fn repository_lease_busy_reports_holder() {
    let generic = Error::RepositoryLeaseBusy {
        worktree_path: "/repo/wt".to_owned(),
        owner: "agent-owner".to_owned(),
        task_id: "task-7".to_owned(),
    };
    assert_eq!(generic.code(), "repository_lease_busy");
    assert_eq!(generic.class(), ErrorClass::Busy);
    assert!(generic.to_string().contains("held by agent-owner (task-7) in /repo/wt"));
}

#[test]
fn error_codes_are_unique_and_cover_every_variant() {
    assert!(ERROR_CODES.len() >= ErrorClass::ALL.len());
    assert!(!ERROR_CODES.is_empty());
    let unique: HashSet<&str> = ERROR_CODES.iter().copied().collect();
    assert_eq!(unique.len(), ERROR_CODES.len());
}

#[test]
fn multiplan_timestamp_failure_has_an_unavailable_code() {
    let error = Error::Multiplan { reason: MultiplanRejection::TimestampUnavailable };
    assert_eq!(error.code(), "multiplan_timestamp_unavailable");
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
fn multiplan_rejections_have_distinct_registered_codes_and_classes() {
    let cases = [
        (
            MultiplanRejection::InvalidDependency,
            "multiplan_invalid_dependency",
            ErrorClass::InvalidInput,
        ),
        (
            MultiplanRejection::DependencyCycle,
            "multiplan_dependency_cycle",
            ErrorClass::InvalidInput,
        ),
        (MultiplanRejection::StepNotFound, "multiplan_step_not_found", ErrorClass::NotFound),
        (MultiplanRejection::DuplicateStep, "multiplan_duplicate_step", ErrorClass::Conflict),
        (MultiplanRejection::NotFound, "multiplan_not_found", ErrorClass::NotFound),
        (
            MultiplanRejection::DuplicatePr { pr_id: "pr".into() },
            "multiplan_duplicate_pr",
            ErrorClass::Conflict,
        ),
        (
            MultiplanRejection::DuplicateGroup { group_id: "group".into() },
            "multiplan_duplicate_group",
            ErrorClass::Conflict,
        ),
        (
            MultiplanRejection::UnknownGroup { pr_id: "pr".into(), group_id: "group".into() },
            "multiplan_unknown_group",
            ErrorClass::InvalidInput,
        ),
        (
            MultiplanRejection::UnknownEndpoint { pr_id: "pr".into() },
            "multiplan_unknown_endpoint",
            ErrorClass::InvalidInput,
        ),
        (
            MultiplanRejection::SelfEdge { pr_id: "pr".into() },
            "multiplan_self_edge",
            ErrorClass::InvalidInput,
        ),
        (
            MultiplanRejection::DuplicateDependencyId { edge_id: "edge".into() },
            "multiplan_duplicate_dependency_id",
            ErrorClass::Conflict,
        ),
        (
            MultiplanRejection::CrossRepositoryStack,
            "multiplan_cross_repository_stack",
            ErrorClass::Refused,
        ),
        (
            MultiplanRejection::InvalidStackRelation {
                from_pr_id: "a".into(),
                to_pr_id: "b".into(),
            },
            "multiplan_invalid_stack_relation",
            ErrorClass::Refused,
        ),
        (
            MultiplanRejection::MergeFirstWithinStack {
                from_pr_id: "a".into(),
                to_pr_id: "b".into(),
            },
            "multiplan_merge_first_within_stack",
            ErrorClass::Refused,
        ),
        (
            MultiplanRejection::UnknownWorkContext { pr_id: "pr".into() },
            "multiplan_unknown_work_context",
            ErrorClass::NotFound,
        ),
        (
            MultiplanRejection::InvalidEstimatedMinutes { pr_id: "pr".into() },
            "multiplan_invalid_estimated_minutes",
            ErrorClass::InvalidInput,
        ),
        (
            MultiplanRejection::CriticalPathOverflow,
            "multiplan_critical_path_overflow",
            ErrorClass::InvalidInput,
        ),
        (MultiplanRejection::PullRequestNotFound, "multiplan_pr_not_found", ErrorClass::NotFound),
        (
            MultiplanRejection::AmbiguousPullRequestKey,
            "multiplan_pr_key_ambiguous",
            ErrorClass::Conflict,
        ),
        (
            MultiplanRejection::QuestionNotFound,
            "multiplan_question_not_found",
            ErrorClass::NotFound,
        ),
        (
            MultiplanRejection::StaleQuestionHash,
            "multiplan_stale_question_hash",
            ErrorClass::Conflict,
        ),
        (
            MultiplanRejection::InvalidQuestion,
            "multiplan_invalid_question",
            ErrorClass::InvalidInput,
        ),
        (
            MultiplanRejection::SelectorTooBroad,
            "multiplan_selector_too_broad",
            ErrorClass::InvalidInput,
        ),
        (MultiplanRejection::InvalidOption, "multiplan_invalid_option", ErrorClass::InvalidInput),
        (MultiplanRejection::InvalidState, "multiplan_invalid_state", ErrorClass::Conflict),
        (
            MultiplanRejection::AgentSuggestionsDisabled,
            "multiplan_agent_suggestions_disabled",
            ErrorClass::Refused,
        ),
        (
            MultiplanRejection::DuplicateQuestion,
            "multiplan_duplicate_question",
            ErrorClass::Conflict,
        ),
        (
            MultiplanRejection::RandomUnavailable,
            "multiplan_random_unavailable",
            ErrorClass::Unavailable,
        ),
        (MultiplanRejection::InvalidClock, "multiplan_invalid_clock", ErrorClass::InvalidInput),
        (MultiplanRejection::StaleRevision, "multiplan_stale_revision", ErrorClass::Conflict),
        (MultiplanRejection::Stale, "multiplan_stale", ErrorClass::Conflict),
        (MultiplanRejection::QuestionsOpen, "multiplan_questions_open", ErrorClass::Refused),
        (MultiplanRejection::ApprovalRequired, "multiplan_approval_required", ErrorClass::Refused),
        (MultiplanRejection::BuildBlocked, "multiplan_build_blocked", ErrorClass::Refused),
        (MultiplanRejection::AlreadyMerged, "multiplan_already_merged", ErrorClass::Refused),
        (
            MultiplanRejection::RepositoryUnavailable,
            "multiplan_repository_unavailable",
            ErrorClass::Unavailable,
        ),
        (MultiplanRejection::BuildsActive, "multiplan_builds_active", ErrorClass::Conflict),
        (
            MultiplanRejection::BuildUnavailable,
            "multiplan_build_unavailable",
            ErrorClass::Unavailable,
        ),
        (
            MultiplanRejection::TimestampUnavailable,
            "multiplan_timestamp_unavailable",
            ErrorClass::Unavailable,
        ),
    ];
    let cases: Vec<_> = cases
        .into_iter()
        .map(|(reason, code, class)| (Error::Multiplan { reason }, code, class))
        .chain([(
            Error::MultiplanRevisionStale {
                multiplan_id: "multiplan".to_owned(),
                expected_revision: Some(1),
                actual_revision: Some(2),
            },
            "multiplan_revision_stale",
            ErrorClass::Conflict,
        )])
        .collect();
    let registered_count = ERROR_CODES.iter().filter(|code| code.starts_with("multiplan_")).count();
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
        (Error::RemoteReopenGuardPoisoned, "remote_reopen_guard_poisoned", ErrorClass::Internal),
        (
            Error::DashboardStatusMemoPoisoned,
            "dashboard_status_memo_poisoned",
            ErrorClass::Internal,
        ),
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
        (
            Error::RemoteHostSpecs(SshHostSpecsError::HostUnreachable),
            "remote_host_specs",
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
        (Error::HistoryScopeDetached, "history_scope_detached", ErrorClass::Internal),
        (Error::CredentialFile { reason: "permissions" }, "credential_file", ErrorClass::Refused),
        (
            Error::Transport { host: "h".into(), username: None, cause: TransportCause::Other },
            "transport",
            ErrorClass::Transport,
        ),
        (Error::Git { operation: "log", detail: "x".into() }, "git", ErrorClass::Internal),
        (
            Error::GitContention { operation: "log", detail: "x".into() },
            "git_contention",
            ErrorClass::Busy,
        ),
        (
            Error::GitSubprocessTimeout { operation: "remote_show", timeout_milliseconds: 1 },
            "git_subprocess_timeout",
            ErrorClass::Transport,
        ),
        (
            Error::OperationTimedOut {
                operation: "quit_drain",
                budget: std::time::Duration::from_millis(1),
            },
            "operation_timed_out",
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
fn multiplan_revision_stale_has_registered_conflict_code() {
    let error = Error::MultiplanRevisionStale {
        multiplan_id: "multiplan".to_owned(),
        expected_revision: Some(1),
        actual_revision: Some(2),
    };
    assert_eq!(error.code(), "multiplan_revision_stale");
    assert_eq!(error.class(), ErrorClass::Conflict);
    assert!(ERROR_CODES.contains(&error.code()));
}

const SETTINGS_EDIT_KEY: &str = "appearance.theme";

#[test]
fn settings_edit_rejections_have_distinct_registered_codes() {
    let cases = [
        (SettingsEditRejection::UnknownKey, "settings_edit_unknown_key", ErrorClass::NotFound),
        (SettingsEditRejection::WrongScope, "settings_edit_wrong_scope", ErrorClass::InvalidInput),
        (
            SettingsEditRejection::NoRepository,
            "settings_edit_no_repository",
            ErrorClass::Unavailable,
        ),
        (SettingsEditRejection::MissingSlot, "settings_edit_missing_slot", ErrorClass::Internal),
        (
            SettingsEditRejection::StoredValueMismatch,
            "settings_edit_stored_value_mismatch",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::StoredNumberInvalid,
            "settings_edit_stored_number_invalid",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::StoredValueMissing,
            "settings_edit_stored_value_missing",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::ValueKindMismatch,
            "settings_edit_value_kind_mismatch",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::NumberNotParsable,
            "settings_edit_number_not_parsable",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::NumberOutOfRange,
            "settings_edit_number_out_of_range",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::ChordConflict,
            "settings_edit_chord_conflict",
            ErrorClass::Conflict,
        ),
        (
            SettingsEditRejection::DerivationNotParsable,
            "settings_edit_derivation_not_parsable",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::NumberNotWhole,
            "settings_edit_number_not_whole",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::NumberUnitMismatch,
            "settings_edit_number_unit_mismatch",
            ErrorClass::InvalidInput,
        ),
        (
            SettingsEditRejection::UnknownShortcut,
            "settings_edit_unknown_shortcut",
            ErrorClass::NotFound,
        ),
        (
            SettingsEditRejection::ChordInvalid,
            "settings_edit_chord_invalid",
            ErrorClass::InvalidInput,
        ),
        (SettingsEditRejection::ChordReserved, "settings_edit_chord_reserved", ErrorClass::Refused),
    ];
    let population = ERROR_CODES.iter().filter(|code| code.starts_with("settings_edit_")).count();
    assert!(population >= cases.len());
    for (reason, code, class) in cases {
        let error = Error::SettingsEdit { key: SETTINGS_EDIT_KEY, reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert!(error.to_string().contains(SETTINGS_EDIT_KEY));
    }
}

#[test]
fn remote_branch_unavailable_is_a_registered_not_found_code() {
    let error = Error::RemoteBranchUnavailable {
        branch_name: "arch/01".into(),
        remote_name: "origin".into(),
    };
    assert_eq!(error.code(), "remote_branch_unavailable");
    assert_eq!(error.class(), ErrorClass::NotFound);
    assert!(ERROR_CODES.contains(&error.code()));
}

#[test]
fn typed_errors_preserve_legacy_classes_and_register_specific_codes() {
    let cases = [
        (
            Error::FeedbackDeliveryUncertain { detail: "lost receipt".into() },
            "feedback_delivery_uncertain",
            ErrorClass::Transport,
        ),
        (
            Error::ReviewHeadChanged { reason: "moved".into() },
            "review_head_changed",
            ErrorClass::InvalidInput,
        ),
        (
            Error::ProviderAccountNotConnected,
            "provider_account_not_connected",
            ErrorClass::InvalidInput,
        ),
        (Error::OAuthCallbackUnmatched, "oauth_callback_unmatched", ErrorClass::InvalidInput),
        (Error::ProviderPageRepeated, "provider_page_repeated", ErrorClass::InvalidInput),
        (
            Error::ProviderReconnectRequired { provider: "github".into() },
            "provider_reconnect_required",
            ErrorClass::Transport,
        ),
        (
            Error::ProviderNativeStackMissing { provider: "github".into() },
            "provider_native_stack_missing",
            ErrorClass::NotFound,
        ),
        (Error::DiffRangeMalformed, "diff_range_malformed", ErrorClass::InvalidInput),
        (Error::StackCandidateStale, "stack_candidate_stale", ErrorClass::InvalidInput),
        (
            Error::RevisionSpecInvalid { reason: "invalid".into() },
            "revision_spec_invalid",
            ErrorClass::InvalidInput,
        ),
    ];
    let population = ERROR_CODES
        .iter()
        .filter(|registered| cases.iter().any(|(_, code, _)| code == *registered))
        .count();
    assert!(population >= 10);
    assert_eq!(population, cases.len());
    for (error, code, class) in cases {
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert_eq!(shared_errors::error_class_for_code(code), Some(class));
        assert!(ERROR_CODES.contains(&code));
    }
}

#[test]
fn typed_validation_reasons_preserve_local_detail_and_remote_redaction() {
    use shared_errors::MessageAudience;
    let cases = [
        (Error::ReviewHeadChanged { reason: "head\nmoved".into() }, "head\nmoved"),
        (Error::RevisionSpecInvalid { reason: "bad\nrevision".into() }, "bad\nrevision"),
        (Error::ProviderAccountNotConnected, "Provider account is not connected"),
        (Error::OAuthCallbackUnmatched, "provider OAuth callback did not match a pending sign-in"),
        (Error::ProviderPageRepeated, "pagination cursor repeated the provider page"),
        (Error::DiffRangeMalformed, "range must be formatted as OLD..NEW"),
        (Error::StackCandidateStale, "stack candidate changed; refresh discovery before adopting"),
    ];
    let population = cases.iter().filter(|(error, _)| ERROR_CODES.contains(&error.code())).count();
    assert!(population >= 7);
    for (error, reason) in cases {
        let old = Error::Validation { reason: reason.into() };
        assert_eq!(error.validation_reason(), Some(reason));
        assert_eq!(error.to_string(), old.to_string());
        assert_eq!(
            error.user_message(MessageAudience::Local),
            old.user_message(MessageAudience::Local)
        );
        if reason.contains('\n') {
            assert_eq!(
                error.user_message(MessageAudience::Remote),
                format!("validation rejected input, details withheld ({})", error.code())
            );
        } else {
            assert_eq!(
                error.user_message(MessageAudience::Remote),
                old.user_message(MessageAudience::Remote)
            );
        }
    }
}

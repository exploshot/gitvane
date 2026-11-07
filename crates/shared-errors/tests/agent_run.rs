use shared_errors::{
    AgentRunError, AgentRunOutputInvalidCause, AgentRunRequestField, ERROR_CODES, Error,
    ErrorClass, InvalidRequestSite, RunHostUnavailableReason,
};

const EXPECTED_RUN_ERRORS: usize = 46;
const DROPPED_OUTPUT_BYTES: u64 = 17;
const LIMIT_ATTEMPTS: u64 = 3;

#[test]
fn agent_run_errors_have_distinct_codes_and_classes() {
    let cases = [
        (
            AgentRunError::EnvironmentConfigurationInvalid,
            "agent_environment_configuration_invalid",
            ErrorClass::InvalidInput,
        ),
        (
            AgentRunError::EnvironmentConfigurationVersion,
            "agent_environment_configuration_version",
            ErrorClass::InvalidInput,
        ),
        (
            AgentRunError::EnvironmentRepositoryUnavailable,
            "agent_environment_repository_unavailable",
            ErrorClass::Unavailable,
        ),
        (
            AgentRunError::EnvironmentSetupUnsupported,
            "agent_environment_setup_unsupported",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::EnvironmentSetupFailed,
            "agent_environment_setup_failed",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::EnvironmentSetupTimedOut,
            "agent_environment_setup_timed_out",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::EnvironmentNetworkUnavailable,
            "agent_environment_network_unavailable",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::EnvironmentNetworkApprovalMismatch,
            "agent_environment_network_approval_mismatch",
            ErrorClass::Conflict,
        ),
        (
            AgentRunError::EnvironmentLayerUnavailable,
            "agent_environment_layer_unavailable",
            ErrorClass::Unavailable,
        ),
        (
            AgentRunError::EnvironmentRestoreUnavailable,
            "agent_environment_restore_unavailable",
            ErrorClass::Unavailable,
        ),
        (
            AgentRunError::EnvironmentOverlayUnavailable,
            "agent_environment_overlay_unavailable",
            ErrorClass::Unavailable,
        ),
        (
            AgentRunError::InvalidRequest { site: InvalidRequestSite::LaunchContextMismatch },
            "agent_run_invalid_request",
            ErrorClass::InvalidInput,
        ),
        (
            AgentRunError::InvalidRequestField { field: AgentRunRequestField::TaskRef },
            "agent_run_invalid_request_field",
            ErrorClass::InvalidInput,
        ),
        (AgentRunError::ModelRequired, "agent_run_model_required", ErrorClass::InvalidInput),
        (
            AgentRunError::NotFound { run_id: "run".into() },
            "agent_run_not_found",
            ErrorClass::NotFound,
        ),
        (
            AgentRunError::InvalidTransition { from: "queued".into(), to: "completed".into() },
            "agent_run_invalid_transition",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::RevisionConflict { run_id: "run".into() },
            "agent_run_revision_conflict",
            ErrorClass::Conflict,
        ),
        (
            AgentRunError::AlreadyAdmitted { run_id: "run".into() },
            "agent_run_already_admitted",
            ErrorClass::Conflict,
        ),
        (
            AgentRunError::StepConflict { run_id: "run".into() },
            "agent_run_step_conflict",
            ErrorClass::Conflict,
        ),
        (AgentRunError::Capacity, "agent_run_capacity", ErrorClass::Busy),
        (AgentRunError::PoolCooling, "agent_run_pool_cooling", ErrorClass::Refused),
        (AgentRunError::PoolNoAccounts, "agent_run_pool_no_accounts", ErrorClass::Refused),
        (
            AgentRunError::AccountCredentialUnavailable,
            "agent_run_account_credential_unavailable",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::SubscriptionRefreshFailed,
            "agent_run_subscription_refresh_failed",
            ErrorClass::Credential,
        ),
        (
            AgentRunError::LimitAttemptsExhausted {
                run_id: "run".into(),
                attempts: LIMIT_ATTEMPTS,
            },
            "agent_run_limit_attempts_exhausted",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::PoolBindingCapExceeded {
                run_id: "run".into(),
                bindings: LIMIT_ATTEMPTS,
            },
            "agent_run_pool_binding_cap_exceeded",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::IsolationUnavailable {
                required: "microVm".into(),
                micro_vm_refusal: None,
            },
            "agent_run_isolation_unavailable",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::FilteredWorktreeUnavailable { driver: "lfs".into(), path_count: 1 },
            "agent_run_filtered_worktree_unavailable",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::SessionUnavailable { run_id: "run".into() },
            "agent_run_session_unavailable",
            ErrorClass::NotFound,
        ),
        (
            AgentRunError::LeaseOccupied { owner: "owner".into(), task_id: "task".into() },
            "agent_run_lease_occupied",
            ErrorClass::Busy,
        ),
        (
            AgentRunError::LeaseFenced { run_id: "run".into(), attempt: 1 },
            "agent_run_lease_fenced",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::WorktreeChanged { run_id: "run".into() },
            "agent_run_worktree_changed",
            ErrorClass::Conflict,
        ),
        (
            AgentRunError::RunnerLost { run_id: "run".into() },
            "agent_run_runner_lost",
            ErrorClass::Conflict,
        ),
        (
            AgentRunError::RunFailed { run_id: "run".into(), failure: "runnerFailed".into() },
            "agent_run_failed",
            ErrorClass::Unavailable,
        ),
        (
            AgentRunError::InputUnavailable { run_id: "run".into() },
            "agent_run_input_unavailable",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::ArtifactReferenceRequired { run_id: "run".into() },
            "agent_run_artifact_reference_required",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::OutputTerminalMissing { run_id: "run".into() },
            "agent_run_output_terminal_missing",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::NoOutput { run_id: "run".into() },
            "agent_run_no_output",
            ErrorClass::NotFound,
        ),
        (
            AgentRunError::OutputInvalid {
                run_id: "run".into(),
                cause: Box::new(AgentRunOutputInvalidCause::TextBudget),
            },
            "agent_run_output_invalid",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::OutputUnread { run_id: "run".into() },
            "agent_run_output_unread",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::OutputRetentionCapacity,
            "agent_run_output_retention_capacity",
            ErrorClass::Refused,
        ),
        (
            AgentRunError::StopUnconfirmed { run_id: "run".into() },
            "agent_run_stop_unconfirmed",
            ErrorClass::Conflict,
        ),
        (AgentRunError::Persistence, "agent_run_persistence", ErrorClass::Internal),
        (AgentRunError::RandomUnavailable, "agent_run_random_unavailable", ErrorClass::Internal),
    ];
    let run_host_cases = [
        (RunHostUnavailableReason::StoreBusy, "agent_run_host_busy", ErrorClass::Busy),
        (RunHostUnavailableReason::Starting, "agent_run_host_starting", ErrorClass::Unavailable),
        (
            RunHostUnavailableReason::InitializationFailed,
            "agent_run_host_unavailable",
            ErrorClass::Unavailable,
        ),
    ];
    let mapped_code_count = ERROR_CODES
        .iter()
        .filter(|code| code.starts_with("agent_run_") || code.starts_with("agent_environment_"))
        .count();
    assert!(mapped_code_count >= EXPECTED_RUN_ERRORS);
    assert_eq!(cases.len() + run_host_cases.len(), mapped_code_count);
    let mut codes = std::collections::HashSet::new();
    for (reason, code, class) in cases {
        let error = Error::AgentRun { reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert!(codes.insert(error.code()));
    }
    for (reason, code, class) in run_host_cases {
        let error = Error::AgentRunHostUnavailable { reason };
        assert_eq!(error.code(), code);
        assert_eq!(error.class(), class);
        assert!(codes.insert(error.code()));
    }
    assert_eq!(codes.len(), EXPECTED_RUN_ERRORS);
}

#[test]
fn invalid_output_refusal_names_its_cause() {
    let cause =
        AgentRunOutputInvalidCause::GuestOutputTruncated { dropped_bytes: DROPPED_OUTPUT_BYTES };
    let error = Error::AgentRun {
        reason: AgentRunError::OutputInvalid {
            run_id: "run".into(),
            cause: Box::new(cause.clone()),
        },
    };
    let message = error.to_string();
    assert!(message.starts_with("agent run refused: "));
    assert!(message.ends_with(&cause.to_string()));
}

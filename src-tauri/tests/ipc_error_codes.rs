use std::path::PathBuf;

use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::{
    AgentHistoryRejection, AgentRunError, AgentRunOutputInvalidCause, AgentRunRequestField,
    AgentStreamRejection, AgentToolingRejection, BranchRemovalRejection, Error, HistoryIndexRetry,
    PreviewSourceUnavailableReason, StashMutationRefusal, SubmoduleRemovalRefusal,
    SubmoduleUrlRefusal, SubtreeMutationRefusal, SubtreeTrailerRejection,
};

#[test]
fn unpinned_guest_artifact_maps_to_typed_ipc_unavailable() {
    let architecture = workspace_runtime::guest_layers::host_architecture().expect("host");
    let failure =
        workspace_runtime::guest_layers::pinned_artifact(architecture, UNPINNED_GUEST_ARTIFACT)
            .err()
            .expect("artifact is not pinned");
    let ipc = IpcError::from(failure);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmGuestLayerUnavailable);
}

#[test]
fn host_rejection_keeps_its_ipc_code_and_typed_cause() {
    let cause = Box::new(shared_errors::HostFailureCause::new(
        shared_errors::HostOperation::Scan,
        shared_errors::MicroVmStage::ShareRevalidation,
        shared_errors::HostPredicate::SameIdentity,
    ));
    let error = Error::MicroVmHostRejected { cause: cause.clone() };
    let borrowed = IpcError::from(&error);
    let owned = IpcError::from(error);
    assert_eq!(borrowed, owned);
    assert_eq!(owned.code, IpcErrorCode::MicroVmHostRejected);
    let wire = serde_json::to_value(owned.code).unwrap();
    assert_eq!(wire.as_str(), Some("microvm_host_rejected"));
    assert_eq!(serde_json::from_value::<IpcErrorCode>(wire).unwrap(), owned.code);
    assert!(matches!(
        owned.into_shared_error(),
        Error::MicroVmHostRejected { cause: restored } if restored == cause
    ));
}

#[test]
fn user_layer_base_mismatch_maps_to_typed_ipc_conflict() {
    let failure = Error::MicroVmRefused {
        stage: shared_errors::MicroVmStage::Artifact,
        reason: shared_errors::MicroVmRefusal::UserLayerBaseIncompatible,
    };
    assert_eq!(failure.code(), "microvm_user_layer_base_incompatible");
    assert_eq!(failure.class(), shared_errors::ErrorClass::Conflict);
    let ipc = IpcError::from(failure);
    assert_eq!(ipc.code, IpcErrorCode::MicroVmUserLayerBaseIncompatible);
}

#[test]
fn stale_multiplan_rejection_keeps_a_typed_conflict_code() {
    let failure = Error::Multiplan { reason: shared_errors::MultiplanRejection::StaleRevision };
    assert_eq!(failure.code(), "multiplan_stale_revision");
    assert_eq!(failure.class(), shared_errors::ErrorClass::Conflict);
    let ipc = IpcError::from(failure);
    assert_eq!(ipc.code, IpcErrorCode::MultiplanRevisionStale);
}

#[test]
fn stale_multiplan_revision_keeps_a_typed_conflict_code() {
    let failure = Error::MultiplanRevisionStale {
        multiplan_id: "multiplan".to_owned(),
        expected_revision: Some(1),
        actual_revision: Some(2),
    };
    assert_eq!(failure.code(), "multiplan_revision_stale");
    assert_eq!(failure.class(), shared_errors::ErrorClass::Conflict);
    let ipc = IpcError::from(failure);
    assert_eq!(ipc.code, IpcErrorCode::MultiplanRevisionStale);
}

const FILTERED_PATH_COUNT: usize = 1;
const EXPECTED_AGENT_RUN_ERROR_CODE_COUNT: usize = 33;
const UNPINNED_GUEST_ARTIFACT: &str = "unpinned-artifact";
const AGENT_RUN_HOST_CODE_PREFIX: &str = "agent_run_host_";
const EXPECTED_AGENT_HISTORY_ERROR_CODE_COUNT: usize = 6;
const LIMIT_ATTEMPTS: u64 = 3;
const MERGE_CLEANUP_PATH: &str = "/fixture/merge-cleanup-journal.json";
const MERGE_CLEANUP_VALIDATION_CHECK: &str = "journal version";
const MERGE_CLEANUP_RECOVERY_CHECK: &str = "read journal";
const EXPECTED_MERGE_CLEANUP_ERROR_CODE_COUNT: usize = 2;

#[test]
fn merge_cleanup_errors_keep_distinct_ipc_codes_diagnostics_and_sources() {
    let validation = Error::MergeCleanupValidation {
        path: PathBuf::from(MERGE_CLEANUP_PATH),
        check: MERGE_CLEANUP_VALIDATION_CHECK,
    };
    let recovery = Error::MergeCleanupRecovery {
        path: PathBuf::from(MERGE_CLEANUP_PATH),
        check: MERGE_CLEANUP_RECOVERY_CHECK,
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, validation.clone()).into(),
    };
    let cases = [
        (validation, IpcErrorCode::MergeCleanupValidation),
        (recovery, IpcErrorCode::MergeCleanupRecovery),
    ];
    let population =
        shared_errors::ERROR_CODES.iter().filter(|code| code.starts_with("merge_cleanup_")).count();
    assert!(population >= EXPECTED_MERGE_CLEANUP_ERROR_CODE_COUNT);
    assert_eq!(cases.len(), population);
    for (error, expected) in cases {
        let borrowed = IpcError::from(&error);
        let owned = IpcError::from(error.clone());
        assert_eq!(borrowed, owned);
        assert_eq!(owned.code, expected);
        assert_eq!(owned.message, error.to_string());
        assert!(owned.message.contains(MERGE_CLEANUP_PATH));
        assert!(owned.message.contains(MERGE_CLEANUP_VALIDATION_CHECK));
        assert_eq!(error.class(), shared_errors::ErrorClass::Refused);
        let wire = serde_json::to_value(owned.code).unwrap();
        assert_eq!(wire.as_str(), Some(error.code()));
        assert_eq!(serde_json::from_value::<IpcErrorCode>(wire).unwrap(), expected);
        let restored = owned.into_shared_error();
        assert_eq!(restored.code(), error.code());
        assert_eq!(restored.to_string(), error.to_string());
        if let Error::MergeCleanupRecovery { source, .. } = restored {
            let cause = std::error::Error::source(&source).expect("typed validation cause");
            assert!(matches!(
                cause.downcast_ref::<Error>(),
                Some(Error::MergeCleanupValidation { path, check })
                    if path == &PathBuf::from(MERGE_CLEANUP_PATH)
                        && *check == MERGE_CLEANUP_VALIDATION_CHECK
            ));
        }
    }
}

#[test]
fn live_remote_errors_map_to_typed_ipc_families() {
    let connection = IpcError::from(Error::RemoteConnection {
        message: "remote session unavailable".to_owned(),
    });
    assert_eq!(connection.code, IpcErrorCode::RemoteConnect);

    let call = IpcError::from(Error::RemoteCall {
        code: "remote_connect_consent_missing",
        class: shared_errors::ErrorClass::Refused,
        message: "remote session unavailable".to_owned(),
    });
    assert_eq!(call.code, IpcErrorCode::RemoteProtocol);
}

#[test]
fn inaccessible_preview_source_keeps_the_repository_unavailable_ipc_code() {
    let error = IpcError::from(Error::PreviewSourceUnavailable {
        path: PathBuf::from("/preview/src/App.vue"),
        reason: PreviewSourceUnavailableReason::PermissionDenied,
    });
    assert_eq!(error.code, IpcErrorCode::RepositoryPathUnavailable);
}

#[test]
fn provider_admission_and_account_conflicts_keep_distinct_ipc_codes() {
    let repository = IpcError::from(Error::ProviderRepositoryNotAdmitted {
        repository: "owner/repository".to_owned(),
    });
    assert_eq!(repository.code, IpcErrorCode::RepositoryNotInSession);

    let account =
        IpcError::from(Error::ProviderAccountInUse { connection_id: "account".to_owned() });
    assert_eq!(account.code, IpcErrorCode::AccountRegistry);
}

#[test]
fn provider_account_mismatch_maps_to_credential_without_losing_diagnostic() {
    let error = Error::ProviderAccountMismatch { provider: "GitLab".to_owned() };
    let ipc = IpcError::from(&error);

    assert_eq!(ipc.code, IpcErrorCode::Credential);
    assert_eq!(ipc.message, error.to_string());
    assert_eq!(error.code(), "provider_account_mismatch");
}

#[test]
fn history_index_reference_changes_request_recapture_while_contention_stays_busy() {
    let changed = Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged };
    assert_eq!(IpcError::from(changed).code, IpcErrorCode::RepositoryMetadataChanged);
    let busy = Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy };
    assert_eq!(IpcError::from(busy).code, IpcErrorCode::Busy);
}

#[test]
fn credential_store_unavailable_preserves_its_reason_in_the_ipc_code() {
    let cases = [
        (
            shared_errors::CredentialStoreUnavailableReason::PromptPending,
            IpcErrorCode::CredentialStorePending,
        ),
        (shared_errors::CredentialStoreUnavailableReason::Slow, IpcErrorCode::CredentialStoreBusy),
        (
            shared_errors::CredentialStoreUnavailableReason::Locked,
            IpcErrorCode::CredentialStoreLocked,
        ),
        (
            shared_errors::CredentialStoreUnavailableReason::Denied,
            IpcErrorCode::CredentialStoreDenied,
        ),
        (
            shared_errors::CredentialStoreUnavailableReason::ServiceMissing,
            IpcErrorCode::CredentialStoreServiceMissing,
        ),
        (
            shared_errors::CredentialStoreUnavailableReason::Unrecognised,
            IpcErrorCode::CredentialStoreUnrecognised,
        ),
    ];
    for (reason, code) in cases {
        let error = Error::CredentialStoreUnavailable { reason };
        let ipc = IpcError::from(&error);
        assert_eq!(ipc.code, code);
        assert_eq!(error.code(), "credential_store_unavailable");
    }
}

#[test]
fn agent_lease_and_remote_grant_errors_keep_distinct_ipc_codes() {
    fn assert_code(error: Error, expected: IpcErrorCode) {
        let ipc = IpcError::from(&error);
        assert_eq!(ipc.code, expected);
        assert_eq!(serde_json::to_value(expected).unwrap().as_str(), Some(error.code()));
    }

    assert_code(Error::AgentLeaseAdvisoryBusy, IpcErrorCode::AgentLeaseAdvisoryBusy);
    assert_code(Error::AgentLeaseAdvisoryInvalidFile, IpcErrorCode::AgentLeaseAdvisoryInvalidFile);
    assert_code(Error::AgentLeaseOwnerStale, IpcErrorCode::AgentLeaseOwnerStale);
    assert_code(Error::RemoteGrantRevoked, IpcErrorCode::RemoteGrantRevoked);
}

#[test]
fn repository_checkout_coordination_busy_keeps_holder_and_distinct_ipc_code() {
    let holders = [
        (None, "repository checkout coordination is busy; holder: unknown"),
        (
            Some("6ef373e45beb43f08f7e7ba706f0b03a".to_owned()),
            "repository checkout coordination is busy; holder: 6ef373e45beb43f08f7e7ba706f0b03a",
        ),
    ];
    assert_eq!(holders.len(), 2);
    for (run_id, message) in holders {
        let error = Error::RepositoryCheckoutCoordinationBusy { run_id };
        let ipc = IpcError::from(&error);
        assert_eq!(ipc.code, IpcErrorCode::RepositoryCheckoutCoordinationBusy);
        assert_eq!(ipc.message, message);
        assert_eq!(serde_json::to_value(ipc.code).unwrap().as_str(), Some(error.code()));
        assert!(ipc.refusal.is_none());
    }
    let generic = Error::RepositoryLeaseBusy;
    let ipc = IpcError::from(&generic);
    assert_eq!(ipc.code, IpcErrorCode::Busy);
    assert_eq!(ipc.message, "repository lease is busy; holder: unknown");
    assert_eq!(
        ipc.refusal,
        Some(ngg::error::refusal::IpcRefusal::Busy {
            reason: ngg::error::refusal::IpcBusyRefusal::RepositoryLease
        })
    );
}

#[test]
fn agent_run_errors_keep_distinct_ipc_codes_and_refusals() {
    let cases = [
        (
            AgentRunError::InvalidRequest {
                site: shared_errors::InvalidRequestSite::LaunchContextMismatch,
            },
            IpcErrorCode::AgentRunInvalidRequest,
        ),
        (
            AgentRunError::InvalidRequestField { field: AgentRunRequestField::TaskRef },
            IpcErrorCode::AgentRunInvalidRequestField,
        ),
        (AgentRunError::ModelRequired, IpcErrorCode::AgentRunModelRequired),
        (AgentRunError::NotFound { run_id: "run".into() }, IpcErrorCode::AgentRunNotFound),
        (
            AgentRunError::InvalidTransition { from: "queued".into(), to: "running".into() },
            IpcErrorCode::AgentRunInvalidTransition,
        ),
        (
            AgentRunError::RevisionConflict { run_id: "run".into() },
            IpcErrorCode::AgentRunRevisionConflict,
        ),
        (
            AgentRunError::AlreadyAdmitted { run_id: "run".into() },
            IpcErrorCode::AgentRunAlreadyAdmitted,
        ),
        (AgentRunError::StepConflict { run_id: "run".into() }, IpcErrorCode::AgentRunStepConflict),
        (AgentRunError::Capacity, IpcErrorCode::AgentRunCapacity),
        (AgentRunError::PoolCooling, IpcErrorCode::AgentRunPoolCooling),
        (AgentRunError::PoolNoAccounts, IpcErrorCode::AgentRunPoolNoAccounts),
        (
            AgentRunError::LimitAttemptsExhausted {
                run_id: "run".into(),
                attempts: LIMIT_ATTEMPTS,
            },
            IpcErrorCode::AgentRunLimitAttemptsExhausted,
        ),
        (
            AgentRunError::PoolBindingCapExceeded {
                run_id: "run".into(),
                bindings: LIMIT_ATTEMPTS,
            },
            IpcErrorCode::AgentRunPoolBindingCapExceeded,
        ),
        (
            AgentRunError::IsolationUnavailable {
                required: "microVm".into(),
                micro_vm_refusal: None,
            },
            IpcErrorCode::AgentRunIsolationUnavailable,
        ),
        (
            AgentRunError::FilteredWorktreeUnavailable {
                driver: "fixture".into(),
                path_count: FILTERED_PATH_COUNT,
            },
            IpcErrorCode::AgentRunFilteredWorktreeUnavailable,
        ),
        (
            AgentRunError::SessionUnavailable { run_id: "run".into() },
            IpcErrorCode::AgentRunSessionUnavailable,
        ),
        (
            AgentRunError::LeaseOccupied { owner: "owner".into(), task_id: "task".into() },
            IpcErrorCode::AgentRunLeaseOccupied,
        ),
        (
            AgentRunError::LeaseFenced { run_id: "run".into(), attempt: 1 },
            IpcErrorCode::AgentRunLeaseFenced,
        ),
        (
            AgentRunError::WorktreeChanged { run_id: "run".into() },
            IpcErrorCode::AgentRunWorktreeChanged,
        ),
        (AgentRunError::RunnerLost { run_id: "run".into() }, IpcErrorCode::AgentRunRunnerLost),
        (
            AgentRunError::RunFailed { run_id: "run".into(), failure: "runnerFailed".into() },
            IpcErrorCode::AgentRunFailed,
        ),
        (
            AgentRunError::InputUnavailable { run_id: "run".into() },
            IpcErrorCode::AgentRunInputUnavailable,
        ),
        (
            AgentRunError::ArtifactReferenceRequired { run_id: "run".into() },
            IpcErrorCode::AgentRunArtifactReferenceRequired,
        ),
        (
            AgentRunError::OutputTerminalMissing { run_id: "run".into() },
            IpcErrorCode::AgentRunOutputTerminalMissing,
        ),
        (AgentRunError::NoOutput { run_id: "run".into() }, IpcErrorCode::AgentRunNoOutput),
        (
            AgentRunError::OutputInvalid {
                run_id: "run".into(),
                cause: Box::new(AgentRunOutputInvalidCause::TextBudget),
            },
            IpcErrorCode::AgentRunOutputInvalid,
        ),
        (AgentRunError::OutputUnread { run_id: "run".into() }, IpcErrorCode::AgentRunOutputUnread),
        (AgentRunError::OutputRetentionCapacity, IpcErrorCode::AgentRunOutputRetentionCapacity),
        (
            AgentRunError::StopUnconfirmed { run_id: "run".into() },
            IpcErrorCode::AgentRunStopUnconfirmed,
        ),
        (AgentRunError::Persistence, IpcErrorCode::AgentRunPersistence),
        (AgentRunError::RandomUnavailable, IpcErrorCode::AgentRunRandomUnavailable),
        (
            AgentRunError::AccountCredentialUnavailable,
            IpcErrorCode::AgentRunAccountCredentialUnavailable,
        ),
        (AgentRunError::SubscriptionRefreshFailed, IpcErrorCode::AgentRunSubscriptionRefreshFailed),
    ];
    let mapped = shared_errors::ERROR_CODES
        .iter()
        .filter(|code| {
            code.starts_with("agent_run_") && !code.starts_with(AGENT_RUN_HOST_CODE_PREFIX)
        })
        .count();
    assert!(mapped > 0);
    assert_eq!(cases.len(), EXPECTED_AGENT_RUN_ERROR_CODE_COUNT);
    assert_eq!(mapped, EXPECTED_AGENT_RUN_ERROR_CODE_COUNT);
    for (reason, expected) in cases {
        let error = Error::AgentRun { reason };
        let ipc = IpcError::from(&error);
        assert_eq!(ipc.code, expected);
        assert_eq!(serde_json::to_value(ipc.code).unwrap().as_str(), Some(error.code()));
        assert!(ipc.refusal.expect("agent run refusal").matches_code(error.code()));
    }
}

#[test]
fn agent_history_errors_keep_distinct_typed_ipc_codes() {
    let cases = [
        (AgentHistoryRejection::InvalidRequest, IpcErrorCode::AgentHistoryInvalidRequest),
        (
            AgentHistoryRejection::InvalidRetentionSettings,
            IpcErrorCode::AgentHistoryInvalidRetentionSettings,
        ),
        (
            AgentHistoryRejection::ArtifactMissing { artifact_id: "artifact".into() },
            IpcErrorCode::AgentHistoryArtifactMissing,
        ),
        (
            AgentHistoryRejection::ArtifactDigestMismatch { artifact_id: "artifact".into() },
            IpcErrorCode::AgentHistoryArtifactDigestMismatch,
        ),
        (AgentHistoryRejection::ArtifactCapacity, IpcErrorCode::AgentHistoryArtifactCapacity),
        (AgentHistoryRejection::StorageUnavailable, IpcErrorCode::AgentHistoryStorageUnavailable),
    ];
    assert_eq!(cases.len(), EXPECTED_AGENT_HISTORY_ERROR_CODE_COUNT);
    assert_eq!(
        shared_errors::ERROR_CODES.iter().filter(|code| code.starts_with("agent_history_")).count(),
        EXPECTED_AGENT_HISTORY_ERROR_CODE_COUNT
    );
    for (reason, code) in cases {
        let error = Error::AgentHistory { reason };
        let ipc = IpcError::from(&error);
        assert_eq!(ipc.code, code);
        assert_eq!(
            serde_json::to_value(code).expect("code serialization").as_str(),
            Some(error.code())
        );
    }
}

#[test]
fn agent_tooling_errors_keep_distinct_ipc_codes_and_refusals() {
    let cases = [
        (AgentToolingRejection::Denied, IpcErrorCode::AgentToolingDenied),
        (AgentToolingRejection::StaleGrant, IpcErrorCode::AgentToolingStaleGrant),
        (AgentToolingRejection::TimedOut, IpcErrorCode::AgentToolingTimedOut),
        (AgentToolingRejection::Cancelled, IpcErrorCode::AgentToolingCancelled),
        (AgentToolingRejection::RejectedResult, IpcErrorCode::AgentToolingRejectedResult),
        (AgentToolingRejection::PathRejected, IpcErrorCode::AgentToolingPathRejected),
        (AgentToolingRejection::ModelRejected, IpcErrorCode::AgentToolingModelRejected),
        (AgentToolingRejection::ModelUnavailable, IpcErrorCode::AgentToolingModelUnavailable),
        (AgentToolingRejection::LimitExceeded, IpcErrorCode::AgentToolingLimitExceeded),
        (AgentToolingRejection::ProtocolRejected, IpcErrorCode::AgentToolingProtocolRejected),
        (
            AgentToolingRejection::StreamRejected { cause: AgentStreamRejection::RecordNotJson },
            IpcErrorCode::AgentToolingStreamRejected,
        ),
        (
            AgentToolingRejection::ServerActivationRejected,
            IpcErrorCode::AgentToolingServerActivationRejected,
        ),
        (
            AgentToolingRejection::ServerLaunchRejected,
            IpcErrorCode::AgentToolingServerLaunchRejected,
        ),
    ];
    let mapped =
        shared_errors::ERROR_CODES.iter().filter(|code| code.starts_with("agent_tooling_")).count();
    assert!(mapped > 0);
    assert_eq!(cases.len(), mapped);
    for (reason, expected) in cases {
        let error = Error::AgentTooling { reason };
        let ipc = IpcError::from(&error);
        assert_eq!(ipc.code, expected);
        assert_eq!(serde_json::to_value(ipc.code).unwrap().as_str(), Some(error.code()));
        assert!(ipc.refusal.expect("agent tooling refusal").matches_code(error.code()));
    }
}

#[test]
fn formerly_unknown_shared_errors_keep_specific_ipc_codes() {
    let cases = [
        (
            Error::FileInspectionRefused {
                path: "large.txt".to_owned(),
                reason: "file exceeds the inspection size limit",
            },
            IpcErrorCode::FileInspectionRefused,
        ),
        (
            Error::ReviewPrecomputeFailed {
                pull_request_id: "pr".into(),
                head_oid: "head".into(),
                source: Box::new(Error::Validation { reason: "analysis failed".into() }),
            },
            IpcErrorCode::ReviewPrecomputeFailed,
        ),
        (
            Error::ReviewAnalysisStale {
                pull_request_id: "pr".into(),
                requested_head_oid: "old".into(),
                current_head_oid: "new".into(),
            },
            IpcErrorCode::ReviewAnalysisStale,
        ),
        (Error::RepositoryLeaseHandoffRefused, IpcErrorCode::RepositoryLeaseHandoffRefused),
        (Error::CliOutputClosed, IpcErrorCode::CliOutputClosed),
        (Error::StoreClosed, IpcErrorCode::StoreClosed),
        (Error::RebasePlanEmpty, IpcErrorCode::RebasePlanEmpty),
        (
            Error::RebasePlanCommitOutsideRange { oid: "outside".into() },
            IpcErrorCode::RebasePlanCommitOutsideRange,
        ),
        (
            Error::RebasePlanDuplicateCommit { oid: "duplicate".into() },
            IpcErrorCode::RebasePlanDuplicateCommit,
        ),
        (
            Error::RebasePlanMissingCommit { oid: "missing".into() },
            IpcErrorCode::RebasePlanMissingCommit,
        ),
        (
            Error::RebasePlanIllegalReorder { merge_oid: "merge".into() },
            IpcErrorCode::RebasePlanIllegalReorder,
        ),
        (Error::RebaseRangeEmpty, IpcErrorCode::RebaseRangeEmpty),
        (
            Error::RebaseRangeContainsMerge { merge_oid: "merge".into() },
            IpcErrorCode::RebaseRangeContainsMerge,
        ),
        (
            Error::RebaseConflict {
                commit_oid: "commit".into(),
                paths: vec!["conflict".into()],
                sequencer_path: PathBuf::from("sequencer"),
            },
            IpcErrorCode::RebaseConflict,
        ),
        (
            Error::BranchRemoval { reason: Box::new(BranchRemovalRejection::BaseRefMalformed) },
            IpcErrorCode::BranchRemoval,
        ),
        (
            Error::WorktreeRemoveIgnored { worktree_path: "private/path".into(), count: 2 },
            IpcErrorCode::WorktreeRemoveIgnored,
        ),
        (
            Error::WorktreeRemoveDirtyCounts {
                worktree_path: "private/path".into(),
                modified: 1,
                untracked: 2,
            },
            IpcErrorCode::WorktreeRemoveDirty,
        ),
        (
            Error::SubmoduleUrlUnusable {
                operation: "init_submodule",
                path: "submodule".into(),
                reason: SubmoduleUrlRefusal::Missing,
            },
            IpcErrorCode::SubmoduleUrlUnusable,
        ),
        (
            Error::SubtreeTrailerMalformed {
                commit_oid: "commit".into(),
                reason: SubtreeTrailerRejection::PrefixEmpty,
            },
            IpcErrorCode::SubtreeTrailerMalformed,
        ),
        (
            Error::SubtreeMutationRefused {
                operation: "add_subtree",
                prefix: "vendor/lib".into(),
                reason: SubtreeMutationRefusal::PrefixAbsolute,
            },
            IpcErrorCode::SubtreeMutationRefused,
        ),
        (
            Error::GitRefNotFound { operation: "resolve", git_ref: "missing".into() },
            IpcErrorCode::GitRefNotFound,
        ),
        (
            Error::SubmoduleRemovalRefused {
                path: "submodule".into(),
                reason: SubmoduleRemovalRefusal::GitmodulesSectionMissing,
            },
            IpcErrorCode::SubmoduleRemovalRefused,
        ),
        (
            Error::StashMutationRefused {
                operation: "apply_stash",
                reason: StashMutationRefusal::NoLocalChanges,
            },
            IpcErrorCode::StashMutationRefused,
        ),
        (
            Error::SubtreeRollbackFailed {
                operation: "add_subtree",
                prefix: "vendor/lib".into(),
                original: Box::new(Error::Git { operation: "merge", detail: "failed".into() }),
                rollback_detail: "failed".into(),
            },
            IpcErrorCode::SubtreeRollbackFailed,
        ),
    ];
    assert!(!cases.is_empty());
    for (error, expected) in cases {
        assert_eq!(IpcError::from(error).code, expected);
    }
}

#[test]
fn repository_lease_failures_keep_distinct_ipc_codes() {
    let cases = [
        (
            Error::RepositoryLeaseForeignControlRecord,
            IpcErrorCode::RepositoryLeaseForeignControlRecord,
        ),
        (Error::RepositoryLeaseForeignOwner, IpcErrorCode::RepositoryLeaseForeignOwner),
        (Error::RepositoryLeaseCapacity, IpcErrorCode::RepositoryLeaseCapacity),
        (Error::RepositoryLeaseInvalidInput, IpcErrorCode::RepositoryLeaseInvalidInput),
        (Error::RepositoryLeaseInvalidClock, IpcErrorCode::RepositoryLeaseInvalidClock),
        (
            Error::RepositoryLeaseGenerationExhausted,
            IpcErrorCode::RepositoryLeaseGenerationExhausted,
        ),
        (Error::RepositoryLeaseRandomUnavailable, IpcErrorCode::RepositoryLeaseRandomUnavailable),
    ];
    assert_eq!(cases.len(), 7);
    for (error, expected) in cases {
        assert_eq!(IpcError::from(error).code, expected);
    }
}

#[test]
fn advisory_corpus_sync_busy_keeps_distinct_ipc_code() {
    let error = Error::AdvisoryCorpusSyncBusy;
    let ipc = IpcError::from(&error);

    assert_eq!(ipc.code, IpcErrorCode::AdvisoryCorpusSyncBusy);
    assert_eq!(serde_json::to_value(ipc.code).unwrap().as_str(), Some(error.code()));
    assert_eq!(error.class(), shared_errors::ErrorClass::Busy);
}

#[test]
fn stale_hunk_selection_keeps_a_distinct_ipc_code_and_conflict_class() {
    let error = Error::StaleHunkSelection;
    let ipc = IpcError::from(&error);
    assert_eq!(ipc.code, IpcErrorCode::StaleHunkSelection);
    assert_eq!(serde_json::to_value(ipc.code).unwrap().as_str(), Some(error.code()));
    assert_eq!(error.code(), "stale_hunk_selection");
    assert_eq!(error.class(), shared_errors::ErrorClass::Conflict);
}

#[test]
fn daemon_database_incompatibility_keeps_migration_category_and_remedy() {
    let error = Error::DaemonDatabaseNewer {
        client_version: "gv-new".to_owned(),
        daemon_version: "daemon-old".to_owned(),
        version_found: 126,
        version_expected: 125,
    };
    let message = error.to_string();
    let ipc = IpcError::from(error);
    assert_eq!(ipc.code, IpcErrorCode::Migration);
    assert_eq!(ipc.message, message);
    assert!(ipc.message.contains("gv/client gv-new; daemon daemon-old"));
    assert!(ipc.message.contains("database schema 126; supported schema 125"));
    assert!(
        ipc.message
            .contains("Drain active work; deploy compatible gv + gitvane-daemon; restart daemon")
    );
}

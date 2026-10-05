use crate::{AgentRunError, Error, TransportCause};

pub const PROVIDER_RESPONSE_FAILURE_CODE: &str = "provider_response";
pub const PROVIDER_FAILURE_CODE: &str = "provider";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorClass {
    InvalidInput,
    NotFound,
    Refused,
    Conflict,
    Busy,
    Credential,
    Transport,
    Internal,
}

impl ErrorClass {
    pub const ALL: [ErrorClass; 8] = [
        ErrorClass::InvalidInput,
        ErrorClass::NotFound,
        ErrorClass::Refused,
        ErrorClass::Conflict,
        ErrorClass::Busy,
        ErrorClass::Credential,
        ErrorClass::Transport,
        ErrorClass::Internal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ErrorClass::InvalidInput => "invalid_input",
            ErrorClass::NotFound => "not_found",
            ErrorClass::Refused => "refused",
            ErrorClass::Conflict => "conflict",
            ErrorClass::Busy => "busy",
            ErrorClass::Credential => "credential",
            ErrorClass::Transport => "transport",
            ErrorClass::Internal => "internal",
        }
    }
}

macro_rules! define_error_codes {
    ($($pattern:pat => $code:expr, $class:ident,)+) => {
        pub const ERROR_CODES: &[&str] = &[$($code,)+];
        pub const ERROR_CLASSES: &[ErrorClass] = &[$(ErrorClass::$class,)+];

        pub fn error_class_for_code(code: &str) -> Option<ErrorClass> {
            ERROR_CODES.iter().zip(ERROR_CLASSES).find_map(|(candidate, class)| {
                if *candidate == code { Some(*class) } else { None }
            })
        }

        pub fn canonical_error_code(code: &str) -> Option<&'static str> {
            ERROR_CODES.iter().copied().find(|candidate| *candidate == code)
        }

        impl Error {
            pub fn code(&self) -> &'static str {
                match self {
                    Error::Dispatch { source, .. } => source.code(),
                    $($pattern => $code,)+
                }
            }

            pub fn class(&self) -> ErrorClass {
                match self {
                    Error::Dispatch { source, .. } => source.class(),
                    $($pattern => ErrorClass::$class,)+
                }
            }
        }
    };
}

define_error_codes! {
    Error::MicroVmRefused { .. } => "microvm_refused", Refused,
    Error::MicroVmFailed { .. } => "microvm_failed", Internal,
    Error::MicroVmTeardown { .. } => "microvm_teardown", Internal,
    Error::AgentRun { reason: AgentRunError::InvalidRequest } => "agent_run_invalid_request", InvalidInput,
    Error::AgentRun { reason: AgentRunError::NotFound { .. } } => "agent_run_not_found", NotFound,
    Error::AgentRun { reason: AgentRunError::InvalidTransition { .. } } => "agent_run_invalid_transition", Refused,
    Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } } => "agent_run_revision_conflict", Conflict,
    Error::AgentRun { reason: AgentRunError::StepConflict { .. } } => "agent_run_step_conflict", Conflict,
    Error::AgentRun { reason: AgentRunError::Capacity } => "agent_run_capacity", Busy,
    Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } } => "agent_run_isolation_unavailable", Refused,
    Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } } => "agent_run_session_unavailable", NotFound,
    Error::AgentRun { reason: AgentRunError::LeaseOccupied { .. } } => "agent_run_lease_occupied", Busy,
    Error::AgentRun { reason: AgentRunError::LeaseFenced { .. } } => "agent_run_lease_fenced", Refused,
    Error::AgentRun { reason: AgentRunError::WorktreeChanged { .. } } => "agent_run_worktree_changed", Conflict,
    Error::AgentRun { reason: AgentRunError::RunnerLost { .. } } => "agent_run_runner_lost", Conflict,
    Error::AgentRun { reason: AgentRunError::StopUnconfirmed { .. } } => "agent_run_stop_unconfirmed", Conflict,
    Error::AgentRun { reason: AgentRunError::Persistence } => "agent_run_persistence", Internal,
    Error::AgentRun { reason: AgentRunError::RandomUnavailable } => "agent_run_random_unavailable", Internal,
    Error::ConflictAgentRefused { .. } => "conflict_agent_refused", Refused,
    Error::HistoryPurgeRefused { .. } => "history_purge_refused", Refused,
    Error::HistoryPurgeRefMoved { .. } => "history_purge_ref_moved", Conflict,
    Error::HistoryPurgePlanChanged => "history_purge_plan_changed", Conflict,
    Error::HistoryPurgeMalformedRemoteRef { .. } => "history_purge_malformed_remote_ref", InvalidInput,
    Error::BranchIntegration { .. } => "branch_integration", Refused,
    Error::ReviewPartiallySubmitted { .. } => "review_partially_submitted", Conflict,
    Error::Authentication { .. } => "authentication", Credential,
    Error::Transport { cause: TransportCause::Dns, .. } => "transport_dns", Transport,
    Error::Transport { cause: TransportCause::Unreachable, .. } => "transport_unreachable", Transport,
    Error::Transport { cause: TransportCause::ConnectionRefused, .. } => "transport_connection_refused", Transport,
    Error::Transport { cause: TransportCause::TimedOut, .. } => "transport_timeout", Transport,
    Error::Transport { cause: TransportCause::HostKey, .. } => "transport_host_key", Transport,
    Error::Transport { cause: TransportCause::RepositoryNotFound, .. } => "transport_repository_not_found", Transport,
    Error::Transport { cause: TransportCause::Protocol, .. } => "transport_protocol", Transport,
    Error::Transport { cause: TransportCause::Other, .. } => "transport", Transport,
    Error::Validation { .. } => "validation", InvalidInput,
    Error::ProviderResponseField { .. } => "provider_response_field", Transport,
    Error::RevisionNotFound { .. } => "revision_not_found", NotFound,
    Error::RevisionInvalid { .. } => "revision_invalid", InvalidInput,
    Error::RevisionAmbiguous { .. } => "revision_ambiguous", InvalidInput,
    Error::RevisionNotCommit { .. } => "revision_not_commit", InvalidInput,
    Error::HunkIdInvalid => "hunk_id_invalid", InvalidInput,
    Error::HunkIdStale { .. } => "hunk_id_stale", Conflict,
    Error::RateLimited { .. } => "rate_limited", Transport,
    Error::YouTrackRateLimited { .. } => "youtrack_rate_limited", Transport,
    Error::ProviderResponse { .. } => PROVIDER_RESPONSE_FAILURE_CODE, Transport,
    Error::Provider { .. } => PROVIDER_FAILURE_CODE, Transport,
    Error::WorktreeOccupiedByAgent { .. } => "worktree_occupied_by_agent", Busy,
    Error::RepositoryLeaseHandoffRefused => "repository_lease_handoff_refused", Refused,
    Error::RepositoryScopeBusy => "repository_scope_busy", Busy,
    Error::RepositoryLeaseStateUnavailable => "repository_lease_state_unavailable", Internal,
    Error::RepositoryLeaseClosed { .. } => "repository_lease_closed", Refused,
    Error::RepositoryLeasePending { .. } => "repository_lease_pending", Conflict,
    Error::RepositoryLeaseFenced { .. } => "repository_lease_fenced", Refused,
    Error::RepositoryLeaseMalformedControlRecord { .. } => "repository_lease_malformed_control_record", Internal,
    Error::RepositoryLeaseNotFound => "repository_lease_not_found", NotFound,
    Error::RepositoryLeaseForeignOwner => "repository_lease_foreign_owner", Refused,
    Error::RepositoryLeaseCapacity => "repository_lease_capacity", Busy,
    Error::RepositoryLeaseInvalidInput => "repository_lease_invalid_input", InvalidInput,
    Error::RepositoryLeaseInvalidClock => "repository_lease_invalid_clock", Internal,
    Error::RepositoryLeaseGenerationExhausted => "repository_lease_generation_exhausted", Internal,
    Error::RepositoryLeaseRandomUnavailable => "repository_lease_random_unavailable", Internal,
    Error::AgentLeaseNotFound { .. } => "agent_lease_not_found", NotFound,
    Error::RemoteTransport { .. } => "remote_transport", Transport,
    Error::RemoteProtocol { .. } => "remote_protocol", Transport,
    Error::RemoteWatchRetriesExhausted { .. } => "remote_watch_retries_exhausted", Transport,
    Error::RemoteCleanupLockPoisoned => "remote_cleanup_lock_poisoned", Internal,
    Error::RemoteClone { .. } => "remote_clone", Transport,
    Error::AccountRegistry { .. } => "account_registry", Refused,
    Error::RemoteDaemonArtifactUnavailable => "remote_daemon_artifact_unavailable", Transport,
    Error::Repo { .. } => "repo", Internal,
    Error::CliOutputClosed => "cli_output_closed", Internal,
    Error::RepositoryNotFound { .. } => "repository_not_found", NotFound,
    Error::Git { .. } => "git", Internal,
    Error::GitSubprocessTimeout { .. } => "git_subprocess_timeout", Transport,
    Error::OutputLimitExceeded { .. } => "output_limit_exceeded", Refused,
    Error::TagCountLimitExceeded { .. } => "tag_count_limit_exceeded", Refused,
    Error::BranchRemovalBackupRefMalformed { .. } => "branch_removal_backup_ref_malformed", InvalidInput,
    Error::GitExit { .. } => "git_exit", Internal,
    Error::StructuralHelperUnavailable { .. } => "structural_helper_unavailable", Internal,
    Error::StructuralHelperCleanup { .. } => "structural_helper_cleanup", Internal,
    Error::Diff { .. } => "diff", Internal,
    Error::WorktreeWipUnrelatedHistories => "worktree_wip_unrelated_histories", InvalidInput,
    Error::Staging { .. } => "staging", Internal,
    Error::Rebase { .. } => "rebase", Internal,
    Error::RebaseInProgress => "rebase_in_progress", Refused,
    Error::RebasePlanEmpty => "rebase_plan_empty", InvalidInput,
    Error::RebasePlanCommitOutsideRange { .. } => "rebase_plan_commit_outside_range", InvalidInput,
    Error::RebasePlanDuplicateCommit { .. } => "rebase_plan_duplicate_commit", InvalidInput,
    Error::RebasePlanMissingCommit { .. } => "rebase_plan_missing_commit", InvalidInput,
    Error::RebasePlanIllegalReorder { .. } => "rebase_plan_illegal_reorder", InvalidInput,
    Error::RebaseConflict { .. } => "rebase_conflict", Conflict,
    Error::MergeConflict { .. } => "merge_conflict", Conflict,
    Error::StackRestackConflict { .. } => "stack_restack_conflict", Conflict,
    Error::Conflict { .. } => "conflict", Conflict,
    Error::Worktree { .. } => "worktree", Internal,
    Error::WorktreeRollbackFailed { .. } => "worktree_rollback_failed", Internal,
    Error::LocalCheckCleanupFailed { .. } => "local_check_cleanup_failed", Internal,
    Error::WorktreeLockedByAgent { .. } => "worktree_locked_by_agent", Busy,
    Error::Store { .. } => "store", Internal,
    Error::RecordNotFound { .. } => "record_not_found", NotFound,
    Error::Migration { .. } => "migration", Internal,
    Error::PeerDatabaseOlder { .. } => "peer_database_older", Refused,
    Error::PeerDatabaseNewer { .. } => "peer_database_newer", Refused,
    Error::Agent { .. } => "agent", Internal,
    Error::Ipc { .. } => "ipc", Internal,
    Error::CheckoutRefused { .. } => "checkout_refused", Refused,
    Error::Commit { .. } => "commit", Internal,
    Error::PushNonFastForward { .. } => "push_non_fast_forward", Conflict,
    Error::PushRejected { .. } => "push_rejected", Conflict,
    Error::RemoteBranchDeleteRefused { .. } => "remote_branch_delete_refused", Refused,
    Error::MissingCredential { .. } => "missing_credential", Credential,
    Error::CredentialFile { .. } => "credential_file", Refused,
    Error::RepositoryUriInvalid { .. } => "repository_uri_invalid", InvalidInput,
    Error::RepositoryEndpointUnsupported { .. } => "repository_endpoint_unsupported", InvalidInput,
    Error::RepositoryNotInSession { .. } => "repository_not_in_session", Refused,
    Error::RepositoryPathUnavailable { .. } => "repository_path_unavailable", NotFound,
    Error::GitDirectoryAccessRefused { .. } => "git_directory_access_refused", Refused,
    Error::NonRegularFileAccessRefused { .. } => "non_regular_file_access_refused", Refused,
    Error::ExecutableFileAccessRefused { .. } => "executable_file_access_refused", Refused,
    Error::WorkdirFileReplaced { .. } => "workdir_file_replaced", Refused,
    Error::GraphCursorRejected { .. } => "graph_cursor_rejected", InvalidInput,
    Error::JobCancelled { .. } => "job_cancelled", Refused,
    Error::ReviewAnalysisCancelled => "review_analysis_cancelled", Refused,
    Error::ReviewAnalysisInventoryLimitExceeded { .. } => "review_analysis_inventory_limit_exceeded", Refused,
    Error::JobNotFound { .. } => "job_not_found", NotFound,
    Error::SchedulerSaturated { .. } => "scheduler_saturated", Busy,
    Error::HistoryPinRetirementOverflow { .. } => "history_pin_retirement_overflow", Internal,
    Error::ReviewPrecomputeCapacityBusy { .. } => "review_precompute_capacity_busy", Busy,
    Error::ReviewPrecomputeRuntimeUnavailable => "review_precompute_runtime_unavailable", Internal,
    Error::ReviewPrecomputeFailed { .. } => "review_precompute_failed", Internal,
    Error::RemoteRequestCapacityBusy => "remote_request_capacity_busy", Busy,
    Error::ViewStateRecovery { .. } => "view_state_recovery", Refused,
    Error::WorkingFileStale { .. } => "working_file_stale", Refused,
    Error::WorkingFileUnsupported { .. } => "working_file_unsupported", Refused,
    Error::WorkingFilePublished { .. } => "working_file_published", Refused,
    Error::WorkingFile { .. } => "working_file", Internal,
    Error::ResetRefused { .. } => "reset_refused", Refused,
    Error::BranchUpstreamRefused { .. } => "branch_upstream_refused", Refused,
    Error::BranchRenameRefused { .. } => "branch_rename_refused", Refused,
    Error::BranchMutationRefused { .. } => "branch_mutation_refused", Refused,
    Error::TagExists { .. } => "tag_exists", Refused,
    Error::TagTargetInvalid { .. } => "tag_target_invalid", InvalidInput,
    Error::PatchRejected { .. } => "patch_rejected", Refused,
    Error::PatchPathRefused { .. } => "patch_path_refused", Refused,
    Error::PatchConflict { .. } => "patch_conflict", Conflict,
    Error::StagePathIgnored { .. } => "stage_path_ignored", Refused,
    Error::StagePathspecUnmatched { .. } => "stage_pathspec_unmatched", InvalidInput,
    Error::WorktreeLockRefused { .. } => "worktree_lock_refused", Refused,
    Error::WorktreeRemoveDirty { .. } => "worktree_remove_dirty", Refused,
    Error::WorktreeRemoveIgnored { .. } => "worktree_remove_ignored", Refused,
    Error::WorktreeNotAWorkingTree { .. } => "worktree_not_a_working_tree", NotFound,
    Error::WorktreeRemoveLocked { .. } => "worktree_remove_locked", Refused,
    Error::WorktreeRemoveSymlink { .. } => "worktree_remove_symlink", Refused,
    Error::WorktreeStagedDeletionFailed { .. } => "worktree_staged_deletion_failed", Internal,
    Error::WorktreeBranchCheckedOut { .. } => "worktree_branch_checked_out", Refused,
    Error::RevertRefused { .. } => "revert_refused", Refused,
    Error::RevertMainlineRequired { .. } => "revert_mainline_required", Refused,
    Error::RevertConflict { .. } => "revert_conflict", Conflict,
    Error::RevertMainlineInvalid { .. } => "revert_mainline_invalid", InvalidInput,
    Error::HistoryEditRefused { .. } => "history_edit_refused", Refused,
    Error::WorktreeRemovalPartiallySucceeded { .. } => "worktree_removal_partially_succeeded", Internal,
    Error::ReviewAnchor { .. } => "review_anchor", Refused,
    Error::ReviewCapture { .. } => "review_capture", Refused,
    Error::ReviewRepository { .. } => "review_repository", Refused,
    Error::LocalReviewRefused { .. } => "local_review_refused", Refused,
    Error::PullRequestStart { .. } => "pull_request_start", Refused,
    Error::ReviewOrderRules { .. } => "review_order_rules", Refused,
    Error::DependencyInsights { .. } => "dependency_insights", Refused,
    Error::Stack { .. } => "stack", Refused,
    Error::StructuralIdentity { .. } => "structural_identity", InvalidInput,
    Error::StackCheckoutRefreshFailed { .. } => "stack_checkout_refresh_failed", Internal,
    Error::BranchHygiene { .. } => "branch_hygiene", Refused,
    Error::BranchRemoval { .. } => "branch_removal", Refused,
    Error::SavedPrView { .. } => "saved_pr_view", Refused,
    Error::LeaseSettlement { .. } => "lease_settlement", Internal,
    Error::RepositoryConfiguration { .. } => "repository_configuration", Refused,
    Error::SubmoduleUrlUnusable { .. } => "submodule_url_unusable", Refused,
    Error::SubtreeTrailerMalformed { .. } => "subtree_trailer_malformed", InvalidInput,
    Error::SubtreeMutationRefused { .. } => "subtree_mutation_refused", Refused,
    Error::SubtreeMergeConflict { .. } => "subtree_merge_conflict", Conflict,
    Error::GitRefNotFound { .. } => "git_ref_not_found", NotFound,
    Error::SubmoduleRemovalRefused { .. } => "submodule_removal_refused", Refused,
    Error::StashMutationRefused { .. } => "stash_mutation_refused", Refused,
    Error::SubtreeRollbackFailed { .. } => "subtree_rollback_failed", Internal,
}

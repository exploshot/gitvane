pub mod refusal;

use refusal::IpcRefusal;
use serde::Serialize;
use specta::Type;

const LEASE_SETTLEMENT_MESSAGE: &str = "repository lease settlement failed";
pub const PROVIDER_RESPONSE_FAILURE_CODE: &str = "provider_response";
pub const PROVIDER_FAILURE_CODE: &str = "provider";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum IpcErrorCode {
    Repo,
    Git,
    Diff,
    Staging,
    Rebase,
    Conflict,
    Worktree,
    WorktreeOccupiedByAgent,
    WorktreeLockedByAgent,
    AgentLeaseNotFound,
    Store,
    Migration,
    Provider,
    Agent,
    Ipc,
    Validation,
    RepositoryUriInvalid,
    RepositoryEndpointUnsupported,
    GitDirectoryAccessRefused,
    NonRegularFileAccessRefused,
    ExecutableFileAccessRefused,
    WorkdirFileReplaced,
    Credential,
    Transport,
    Checkout,
    Commit,
    PushNonFastForward,
    PushRejected,
    RemoteBranchDeleteRefused,
    GraphCursor,
    JobCancelled,
    JobNotFound,
    SchedulerSaturated,
    ViewStateRecovery,
    WorkingFileStale,
    WorkingFileUnsupported,
    WorkingFilePublished,
    WorkingFile,
    ResetRefused,
    BranchRenameRefused,
    BranchUpstreamRefused,
    TagExists,
    TagTargetInvalid,
    PatchRejected,
    PatchPathRefused,
    PatchConflict,
    WorktreeLockRefused,
    RevertRefused,
    RevertConflict,
    RevertMainlineInvalid,
    HistoryEditRefused,
    WorktreeRemovalPartiallySucceeded,
    RemoteProtocol,
    RemoteClone,
    RemoteConnect,
    RemoteDaemonArtifactUnavailable,
    SshConfig,
    RemoteDirectory,
    RemoteHostSpecs,
    RepositoryConfiguration,
    AccountRegistry,
    ReviewAnchorRejected,
    ReviewCaptureRejected,
    ReviewRepositoryRejected,
    PullRequestStartRefused,
    ReviewOrderRulesRejected,
    DependencyInsightsRejected,
    SavedPrView,
    Stack,
    BranchHygiene,
    BranchIntegration,
    LeaseSettlement,
    NotFound,
    Unknown,
}

macro_rules! define_error_codes {
    ($($pattern:pat => $ipc:ident, $name:ident = $value:expr,)+) => {
        $(const $name: &str = $value;)+

        pub const ERROR_VARIANT_CODES: &[&str] = &[$($name,)+];

        pub fn error_variant_code(err: &shared_errors::Error) -> &'static str {
            match err {
                shared_errors::Error::Dispatch { source, .. } => error_variant_code(source),
                $($pattern => $name,)+
            }
        }

        fn ipc_error_code(err: &shared_errors::Error) -> IpcErrorCode {
            match err {
                shared_errors::Error::Dispatch { source, .. } => ipc_error_code(source),
                $($pattern => IpcErrorCode::$ipc,)+
            }
        }
    };
}

define_error_codes! {
    shared_errors::Error::BranchIntegration { .. } => BranchIntegration, ERROR_CODE_BRANCH_INTEGRATION = "branch_integration",
    shared_errors::Error::Authentication { .. } => Credential, ERROR_CODE_AUTHENTICATION = "authentication",
    shared_errors::Error::Transport { .. } => Transport, ERROR_CODE_TRANSPORT = "transport",
    shared_errors::Error::Validation { .. } => Validation, ERROR_CODE_VALIDATION = "validation",
    shared_errors::Error::HunkIdInvalid => Validation, ERROR_CODE_HUNK_ID_INVALID = "hunk_id_invalid",
    shared_errors::Error::HunkIdStale { .. } => Conflict, ERROR_CODE_HUNK_ID_STALE = "hunk_id_stale",
    shared_errors::Error::RateLimited { .. } => Provider, ERROR_CODE_RATE_LIMITED = "rate_limited",
    shared_errors::Error::ProviderResponse { .. } => Provider, ERROR_CODE_PROVIDER_RESPONSE = PROVIDER_RESPONSE_FAILURE_CODE,
    shared_errors::Error::Provider { .. } => Provider, ERROR_CODE_PROVIDER = PROVIDER_FAILURE_CODE,
    shared_errors::Error::WorktreeOccupiedByAgent { .. } => WorktreeOccupiedByAgent, ERROR_CODE_WORKTREE_OCCUPIED_BY_AGENT = "worktree_occupied_by_agent",
    shared_errors::Error::AgentLeaseNotFound { .. } => AgentLeaseNotFound, ERROR_CODE_AGENT_LEASE_NOT_FOUND = "agent_lease_not_found",
    shared_errors::Error::RepositoryLeaseHandoffRefused => Unknown, ERROR_CODE_REPOSITORY_LEASE_HANDOFF_REFUSED = "repository_lease_handoff_refused",
    shared_errors::Error::RemoteTransport { .. } => Transport, ERROR_CODE_REMOTE_TRANSPORT = "remote_transport",
    shared_errors::Error::RemoteProtocol { .. } => RemoteProtocol, ERROR_CODE_REMOTE_PROTOCOL = "remote_protocol",
    shared_errors::Error::RemoteClone { .. } => RemoteClone, ERROR_CODE_REMOTE_CLONE = "remote_clone",
    shared_errors::Error::AccountRegistry { .. } => AccountRegistry, ERROR_CODE_ACCOUNT_REGISTRY = "account_registry",
    shared_errors::Error::RemoteDaemonArtifactUnavailable => RemoteDaemonArtifactUnavailable, ERROR_CODE_REMOTE_DAEMON_ARTIFACT_UNAVAILABLE = "remote_daemon_artifact_unavailable",
    shared_errors::Error::Repo { .. } => Repo, ERROR_CODE_REPO = "repo",
    shared_errors::Error::Git { .. } => Git, ERROR_CODE_GIT = "git",
    shared_errors::Error::Diff { .. } => Diff, ERROR_CODE_DIFF = "diff",
    shared_errors::Error::Staging { .. } => Staging, ERROR_CODE_STAGING = "staging",
    shared_errors::Error::Rebase { .. } => Rebase, ERROR_CODE_REBASE = "rebase",
    shared_errors::Error::RebasePlanEmpty => Unknown, ERROR_CODE_REBASE_PLAN_EMPTY = "rebase_plan_empty",
    shared_errors::Error::RebasePlanCommitOutsideRange { .. } => Unknown, ERROR_CODE_REBASE_PLAN_COMMIT_OUTSIDE_RANGE = "rebase_plan_commit_outside_range",
    shared_errors::Error::RebasePlanDuplicateCommit { .. } => Unknown, ERROR_CODE_REBASE_PLAN_DUPLICATE_COMMIT = "rebase_plan_duplicate_commit",
    shared_errors::Error::RebasePlanMissingCommit { .. } => Unknown, ERROR_CODE_REBASE_PLAN_MISSING_COMMIT = "rebase_plan_missing_commit",
    shared_errors::Error::RebasePlanIllegalReorder { .. } => Unknown, ERROR_CODE_REBASE_PLAN_ILLEGAL_REORDER = "rebase_plan_illegal_reorder",
    shared_errors::Error::RebaseConflict { .. } => Unknown, ERROR_CODE_REBASE_CONFLICT = "rebase_conflict",
    shared_errors::Error::Conflict { .. } => Conflict, ERROR_CODE_CONFLICT = "conflict",
    shared_errors::Error::Worktree { .. } => Worktree, ERROR_CODE_WORKTREE = "worktree",
    shared_errors::Error::WorktreeLockedByAgent { .. } => WorktreeLockedByAgent, ERROR_CODE_WORKTREE_LOCKED_BY_AGENT = "worktree_locked_by_agent",
    shared_errors::Error::Store { .. } => Store, ERROR_CODE_STORE = "store",
    shared_errors::Error::RecordNotFound { .. } => NotFound, ERROR_CODE_RECORD_NOT_FOUND = "record_not_found",
    shared_errors::Error::Migration { .. } => Migration, ERROR_CODE_MIGRATION = "migration",
    shared_errors::Error::Agent { .. } => Agent, ERROR_CODE_AGENT = "agent",
    shared_errors::Error::Ipc { .. } => Ipc, ERROR_CODE_IPC = "ipc",
    shared_errors::Error::CheckoutRefused { .. } => Checkout, ERROR_CODE_CHECKOUT_REFUSED = "checkout_refused",
    shared_errors::Error::Commit { .. } => Commit, ERROR_CODE_COMMIT = "commit",
    shared_errors::Error::PushNonFastForward { .. } => PushNonFastForward, ERROR_CODE_PUSH_NON_FAST_FORWARD = "push_non_fast_forward",
    shared_errors::Error::PushRejected { .. } => PushRejected, ERROR_CODE_PUSH_REJECTED = "push_rejected",
    shared_errors::Error::RemoteBranchDeleteRefused { .. } => RemoteBranchDeleteRefused, ERROR_CODE_REMOTE_BRANCH_DELETE_REFUSED = "remote_branch_delete_refused",
    shared_errors::Error::MissingCredential { .. } => Credential, ERROR_CODE_MISSING_CREDENTIAL = "missing_credential",
    shared_errors::Error::CredentialFile { .. } => CredentialFileRefused, ERROR_CODE_CREDENTIAL_FILE = "credential_file",
    shared_errors::Error::RepositoryUriInvalid { .. } => RepositoryUriInvalid, ERROR_CODE_REPOSITORY_URI_INVALID = "repository_uri_invalid",
    shared_errors::Error::RepositoryEndpointUnsupported { .. } => RepositoryEndpointUnsupported, ERROR_CODE_REPOSITORY_ENDPOINT_UNSUPPORTED = "repository_endpoint_unsupported",
    shared_errors::Error::RepositoryNotInSession { .. } => Repo, ERROR_CODE_REPOSITORY_NOT_IN_SESSION = "repository_not_in_session",
    shared_errors::Error::GitDirectoryAccessRefused { .. } => GitDirectoryAccessRefused, ERROR_CODE_GIT_DIRECTORY_ACCESS_REFUSED = "git_directory_access_refused",
    shared_errors::Error::NonRegularFileAccessRefused { .. } => NonRegularFileAccessRefused, ERROR_CODE_NON_REGULAR_FILE_ACCESS_REFUSED = "non_regular_file_access_refused",
    shared_errors::Error::ExecutableFileAccessRefused { .. } => ExecutableFileAccessRefused, ERROR_CODE_EXECUTABLE_FILE_ACCESS_REFUSED = "executable_file_access_refused",
    shared_errors::Error::WorkdirFileReplaced { .. } => WorkdirFileReplaced, ERROR_CODE_WORKDIR_FILE_REPLACED = "workdir_file_replaced",
    shared_errors::Error::GraphCursorRejected { .. } => GraphCursor, ERROR_CODE_GRAPH_CURSOR_REJECTED = "graph_cursor_rejected",
    shared_errors::Error::JobCancelled { .. } => JobCancelled, ERROR_CODE_JOB_CANCELLED = "job_cancelled",
    shared_errors::Error::JobNotFound { .. } => JobNotFound, ERROR_CODE_JOB_NOT_FOUND = "job_not_found",
    shared_errors::Error::SchedulerSaturated { .. } => SchedulerSaturated, ERROR_CODE_SCHEDULER_SATURATED = "scheduler_saturated",
    shared_errors::Error::ViewStateRecovery { .. } => ViewStateRecovery, ERROR_CODE_VIEW_STATE_RECOVERY = "view_state_recovery",
    shared_errors::Error::WorkingFileStale { .. } => WorkingFileStale, ERROR_CODE_WORKING_FILE_STALE = "working_file_stale",
    shared_errors::Error::WorkingFileUnsupported { .. } => WorkingFileUnsupported, ERROR_CODE_WORKING_FILE_UNSUPPORTED = "working_file_unsupported",
    shared_errors::Error::WorkingFilePublished { .. } => WorkingFilePublished, ERROR_CODE_WORKING_FILE_PUBLISHED = "working_file_published",
    shared_errors::Error::WorkingFile { .. } => WorkingFile, ERROR_CODE_WORKING_FILE = "working_file",
    shared_errors::Error::ResetRefused { .. } => ResetRefused, ERROR_CODE_RESET_REFUSED = "reset_refused",
    shared_errors::Error::BranchUpstreamRefused { .. } => BranchUpstreamRefused, ERROR_CODE_BRANCH_UPSTREAM_REFUSED = "branch_upstream_refused",
    shared_errors::Error::BranchRenameRefused { .. } => BranchRenameRefused, ERROR_CODE_BRANCH_RENAME_REFUSED = "branch_rename_refused",
    shared_errors::Error::TagExists { .. } => TagExists, ERROR_CODE_TAG_EXISTS = "tag_exists",
    shared_errors::Error::TagTargetInvalid { .. } => TagTargetInvalid, ERROR_CODE_TAG_TARGET_INVALID = "tag_target_invalid",
    shared_errors::Error::PatchRejected { .. } => PatchRejected, ERROR_CODE_PATCH_REJECTED = "patch_rejected",
    shared_errors::Error::PatchPathRefused { .. } => PatchPathRefused, ERROR_CODE_PATCH_PATH_REFUSED = "patch_path_refused",
    shared_errors::Error::PatchConflict { .. } => PatchConflict, ERROR_CODE_PATCH_CONFLICT = "patch_conflict",
    shared_errors::Error::WorktreeLockRefused { .. } => WorktreeLockRefused, ERROR_CODE_WORKTREE_LOCK_REFUSED = "worktree_lock_refused",
    shared_errors::Error::RevertRefused { .. } => RevertRefused, ERROR_CODE_REVERT_REFUSED = "revert_refused",
    shared_errors::Error::RevertConflict { .. } => RevertConflict, ERROR_CODE_REVERT_CONFLICT = "revert_conflict",
    shared_errors::Error::RevertMainlineInvalid { .. } => RevertMainlineInvalid, ERROR_CODE_REVERT_MAINLINE_INVALID = "revert_mainline_invalid",
    shared_errors::Error::HistoryEditRefused { .. } => HistoryEditRefused, ERROR_CODE_HISTORY_EDIT_REFUSED = "history_edit_refused",
    shared_errors::Error::WorktreeRemovalPartiallySucceeded { .. } => WorktreeRemovalPartiallySucceeded, ERROR_CODE_WORKTREE_REMOVAL_PARTIALLY_SUCCEEDED = "worktree_removal_partially_succeeded",
    shared_errors::Error::ReviewAnchor { .. } => ReviewAnchorRejected, ERROR_CODE_REVIEW_ANCHOR = "review_anchor",
    shared_errors::Error::ReviewCapture { .. } => ReviewCaptureRejected, ERROR_CODE_REVIEW_CAPTURE = "review_capture",
    shared_errors::Error::ReviewRepository { .. } => ReviewRepositoryRejected, ERROR_CODE_REVIEW_REPOSITORY = "review_repository",
    shared_errors::Error::PullRequestStart { .. } => PullRequestStartRefused, ERROR_CODE_PULL_REQUEST_START = "pull_request_start",
    shared_errors::Error::ReviewOrderRules { .. } => ReviewOrderRulesRejected, ERROR_CODE_REVIEW_ORDER_RULES = "review_order_rules",
    shared_errors::Error::DependencyInsights { .. } => DependencyInsightsRejected, ERROR_CODE_DEPENDENCY_INSIGHTS = "dependency_insights",
    shared_errors::Error::Stack { .. } => Stack, ERROR_CODE_STACK = "stack",
    shared_errors::Error::StackCheckoutRefreshFailed { .. } => Stack, ERROR_CODE_STACK_CHECKOUT_REFRESH_FAILED = "stack_checkout_refresh_failed",
    shared_errors::Error::BranchHygiene { .. } => BranchHygiene, ERROR_CODE_BRANCH_HYGIENE = "branch_hygiene",
    shared_errors::Error::BranchRemoval { .. } => Unknown, ERROR_CODE_BRANCH_REMOVAL = "branch_removal",
    shared_errors::Error::SavedPrView { .. } => SavedPrView, ERROR_CODE_SAVED_PR_VIEW = "saved_pr_view",
    shared_errors::Error::LeaseSettlement { .. } => LeaseSettlement, ERROR_CODE_LEASE_SETTLEMENT = "lease_settlement",
    shared_errors::Error::RepositoryConfiguration { .. } => RepositoryConfiguration, ERROR_CODE_REPOSITORY_CONFIGURATION = "repository_configuration",
    shared_errors::Error::SubmoduleUrlUnusable { .. } => Unknown, ERROR_CODE_SUBMODULE_URL_UNUSABLE = "submodule_url_unusable",
    shared_errors::Error::SubtreeTrailerMalformed { .. } => Unknown, ERROR_CODE_SUBTREE_TRAILER_MALFORMED = "subtree_trailer_malformed",
    shared_errors::Error::SubtreeMutationRefused { .. } => Unknown, ERROR_CODE_SUBTREE_MUTATION_REFUSED = "subtree_mutation_refused",
    shared_errors::Error::SubtreeMergeConflict { .. } => Conflict, ERROR_CODE_SUBTREE_MERGE_CONFLICT = "subtree_merge_conflict",
    shared_errors::Error::GitRefNotFound { .. } => Unknown, ERROR_CODE_GIT_REF_NOT_FOUND = "git_ref_not_found",
    shared_errors::Error::SubmoduleRemovalRefused { .. } => Unknown, ERROR_CODE_SUBMODULE_REMOVAL_REFUSED = "submodule_removal_refused",
    shared_errors::Error::StashMutationRefused { .. } => Unknown, ERROR_CODE_STASH_MUTATION_REFUSED = "stash_mutation_refused",
    shared_errors::Error::SubtreeRollbackFailed { .. } => Unknown, ERROR_CODE_SUBTREE_ROLLBACK_FAILED = "subtree_rollback_failed",
}

#[derive(Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<IpcRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_connect: Option<shared_types::remote_connect::RemoteConnectFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_clone: Option<shared_types::remote_clone::RemoteCloneFailure>,
}

impl IpcError {
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::NotFound,
            message: message.into(),
            refusal: None,
            remote_connect: None,
            remote_clone: None,
        }
    }
}

impl From<shared_errors::Error> for IpcError {
    fn from(err: shared_errors::Error) -> Self {
        Self::from(&err)
    }
}

impl From<&shared_errors::Error> for IpcError {
    fn from(err: &shared_errors::Error) -> Self {
        if let shared_errors::Error::Dispatch { source, .. } = err {
            return Self::from(source.as_ref());
        }
        let message = match err {
            shared_errors::Error::LeaseSettlement { .. } => LEASE_SETTLEMENT_MESSAGE.to_owned(),
            _ => err.to_string(),
        };
        let refusal = refusal::refusal(err);
        let remote_clone = match err {
            shared_errors::Error::RemoteClone { reason } => {
                Some(shared_types::remote_clone::RemoteCloneFailure::from_reason(*reason))
            }
            _ => None,
        };
        let code = ipc_error_code(err);
        Self { code, message, refusal, remote_connect: None, remote_clone }
    }
}

pub mod refusal;

use refusal::IpcRefusal;
use serde::Serialize;
use specta::Type;

const LEASE_SETTLEMENT_MESSAGE: &str = "repository lease settlement failed";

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
    CredentialFileRefused,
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
    ReviewOrderRulesRejected,
    DependencyInsightsRejected,
    SavedPrView,
    Stack,
    BranchHygiene,
    LeaseSettlement,
    NotFound,
    Unknown,
}

fn ipc_error_code(err: &shared_errors::Error) -> IpcErrorCode {
    match err {
        shared_errors::Error::Dispatch { source, .. } => ipc_error_code(source),
        shared_errors::Error::Authentication { .. } => IpcErrorCode::Credential,
        shared_errors::Error::Transport { .. } => IpcErrorCode::Transport,
        shared_errors::Error::Validation { .. } => IpcErrorCode::Validation,
        shared_errors::Error::HunkIdInvalid => IpcErrorCode::Validation,
        shared_errors::Error::HunkIdStale { .. } => IpcErrorCode::Conflict,
        shared_errors::Error::RateLimited { .. } => IpcErrorCode::Provider,
        shared_errors::Error::ProviderResponse { .. } => IpcErrorCode::Provider,
        shared_errors::Error::Provider { .. } => IpcErrorCode::Provider,
        shared_errors::Error::WorktreeOccupiedByAgent { .. } => {
            IpcErrorCode::WorktreeOccupiedByAgent
        }
        shared_errors::Error::AgentLeaseNotFound { .. } => IpcErrorCode::AgentLeaseNotFound,
        shared_errors::Error::RepositoryLeaseHandoffRefused => IpcErrorCode::Unknown,
        shared_errors::Error::RemoteTransport { .. } => IpcErrorCode::Transport,
        shared_errors::Error::RemoteProtocol { .. } => IpcErrorCode::RemoteProtocol,
        shared_errors::Error::RemoteClone { .. } => IpcErrorCode::RemoteClone,
        shared_errors::Error::AccountRegistry { .. } => IpcErrorCode::AccountRegistry,
        shared_errors::Error::RemoteDaemonArtifactUnavailable => {
            IpcErrorCode::RemoteDaemonArtifactUnavailable
        }
        shared_errors::Error::Repo { .. } => IpcErrorCode::Repo,
        shared_errors::Error::Git { .. } => IpcErrorCode::Git,
        shared_errors::Error::Diff { .. } => IpcErrorCode::Diff,
        shared_errors::Error::Staging { .. } => IpcErrorCode::Staging,
        shared_errors::Error::Rebase { .. } => IpcErrorCode::Rebase,
        shared_errors::Error::RebasePlanEmpty => IpcErrorCode::Unknown,
        shared_errors::Error::RebasePlanCommitOutsideRange { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::RebasePlanDuplicateCommit { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::RebasePlanMissingCommit { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::RebasePlanIllegalReorder { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::RebaseConflict { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::Conflict { .. } => IpcErrorCode::Conflict,
        shared_errors::Error::Worktree { .. } => IpcErrorCode::Worktree,
        shared_errors::Error::WorktreeLockedByAgent { .. } => IpcErrorCode::WorktreeLockedByAgent,
        shared_errors::Error::Store { .. } => IpcErrorCode::Store,
        shared_errors::Error::RecordNotFound { .. } => IpcErrorCode::NotFound,
        shared_errors::Error::Migration { .. } => IpcErrorCode::Migration,
        shared_errors::Error::Agent { .. } => IpcErrorCode::Agent,
        shared_errors::Error::Ipc { .. } => IpcErrorCode::Ipc,
        shared_errors::Error::CheckoutRefused { .. } => IpcErrorCode::Checkout,
        shared_errors::Error::Commit { .. } => IpcErrorCode::Commit,
        shared_errors::Error::PushNonFastForward { .. } => IpcErrorCode::PushNonFastForward,
        shared_errors::Error::PushRejected { .. } => IpcErrorCode::PushRejected,
        shared_errors::Error::RemoteBranchDeleteRefused { .. } => {
            IpcErrorCode::RemoteBranchDeleteRefused
        }
        shared_errors::Error::MissingCredential { .. } => IpcErrorCode::Credential,
        shared_errors::Error::CredentialFile { .. } => IpcErrorCode::CredentialFileRefused,
        shared_errors::Error::RepositoryUriInvalid { .. } => IpcErrorCode::RepositoryUriInvalid,
        shared_errors::Error::RepositoryEndpointUnsupported { .. } => {
            IpcErrorCode::RepositoryEndpointUnsupported
        }
        shared_errors::Error::RepositoryNotInSession { .. } => IpcErrorCode::Repo,
        shared_errors::Error::GitDirectoryAccessRefused { .. } => {
            IpcErrorCode::GitDirectoryAccessRefused
        }
        shared_errors::Error::NonRegularFileAccessRefused { .. } => {
            IpcErrorCode::NonRegularFileAccessRefused
        }
        shared_errors::Error::ExecutableFileAccessRefused { .. } => {
            IpcErrorCode::ExecutableFileAccessRefused
        }
        shared_errors::Error::WorkdirFileReplaced { .. } => IpcErrorCode::WorkdirFileReplaced,
        shared_errors::Error::GraphCursorRejected { .. } => IpcErrorCode::GraphCursor,
        shared_errors::Error::JobCancelled { .. } => IpcErrorCode::JobCancelled,
        shared_errors::Error::JobNotFound { .. } => IpcErrorCode::JobNotFound,
        shared_errors::Error::SchedulerSaturated { .. } => IpcErrorCode::SchedulerSaturated,
        shared_errors::Error::ViewStateRecovery { .. } => IpcErrorCode::ViewStateRecovery,
        shared_errors::Error::WorkingFileStale { .. } => IpcErrorCode::WorkingFileStale,
        shared_errors::Error::WorkingFileUnsupported { .. } => IpcErrorCode::WorkingFileUnsupported,
        shared_errors::Error::WorkingFilePublished { .. } => IpcErrorCode::WorkingFilePublished,
        shared_errors::Error::WorkingFile { .. } => IpcErrorCode::WorkingFile,
        shared_errors::Error::ResetRefused { .. } => IpcErrorCode::ResetRefused,
        shared_errors::Error::BranchUpstreamRefused { .. } => IpcErrorCode::BranchUpstreamRefused,
        shared_errors::Error::BranchRenameRefused { .. } => IpcErrorCode::BranchRenameRefused,
        shared_errors::Error::TagExists { .. } => IpcErrorCode::TagExists,
        shared_errors::Error::TagTargetInvalid { .. } => IpcErrorCode::TagTargetInvalid,
        shared_errors::Error::PatchRejected { .. } => IpcErrorCode::PatchRejected,
        shared_errors::Error::PatchPathRefused { .. } => IpcErrorCode::PatchPathRefused,
        shared_errors::Error::PatchConflict { .. } => IpcErrorCode::PatchConflict,
        shared_errors::Error::WorktreeLockRefused { .. } => IpcErrorCode::WorktreeLockRefused,
        shared_errors::Error::RevertRefused { .. } => IpcErrorCode::RevertRefused,
        shared_errors::Error::RevertConflict { .. } => IpcErrorCode::RevertConflict,
        shared_errors::Error::RevertMainlineInvalid { .. } => IpcErrorCode::RevertMainlineInvalid,
        shared_errors::Error::HistoryEditRefused { .. } => IpcErrorCode::HistoryEditRefused,
        shared_errors::Error::WorktreeRemovalPartiallySucceeded { .. } => {
            IpcErrorCode::WorktreeRemovalPartiallySucceeded
        }
        shared_errors::Error::ReviewAnchor { .. } => IpcErrorCode::ReviewAnchorRejected,
        shared_errors::Error::ReviewCapture { .. } => IpcErrorCode::ReviewCaptureRejected,
        shared_errors::Error::ReviewRepository { .. } => IpcErrorCode::ReviewRepositoryRejected,
        shared_errors::Error::ReviewOrderRules { .. } => IpcErrorCode::ReviewOrderRulesRejected,
        shared_errors::Error::DependencyInsights { .. } => IpcErrorCode::DependencyInsightsRejected,
        shared_errors::Error::Stack { .. } => IpcErrorCode::Stack,
        shared_errors::Error::StackCheckoutRefreshFailed { .. } => IpcErrorCode::Stack,
        shared_errors::Error::BranchHygiene { .. } => IpcErrorCode::BranchHygiene,
        shared_errors::Error::BranchRemoval { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::SavedPrView { .. } => IpcErrorCode::SavedPrView,
        shared_errors::Error::LeaseSettlement { .. } => IpcErrorCode::LeaseSettlement,
        shared_errors::Error::RepositoryConfiguration { .. } => {
            IpcErrorCode::RepositoryConfiguration
        }
        shared_errors::Error::SubmoduleUrlUnusable { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::SubtreeTrailerMalformed { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::SubtreeMutationRefused { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::SubtreeMergeConflict { .. } => IpcErrorCode::Conflict,
        shared_errors::Error::GitRefNotFound { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::SubmoduleRemovalRefused { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::StashMutationRefused { .. } => IpcErrorCode::Unknown,
        shared_errors::Error::SubtreeRollbackFailed { .. } => IpcErrorCode::Unknown,
    }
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

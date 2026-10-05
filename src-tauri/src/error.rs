pub mod refusal;

use refusal::IpcRefusal;
use serde::Serialize;
use specta::Type;

const LEASE_SETTLEMENT_MESSAGE: &str = "repository lease settlement failed";
const WORKTREE_REMOVE_DIRTY_MESSAGE: &str =
    "the worktree has uncommitted changes and was not removed";
const WORKTREE_REMOVE_LOCKED_MESSAGE: &str = "the worktree is locked and was not removed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum IpcErrorCode {
    #[serde(rename = "microvm_refused")]
    MicroVmRefused,
    #[serde(rename = "microvm_failed")]
    MicroVmFailed,
    #[serde(rename = "microvm_teardown")]
    MicroVmTeardown,
    AgentRunInvalidRequest,
    AgentRunNotFound,
    AgentRunInvalidTransition,
    AgentRunRevisionConflict,
    AgentRunStepConflict,
    AgentRunCapacity,
    AgentRunIsolationUnavailable,
    AgentRunSessionUnavailable,
    AgentRunLeaseOccupied,
    AgentRunLeaseFenced,
    AgentRunWorktreeChanged,
    AgentRunRunnerLost,
    AgentRunStopUnconfirmed,
    AgentRunPersistence,
    AgentRunRandomUnavailable,
    AgentToolingDenied,
    AgentToolingStaleGrant,
    AgentToolingTimedOut,
    AgentToolingCancelled,
    AgentToolingRejectedResult,
    AgentToolingPathRejected,
    AgentToolingModelRejected,
    AgentToolingLimitExceeded,
    AgentToolingProtocolRejected,
    AgentToolingStreamRejected,
    AgentToolingServerActivationRejected,
    AgentToolingServerLaunchRejected,
    HistoryPurgeRefused,
    HistoryPurgeRefMoved,
    HistoryPurgePlanChanged,
    HistoryPurgeMalformedRemoteRef,
    Repo,
    CliOutputClosed,
    RepositoryNotFound,
    Git,
    BranchRemovalBackupRefMalformed,
    StructuralHelperUnavailable,
    StructuralHelperCleanup,
    Diff,
    Staging,
    StagePathspecUnmatched,
    Rebase,
    RebasePlanEmpty,
    RebasePlanCommitOutsideRange,
    RebasePlanDuplicateCommit,
    RebasePlanMissingCommit,
    RebasePlanIllegalReorder,
    RebaseConflict,
    Conflict,
    Worktree,
    WorktreeRollbackFailed,
    WorktreeOccupiedByAgent,
    RepositoryScopeBusy,
    RepositoryLeaseStateUnavailable,
    RepositoryLeaseClosed,
    RepositoryLeasePending,
    RepositoryLeaseFenced,
    RepositoryLeaseMalformedControlRecord,
    RepositoryLeaseNotFound,
    RepositoryLeaseForeignOwner,
    RepositoryLeaseCapacity,
    RepositoryLeaseInvalidInput,
    RepositoryLeaseInvalidClock,
    RepositoryLeaseGenerationExhausted,
    RepositoryLeaseRandomUnavailable,
    RepositoryLeaseHandoffRefused,
    WorktreeLockedByAgent,
    AgentLeaseNotFound,
    Store,
    Migration,
    Provider,
    #[serde(rename = "youtrack_rate_limited")]
    YouTrackRateLimited,
    Agent,
    Ipc,
    Validation,
    Refused,
    Busy,
    Internal,
    RevisionInvalid,
    RepositoryUriInvalid,
    RepositoryEndpointUnsupported,
    RepositoryPathUnavailable,
    RepositoryNotInSession,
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
    HistoryPinRetirementOverflow,
    ReviewPrecomputeFailed,
    RemoteRequestCapacityBusy,
    ReviewPrecomputeCapacityBusy,
    ReviewPrecomputeRuntimeUnavailable,
    ViewStateRecovery,
    WorkingFileStale,
    WorkingFileUnsupported,
    WorkingFilePublished,
    WorkingFile,
    ResetRefused,
    BranchRenameRefused,
    BranchMutationRefused,
    BranchUpstreamRefused,
    TagExists,
    TagTargetInvalid,
    PatchRejected,
    PatchPathRefused,
    PatchConflict,
    WorktreeLockRefused,
    WorktreeRemoveDirty,
    WorktreeRemoveIgnored,
    WorktreeNotAWorkingTree,
    WorktreeRemoveLocked,
    WorktreeRemoveSymlink,
    WorktreeStagedDeletionFailed,
    RevertRefused,
    RevertMainlineRequired,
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
    LocalReviewRefused,
    PullRequestStartRefused,
    ReviewOrderRulesRejected,
    ReviewPartiallySubmitted,
    DependencyInsightsRejected,
    SavedPrView,
    Stack,
    BranchHygiene,
    BranchRemoval,
    BranchIntegration,
    SubmoduleUrlUnusable,
    SubmoduleRemovalRefused,
    SubtreeTrailerMalformed,
    SubtreeMutationRefused,
    SubtreeRollbackFailed,
    GitRefNotFound,
    StashMutationRefused,
    LeaseSettlement,
    NotFound,
    Unknown,
}

macro_rules! define_ipc_error_codes {
    ($($pattern:pat => $ipc:ident,)+) => {
        fn ipc_error_code(err: &shared_errors::Error) -> IpcErrorCode {
            match err {
                shared_errors::Error::Dispatch { source, .. } => ipc_error_code(source),
                $($pattern => IpcErrorCode::$ipc,)+
            }
        }
    };
}

define_ipc_error_codes! {
    shared_errors::Error::MicroVmRefused { .. } => MicroVmRefused,
    shared_errors::Error::MicroVmFailed { .. } => MicroVmFailed,
    shared_errors::Error::MicroVmTeardown { .. } => MicroVmTeardown,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::InvalidRequest } => AgentRunInvalidRequest,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::NotFound { .. } } => AgentRunNotFound,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::InvalidTransition { .. } } => AgentRunInvalidTransition,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::RevisionConflict { .. } } => AgentRunRevisionConflict,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::StepConflict { .. } } => AgentRunStepConflict,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::Capacity } => AgentRunCapacity,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::IsolationUnavailable { .. } } => AgentRunIsolationUnavailable,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::SessionUnavailable { .. } } => AgentRunSessionUnavailable,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::LeaseOccupied { .. } } => AgentRunLeaseOccupied,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::LeaseFenced { .. } } => AgentRunLeaseFenced,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::WorktreeChanged { .. } } => AgentRunWorktreeChanged,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::RunnerLost { .. } } => AgentRunRunnerLost,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::StopUnconfirmed { .. } } => AgentRunStopUnconfirmed,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::Persistence } => AgentRunPersistence,
    shared_errors::Error::AgentRun { reason: shared_errors::AgentRunError::RandomUnavailable } => AgentRunRandomUnavailable,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::Denied } => AgentToolingDenied,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::StaleGrant } => AgentToolingStaleGrant,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::TimedOut } => AgentToolingTimedOut,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::Cancelled } => AgentToolingCancelled,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::RejectedResult } => AgentToolingRejectedResult,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::PathRejected } => AgentToolingPathRejected,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::ModelRejected } => AgentToolingModelRejected,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::LimitExceeded } => AgentToolingLimitExceeded,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::ProtocolRejected } => AgentToolingProtocolRejected,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::StreamRejected } => AgentToolingStreamRejected,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::ServerActivationRejected } => AgentToolingServerActivationRejected,
    shared_errors::Error::AgentTooling { reason: shared_errors::AgentToolingRejection::ServerLaunchRejected } => AgentToolingServerLaunchRejected,
    shared_errors::Error::HistoryPurgeRefused { .. } => HistoryPurgeRefused,
    shared_errors::Error::HistoryPurgeRefMoved { .. } => HistoryPurgeRefMoved,
    shared_errors::Error::HistoryPurgePlanChanged => HistoryPurgePlanChanged,
    shared_errors::Error::HistoryPurgeMalformedRemoteRef { .. } => HistoryPurgeMalformedRemoteRef,
    shared_errors::Error::BranchIntegration { .. } => BranchIntegration,
    shared_errors::Error::ReviewPartiallySubmitted { .. } => ReviewPartiallySubmitted,
    shared_errors::Error::Authentication { .. } => Credential,
    shared_errors::Error::Transport { .. } => Transport,
    shared_errors::Error::Validation { .. } => Validation,
    shared_errors::Error::RevisionNotFound { .. } => NotFound,
    shared_errors::Error::RevisionInvalid { .. } => RevisionInvalid,
    shared_errors::Error::RevisionAmbiguous { .. } => Validation,
    shared_errors::Error::RevisionNotCommit { .. } => Validation,
    shared_errors::Error::HunkIdInvalid => Validation,
    shared_errors::Error::HunkIdStale { .. } => Conflict,
    shared_errors::Error::RateLimited { .. } => Provider,
    shared_errors::Error::YouTrackRateLimited { .. } => YouTrackRateLimited,
    shared_errors::Error::ProviderResponse { .. } => Provider,
    shared_errors::Error::ProviderResponseField { .. } => Provider,
    shared_errors::Error::Provider { .. } => Provider,
    shared_errors::Error::WorktreeOccupiedByAgent { .. } => WorktreeOccupiedByAgent,
    shared_errors::Error::AgentLeaseNotFound { .. } => AgentLeaseNotFound,
    shared_errors::Error::RepositoryLeaseHandoffRefused => RepositoryLeaseHandoffRefused,
    shared_errors::Error::RepositoryScopeBusy => RepositoryScopeBusy,
    shared_errors::Error::RemoteTransport { .. } => Transport,
    shared_errors::Error::RemoteProtocol { .. } => RemoteProtocol,
    shared_errors::Error::RemoteWatchRetriesExhausted { .. } => RemoteProtocol,
    shared_errors::Error::RemoteCleanupLockPoisoned => RemoteProtocol,
    shared_errors::Error::RemoteClone { .. } => RemoteClone,
    shared_errors::Error::AccountRegistry { .. } => AccountRegistry,
    shared_errors::Error::RemoteDaemonArtifactUnavailable => RemoteDaemonArtifactUnavailable,
    shared_errors::Error::Repo { .. } => Repo,
    shared_errors::Error::CliOutputClosed => CliOutputClosed,
    shared_errors::Error::RepositoryNotFound { .. } => RepositoryNotFound,
    shared_errors::Error::Git { .. } => Git,
    shared_errors::Error::OutputLimitExceeded { .. } => Git,
    shared_errors::Error::GitSubprocessTimeout { .. } => Git,
    shared_errors::Error::TagCountLimitExceeded { .. } => Git,
    shared_errors::Error::BranchRemovalBackupRefMalformed { .. } => BranchRemovalBackupRefMalformed,
    shared_errors::Error::GitExit { .. } => Git,
    shared_errors::Error::StructuralHelperUnavailable { .. } => StructuralHelperUnavailable,
    shared_errors::Error::StructuralHelperCleanup { .. } => StructuralHelperCleanup,
    shared_errors::Error::Diff { .. } => Diff,
    shared_errors::Error::WorktreeWipUnrelatedHistories => Diff,
    shared_errors::Error::Staging { .. } => Staging,
    shared_errors::Error::Rebase { .. } => Rebase,
    shared_errors::Error::RebaseInProgress => Rebase,
    shared_errors::Error::RebasePlanEmpty => RebasePlanEmpty,
    shared_errors::Error::RebasePlanCommitOutsideRange { .. } => RebasePlanCommitOutsideRange,
    shared_errors::Error::RebasePlanDuplicateCommit { .. } => RebasePlanDuplicateCommit,
    shared_errors::Error::RebasePlanMissingCommit { .. } => RebasePlanMissingCommit,
    shared_errors::Error::RebasePlanIllegalReorder { .. } => RebasePlanIllegalReorder,
    shared_errors::Error::RebaseConflict { .. } => RebaseConflict,
    shared_errors::Error::MergeConflict { .. } => Conflict,
    shared_errors::Error::StackRestackConflict { .. } => Conflict,
    shared_errors::Error::Conflict { .. } => Conflict,
    shared_errors::Error::Worktree { .. } => Worktree,
    shared_errors::Error::WorktreeRollbackFailed { .. } => WorktreeRollbackFailed,
    shared_errors::Error::LocalCheckCleanupFailed { .. } => Worktree,
    shared_errors::Error::WorktreeBranchCheckedOut { .. } => Worktree,
    shared_errors::Error::WorktreeLockedByAgent { .. } => WorktreeLockedByAgent,
    shared_errors::Error::Store { .. } => Store,
    shared_errors::Error::RecordNotFound { .. } => NotFound,
    shared_errors::Error::Migration { .. } => Migration,
    shared_errors::Error::PeerDatabaseOlder { .. } => Migration,
    shared_errors::Error::PeerDatabaseNewer { .. } => Migration,
    shared_errors::Error::Agent { .. } => Agent,
    shared_errors::Error::Ipc { .. } => Ipc,
    shared_errors::Error::CheckoutRefused { .. } => Checkout,
    shared_errors::Error::Commit { .. } => Commit,
    shared_errors::Error::PushNonFastForward { .. } => PushNonFastForward,
    shared_errors::Error::PushRejected { .. } => PushRejected,
    shared_errors::Error::RemoteBranchDeleteRefused { .. } => RemoteBranchDeleteRefused,
    shared_errors::Error::MissingCredential { .. } => Credential,
    shared_errors::Error::CredentialFile { .. } => CredentialFileRefused,
    shared_errors::Error::RepositoryUriInvalid { .. } => RepositoryUriInvalid,
    shared_errors::Error::RepositoryEndpointUnsupported { .. } => RepositoryEndpointUnsupported,
    shared_errors::Error::RepositoryNotInSession { .. } => RepositoryNotInSession,
    shared_errors::Error::RepositoryLeaseStateUnavailable => RepositoryLeaseStateUnavailable,
    shared_errors::Error::RepositoryLeaseClosed { .. } => RepositoryLeaseClosed,
    shared_errors::Error::RepositoryLeasePending { .. } => RepositoryLeasePending,
    shared_errors::Error::RepositoryLeaseFenced { .. } => RepositoryLeaseFenced,
    shared_errors::Error::RepositoryLeaseMalformedControlRecord { .. } => RepositoryLeaseMalformedControlRecord,
    shared_errors::Error::RepositoryLeaseNotFound => RepositoryLeaseNotFound,
    shared_errors::Error::RepositoryLeaseForeignOwner => RepositoryLeaseForeignOwner,
    shared_errors::Error::RepositoryLeaseCapacity => RepositoryLeaseCapacity,
    shared_errors::Error::RepositoryLeaseInvalidInput => RepositoryLeaseInvalidInput,
    shared_errors::Error::RepositoryLeaseInvalidClock => RepositoryLeaseInvalidClock,
    shared_errors::Error::RepositoryLeaseGenerationExhausted => RepositoryLeaseGenerationExhausted,
    shared_errors::Error::RepositoryLeaseRandomUnavailable => RepositoryLeaseRandomUnavailable,
    shared_errors::Error::RepositoryPathUnavailable { .. } => RepositoryPathUnavailable,
    shared_errors::Error::GitDirectoryAccessRefused { .. } => GitDirectoryAccessRefused,
    shared_errors::Error::NonRegularFileAccessRefused { .. } => NonRegularFileAccessRefused,
    shared_errors::Error::ExecutableFileAccessRefused { .. } => ExecutableFileAccessRefused,
    shared_errors::Error::WorkdirFileReplaced { .. } => WorkdirFileReplaced,
    shared_errors::Error::GraphCursorRejected { .. } => GraphCursor,
    shared_errors::Error::JobCancelled { .. } => JobCancelled,
    shared_errors::Error::ReviewAnalysisCancelled => JobCancelled,
    shared_errors::Error::ReviewAnalysisInventoryLimitExceeded { .. } => Refused,
    shared_errors::Error::JobNotFound { .. } => JobNotFound,
    shared_errors::Error::SchedulerSaturated { .. } => SchedulerSaturated,
    shared_errors::Error::HistoryPinRetirementOverflow { .. } => HistoryPinRetirementOverflow,
    shared_errors::Error::ReviewPrecomputeFailed { .. } => ReviewPrecomputeFailed,
    shared_errors::Error::RemoteRequestCapacityBusy => RemoteRequestCapacityBusy,
    shared_errors::Error::ReviewPrecomputeCapacityBusy { .. } => ReviewPrecomputeCapacityBusy,
    shared_errors::Error::ReviewPrecomputeRuntimeUnavailable => ReviewPrecomputeRuntimeUnavailable,
    shared_errors::Error::ViewStateRecovery { .. } => ViewStateRecovery,
    shared_errors::Error::WorkingFileStale { .. } => WorkingFileStale,
    shared_errors::Error::WorkingFileUnsupported { .. } => WorkingFileUnsupported,
    shared_errors::Error::WorkingFilePublished { .. } => WorkingFilePublished,
    shared_errors::Error::WorkingFile { .. } => WorkingFile,
    shared_errors::Error::ResetRefused { .. } => ResetRefused,
    shared_errors::Error::BranchUpstreamRefused { .. } => BranchUpstreamRefused,
    shared_errors::Error::BranchRenameRefused { .. } => BranchRenameRefused,
    shared_errors::Error::BranchMutationRefused { .. } => BranchMutationRefused,
    shared_errors::Error::TagExists { .. } => TagExists,
    shared_errors::Error::TagTargetInvalid { .. } => TagTargetInvalid,
    shared_errors::Error::PatchRejected { .. } => PatchRejected,
    shared_errors::Error::PatchPathRefused { .. } => PatchPathRefused,
    shared_errors::Error::PatchConflict { .. } => PatchConflict,
    shared_errors::Error::StagePathIgnored { .. } => Staging,
    shared_errors::Error::StagePathspecUnmatched { .. } => StagePathspecUnmatched,
    shared_errors::Error::WorktreeLockRefused { .. } => WorktreeLockRefused,
    shared_errors::Error::WorktreeRemoveDirty { .. } => WorktreeRemoveDirty,
    shared_errors::Error::WorktreeRemoveIgnored { .. } => WorktreeRemoveIgnored,
    shared_errors::Error::WorktreeNotAWorkingTree { .. } => WorktreeNotAWorkingTree,
    shared_errors::Error::WorktreeRemoveLocked { .. } => WorktreeRemoveLocked,
    shared_errors::Error::WorktreeRemoveSymlink { .. } => WorktreeRemoveSymlink,
    shared_errors::Error::WorktreeStagedDeletionFailed { .. } => WorktreeStagedDeletionFailed,
    shared_errors::Error::RevertRefused { .. } => RevertRefused,
    shared_errors::Error::RevertMainlineRequired { .. } => RevertMainlineRequired,
    shared_errors::Error::RevertConflict { .. } => RevertConflict,
    shared_errors::Error::RevertMainlineInvalid { .. } => RevertMainlineInvalid,
    shared_errors::Error::HistoryEditRefused { .. } => HistoryEditRefused,
    shared_errors::Error::WorktreeRemovalPartiallySucceeded { .. } => WorktreeRemovalPartiallySucceeded,
    shared_errors::Error::ReviewAnchor { .. } => ReviewAnchorRejected,
    shared_errors::Error::ReviewCapture { .. } => ReviewCaptureRejected,
    shared_errors::Error::ReviewRepository { .. } => ReviewRepositoryRejected,
    shared_errors::Error::LocalReviewRefused { .. } => LocalReviewRefused,
    shared_errors::Error::PullRequestStart { .. } => PullRequestStartRefused,
    shared_errors::Error::ReviewOrderRules { .. } => ReviewOrderRulesRejected,
    shared_errors::Error::DependencyInsights { .. } => DependencyInsightsRejected,
    shared_errors::Error::Stack { .. } => Stack,
    shared_errors::Error::StructuralIdentity { .. } => Validation,
    shared_errors::Error::StackCheckoutRefreshFailed { .. } => Stack,
    shared_errors::Error::BranchHygiene { .. } => BranchHygiene,
    shared_errors::Error::BranchRemoval { .. } => BranchRemoval,
    shared_errors::Error::SavedPrView { .. } => SavedPrView,
    shared_errors::Error::LeaseSettlement { .. } => LeaseSettlement,
    shared_errors::Error::RepositoryConfiguration { .. } => RepositoryConfiguration,
    shared_errors::Error::SubmoduleUrlUnusable { .. } => SubmoduleUrlUnusable,
    shared_errors::Error::SubtreeTrailerMalformed { .. } => SubtreeTrailerMalformed,
    shared_errors::Error::SubtreeMutationRefused { .. } => SubtreeMutationRefused,
    shared_errors::Error::SubtreeMergeConflict { .. } => Conflict,
    shared_errors::Error::GitRefNotFound { .. } => GitRefNotFound,
    shared_errors::Error::SubmoduleRemovalRefused { .. } => SubmoduleRemovalRefused,
    shared_errors::Error::StashMutationRefused { .. } => StashMutationRefused,
    shared_errors::Error::SubtreeRollbackFailed { .. } => SubtreeRollbackFailed,
}

#[derive(Debug, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<IpcRefusal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_connect: Option<shared_types::remote_connect::RemoteConnectFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_clone: Option<shared_types::remote_clone::RemoteCloneFailure>,
    #[serde(skip)]
    #[specta(skip)]
    pub source: Option<Box<shared_errors::Error>>,
}

impl PartialEq for IpcError {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
            && self.message == other.message
            && self.refusal == other.refusal
            && self.remote_connect == other.remote_connect
            && self.remote_clone == other.remote_clone
    }
}

impl Eq for IpcError {}

impl IpcError {
    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            code: IpcErrorCode::NotFound,
            message: message.into(),
            refusal: None,
            remote_connect: None,
            remote_clone: None,
            source: None,
        }
    }

    pub fn into_shared_error(self) -> shared_errors::Error {
        match self.source {
            Some(source) => *source,
            None => shared_errors::Error::Ipc { detail: self.message },
        }
    }
}

impl From<shared_errors::Error> for IpcError {
    fn from(err: shared_errors::Error) -> Self {
        let mut ipc = Self::from(&err);
        ipc.source = Some(Box::new(err));
        ipc
    }
}

impl From<&shared_errors::Error> for IpcError {
    fn from(err: &shared_errors::Error) -> Self {
        if let shared_errors::Error::Dispatch { source, .. } = err {
            return Self::from(source.as_ref());
        }
        let message = match err {
            shared_errors::Error::LeaseSettlement { .. } => LEASE_SETTLEMENT_MESSAGE.to_owned(),
            shared_errors::Error::WorktreeRemoveDirty { .. } => {
                WORKTREE_REMOVE_DIRTY_MESSAGE.to_owned()
            }
            shared_errors::Error::WorktreeRemoveLocked { .. } => {
                WORKTREE_REMOVE_LOCKED_MESSAGE.to_owned()
            }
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
        Self { code, message, refusal, remote_connect: None, remote_clone, source: None }
    }
}

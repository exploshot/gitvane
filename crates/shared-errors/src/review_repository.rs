#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReviewRepositoryBudget {
    #[error("transfer bytes")]
    TransferBytes,
    #[error("disk bytes")]
    DiskBytes,
    #[error("object count")]
    ObjectCount,
    #[error("object bytes")]
    ObjectBytes,
    #[error("tree entries")]
    TreeEntries,
    #[error("tree depth")]
    TreeDepth,
    #[error("repository count")]
    RepositoryCount,
    #[error("concurrent preparations")]
    ConcurrentPreparations,
    #[error("protocol bytes")]
    ProtocolBytes,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReviewRepositoryRejection {
    #[error("repository host is invalid")]
    InvalidHost,
    #[error("repository remote identity is invalid")]
    InvalidRemoteId,
    #[error("repository locator is invalid")]
    InvalidLocator,
    #[error(
        "repository origin mismatch: expected {expected}, found {actual}; connect the account for the origin host, or point origin at that account's repository"
    )]
    OriginMismatch { expected: String, actual: String },
    #[error("repository transport is not permitted")]
    UnsafeTransport,
    #[error("repository directory is unsafe")]
    UnsafeDirectory,
    #[error("repository identity does not match")]
    IdentityMismatch,
    #[error("repository credential is unavailable")]
    CredentialUnavailable,
    #[error("repository preparation is offline")]
    Offline,
    #[error("repository fetch was refused")]
    FetchRefused,
    #[error("a required repository commit is unavailable")]
    MissingCommit,
    #[error("repository preparation exceeded its deadline")]
    DeadlineExceeded,
    #[error("repository preparation was interrupted")]
    Interrupted,
    #[error("repository data is corrupt")]
    CorruptRepository,
    #[error("repository preparation failed internally")]
    PreparationPanicked,
    #[error("repository storage is unavailable")]
    StorageUnavailable,
    #[error("pinned review snapshots exceed the offline storage quota")]
    PinnedQuotaExceeded,
    #[error("repository preparation exceeded its {resource} budget")]
    OverBudget { resource: ReviewRepositoryBudget },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReviewCaptureRejection {
    #[error(
        "the connection now authenticates a different provider account than the cached review"
    )]
    ConnectionAccountChanged,
    #[error("captured provider kind is not the connection's provider kind")]
    ProviderKindMismatch,
    #[error("captured account scope is not the connection's account scope")]
    AccountScopeMismatch,
    #[error("captured repository is not the cached review repository")]
    RepositoryMismatch,
    #[error("captured change request is not the cached pull request")]
    ChangeRequestMismatch,
    #[error("captured change request number is not the cached pull request number")]
    NumberMismatch,
    #[error("cached pull request number is outside the provider number range")]
    NumberOutOfRange,
    #[error("capture opening fence names a repository the capture identity does not")]
    BeforeFenceRepositoryMismatch,
    #[error("capture closing fence names a repository the capture identity does not")]
    AfterFenceRepositoryMismatch,
    #[error("the change request moved between the opening and closing fence of the capture")]
    FenceChangedDuringCapture,
    #[error(
        "the change request head has moved since the pull request cache was last synchronised"
    )]
    HeadMoved,
    #[error("the provider offers no merge base for the change request")]
    CandidateBaseUnavailable,
    #[error("the provider offers no diff refs for the merge request")]
    GitlabDiffBaseUnavailable,
    #[error("the provider inventory repeats a path")]
    DuplicatePath,
    #[error("link a local repository to analyze this incomplete provider inventory")]
    LocalRepositoryRequired,
    #[error("the linked repository does not hold both review comparison commits")]
    LocalComparisonUnavailable,
    #[error("the provider review inventory exceeded its protocol byte budget")]
    InventoryProtocolBytesExceeded,
    #[error("the provider truncated the change request inventory")]
    InventoryProviderTruncated,
    #[error("the provider inventory repeated a page cursor")]
    InventoryCursorRepeated,
    #[error("the provider inventory count does not match the files it served")]
    InventoryCountMismatch,
}

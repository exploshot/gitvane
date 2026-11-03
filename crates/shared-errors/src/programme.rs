#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgrammeRejection {
    #[error("programme was not found")]
    NotFound,
    #[error("programme PR was not found or its key is ambiguous")]
    PrNotFound,
    #[error("programme revision or PR content changed")]
    Stale,
    #[error("programme approval has unanswered required questions")]
    QuestionsOpen,
    #[error("programme PR requires its own current approval")]
    ApprovalRequired,
    #[error("programme PR is waiting on a blocking prerequisite or check")]
    BuildBlocked,
    #[error("programme blocking dependencies contain a cycle")]
    BlockingCycle,
    #[error("programme stack dependency crosses repositories")]
    CrossRepositoryStack,
    #[error("programme dependency is invalid")]
    InvalidDependency,
    #[error("programme PR is already merged")]
    AlreadyMerged,
    #[error("programme repository is unavailable")]
    RepositoryUnavailable,
    #[error("programme build input is unavailable")]
    BuildUnavailable,
    #[error("programme timestamp is unavailable")]
    TimestampUnavailable,
}

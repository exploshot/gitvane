#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
pub enum LocalReviewRefusal {
    #[error("there are too many local pull requests to list")]
    NamespaceLimit,
    #[error("a local pull request record is corrupt")]
    Corrupt,
    #[error("the local pull request changed")]
    Changed,
    #[error("the local pull request was not found")]
    PullRequestMissing,
    #[error("the local pull request is not open")]
    PullRequestNotOpen,
    #[error("the local pull request already exists")]
    AlreadyExists,
    #[error("the local pull request is busy")]
    Busy,
    #[error("the review thread was not found")]
    ThreadMissing,
    #[error("the review thread or comment already exists")]
    Duplicate,
    #[error("the review thread or comment exceeds a limit")]
    Limit,
    #[error("the review anchor is outside the diff")]
    AnchorOutsideDiff,
    #[error("the review thread is orphaned at head")]
    ThreadOrphaned,
}

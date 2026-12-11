#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LocalReviewRefusal {
    #[error("there are too many local pull requests to list")]
    NamespaceLimit,
    #[error("a local pull request record is corrupt")]
    Corrupt,
    #[error(
        "the local pull request changed from {expected_revision_oid} to {observed_revision_oid}"
    )]
    Changed { expected_revision_oid: String, observed_revision_oid: String },
    #[error("the local pull request revision {expected_revision_oid} was removed")]
    Removed { expected_revision_oid: String },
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
    #[error("the review thread already exists")]
    DuplicateThread,
    #[error("the review comment already exists")]
    DuplicateComment,
    #[error("the review has reached its limit of {max} threads")]
    ThreadLimit { max: u64 },
    #[error("the review thread has reached its limit of {max} comments")]
    CommentLimit { max: u64 },
    #[error("the review comment exceeds {max_bytes} bytes")]
    BodyTooLarge { max_bytes: u64 },
    #[error("the review anchor is outside the diff")]
    AnchorOutsideDiff,
    #[error("the review thread is orphaned at head")]
    ThreadOrphaned,
}

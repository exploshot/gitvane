#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubtreeTrailerRejection {
    #[error("git-subtree-dir trailer has an empty prefix")]
    PrefixEmpty,
    #[error("git-subtree-dir trailer is an absolute path")]
    PrefixAbsolute,
    #[error("git-subtree-dir trailer escapes the repository root")]
    PrefixEscapesRoot,
    #[error("git-subtree-split trailer is not a valid commit id")]
    SplitCommitInvalid,
    #[error("git-subtree-mainline trailer is not a valid commit id")]
    MainlineCommitInvalid,
}

use crate::render_conflict_paths;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BisectRejection {
    #[error("the good and bad commit are the same commit")]
    SameCommit,
    #[error("the bad commit is an ancestor of the good commit")]
    Swapped,
    #[error("the good and bad commit share no history")]
    Unrelated,
    #[error("no commit in the range matches the path limit")]
    NothingToTest,
    #[error("a bisect is already running in this repository")]
    AlreadyRunning,
    #[error("no bisect is running in this worktree")]
    NotRunning,
    #[error("the commit moved since it was shown")]
    CommitMoved,
    #[error(
        "local changes in {total} files would be overwritten: {}; commit or stash them first",
        render_conflict_paths(paths)
    )]
    LocalChanges { paths: Vec<String>, total: usize },
    #[error("this bisect was started with --no-checkout and is read-only")]
    WithoutCheckout,
    #[error("bisect term names in this repository are not usable")]
    InvalidTerms,
    #[error("git bisect failed: {detail}")]
    Git { detail: String },
    #[error("the automatic run could not confirm the command ended; nothing was marked")]
    RunUnconfirmed,
    #[error(
        "automatic runs require a bisect started by GitVane in its own worktree; use gv bisect start, or use git bisect run for a bisect started elsewhere or in the main checkout"
    )]
    RunRequiresOwnWorktree,
    #[error("too many commits are still possible, the graph marks them once fewer are left")]
    TooManyPossibleCommits,
}

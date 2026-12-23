use crate::render_conflict_paths;

// see NGG-4366
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SwitchMutationRefusal {
    #[error("head moved since it was last checked; re-check and retry")]
    StaleHead,
    #[error("local changes conflict with the target; carrying them along is unavailable")]
    CarryUnavailable,
    #[error(
        "untracked files would be overwritten and were not agreed to be stashed: {}; \
        pass --include-untracked to stash them too",
        render_conflict_paths(paths)
    )]
    UntrackedConsentRequired { paths: Vec<String> },
    #[error(
        "ignored files are in the way of the switch and cannot be carried or stashed: {}",
        render_conflict_paths(paths)
    )]
    IgnoredPathsInTheWay { paths: Vec<String> },
    #[error("submodule {path} has local changes; resolve them before switching")]
    SubmoduleChanges { path: String },
    #[error("{branch_name} is checked out in another worktree ({worktree_path})")]
    CheckedOutElsewhere { branch_name: String, worktree_path: String },
    #[error("cannot track a return stash while HEAD is detached")]
    DetachedHead,
    #[error("an agent worktree cannot be switched this way")]
    AgentWorktree,
    #[error("there were no local changes left to stash")]
    NoLocalChanges,
    #[error("switch failed before anything moved; the stash was reapplied: {detail}")]
    CheckoutFailedRestored { detail: String },
    #[error("switch failed before anything moved; stash {stash_oid} was kept: {detail}")]
    CheckoutFailedStashKept { stash_oid: String, detail: String },
}

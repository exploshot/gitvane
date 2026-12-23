use crate::render_conflict_paths;

// see NGG-4366: refusals for switching branches (or merging / pulling with
// rebase / checking out a pull request) while local changes are in the way.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SwitchMutationRefusal {
    #[error("head or local changes changed since they were last checked; re-check and retry")]
    StaleHead,
    #[error("local changes conflict with the target; carrying them along is unavailable")]
    CarryUnavailable,
    #[error(
        "untracked files would be overwritten and were not agreed to be stashed: {}",
        render_conflict_paths(paths)
    )]
    UntrackedConsentRequired { paths: Vec<String> },
    #[error("a submodule has local changes; resolve them before switching")]
    SubmoduleChanges,
    #[error("cannot track a return stash while HEAD is detached")]
    DetachedHead,
    #[error("an agent worktree cannot be switched this way")]
    AgentWorktree,
    #[error("there were no local changes left to stash")]
    NoLocalChanges,
    #[error("switch failed after stashing local changes; the stash was reapplied: {detail}")]
    CheckoutFailedRestored { detail: String },
    #[error("switch failed after stashing local changes; stash {stash_oid} was kept: {detail}")]
    CheckoutFailedStashKept { stash_oid: String, detail: String },
}

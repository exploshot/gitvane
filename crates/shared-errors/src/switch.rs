use crate::render_conflict_paths;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchMutationContext {
    pub target: String,
    pub head_oid: Option<String>,
    pub head_branch: Option<String>,
}

// see NGG-4366
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SwitchMutationRefusal {
    #[error("head moved since it was last checked; re-check and retry")]
    StaleHead,
    #[error(
        "files in the way; tracked: {}; untracked: {}; ignored: {}; carry possible: {carry_available}. {}",
        render_conflict_paths(tracked),
        render_conflict_paths(untracked),
        render_conflict_paths(ignored),
        switch_choices(*carry_available, untracked, ignored)
    )]
    FilesInTheWay {
        tracked: Vec<String>,
        untracked: Vec<String>,
        ignored: Vec<String>,
        carry_available: bool,
    },
    #[error(
        "untracked files would be overwritten: {}; pass --include-untracked to agree to stash all untracked files",
        render_conflict_paths(paths)
    )]
    UntrackedConsentRequired { paths: Vec<String> },
    #[error("submodule {path} has local changes; resolve them before switching")]
    SubmoduleChanges { path: String },
    #[error("{branch_name} is checked out in another worktree ({worktree_path})")]
    CheckedOutElsewhere { branch_name: String, worktree_path: String },
    #[error("cannot track a return stash while HEAD is detached")]
    DetachedHead,
    #[error("an agent worktree cannot be switched this way")]
    AgentWorktree,
    #[error("switch operation for stash {stash_oid}: {detail}")]
    StashOperationFailed { stash_oid: String, detail: String },
}

fn switch_choices(carry_available: bool, untracked: &[String], ignored: &[String]) -> &'static str {
    if !ignored.is_empty() {
        "Move the ignored files before switching."
    } else if !untracked.is_empty() {
        "Pass --stash or --return with --include-untracked, or cancel."
    } else if carry_available {
        "Pass --carry, --stash or --return, or cancel."
    } else {
        "Pass --stash or --return, or cancel."
    }
}

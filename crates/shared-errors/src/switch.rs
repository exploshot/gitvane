use crate::render_conflict_paths;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchMutationContext {
    pub target: String,
    pub head_oid: Option<String>,
    pub head_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_rebase: Option<bool>,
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
        switch_choices(untracked, ignored)
    )]
    FilesInTheWay {
        tracked: Vec<String>,
        untracked: Vec<String>,
        ignored: Vec<String>,
        carry_available: bool,
    },
    #[error(
        "untracked files would be overwritten: {}; agree to stash all untracked files, or cancel",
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

const CARRY_RULED_OUT: &str = "carry possible: false";
const IGNORED_IN_THE_WAY_ADVICE: &str = "Move or delete the ignored files, then retry.";
const UNTRACKED_IN_THE_WAY_ADVICE: &str = "Untracked files cannot be carried along: stash them with \
     the other changes and leave them stashed, or cancel.";

impl SwitchMutationRefusal {
    pub fn text_rules_out_carry(message: &str) -> bool {
        message.contains(CARRY_RULED_OUT)
    }

    pub fn text_rules_out_stash(message: &str, include_untracked: bool) -> bool {
        message.contains(IGNORED_IN_THE_WAY_ADVICE)
            || (!include_untracked && message.contains(UNTRACKED_IN_THE_WAY_ADVICE))
    }
}

fn switch_choices(untracked: &[String], ignored: &[String]) -> &'static str {
    if !ignored.is_empty() {
        IGNORED_IN_THE_WAY_ADVICE
    } else if !untracked.is_empty() {
        UNTRACKED_IN_THE_WAY_ADVICE
    } else {
        "Commit or stash the changes, then retry, or cancel."
    }
}

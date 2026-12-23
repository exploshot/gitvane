use shared_errors::SwitchMutationRefusal;
use shared_types::{SwitchReturnStatus, SwitchWithChangesOutcome};

pub const SWITCH_DIALOG_CARRY: &str = "Take the changes along";
pub const SWITCH_DIALOG_STASH_RETURN: &str = "Stash, switch, and put them back when I return";
pub const SWITCH_DIALOG_STASH_SWITCH: &str = "Stash and switch";
pub const SWITCH_DIALOG_CANCEL: &str = "Cancel";
pub const SWITCH_DIALOG_TRACKED_HEADER: &str = "Tracked files";
pub const SWITCH_DIALOG_UNTRACKED_HEADER: &str = "Untracked files";
pub const SWITCH_DIALOG_IGNORED_HEADER: &str = "Ignored files";
pub const SWITCH_DIALOG_IGNORED_HINT: &str =
    "Move these files out of the repository, then retry the switch.";
pub const SWITCH_DIALOG_UNTRACKED_CHECKBOX: &str = "Stash the untracked files listed above too";
pub const SWITCH_DIALOG_UNTRACKED_REQUIRED: &str =
    "Tick the box above to stash the untracked files blocking this switch.";
pub const OPEN_THAT_WORKTREE: &str = "Open that worktree";

const SWITCH_RETURN_APPLIED: &str = "Local changes are back on this branch";
const SWITCH_RETURN_APPLIED_ENTRY_KEPT: &str =
    "Local changes are back on this branch; the stash entry could not be removed";
const SWITCH_RETURN_KEPT: &str = "Local changes stayed in the stash";

const SWITCH_STALE_HEAD: &str =
    "The branch moved since this was last checked. Refresh and try the switch again.";
const SWITCH_FILES_IN_THE_WAY: &str = "Local changes are in the way of this switch.";
const SWITCH_UNTRACKED_CONSENT_REQUIRED: &str =
    "Untracked files are in the way of this switch; agree to stash them and retry.";
const SWITCH_DETACHED_HEAD: &str =
    "A return stash needs an attached branch; this switch would leave HEAD detached.";
const SWITCH_AGENT_WORKTREE: &str = "An agent worktree cannot be switched this way.";

pub fn switch_dialog_title(target: &str) -> String {
    format!("Switching to {target} is blocked by local changes")
}

pub fn switch_checked_out_elsewhere(branch_name: &str) -> String {
    format!("{branch_name} is already checked out in another worktree")
}

pub fn switch_refusal_detail(reason: &SwitchMutationRefusal) -> String {
    match reason {
        SwitchMutationRefusal::StaleHead => SWITCH_STALE_HEAD.to_owned(),
        SwitchMutationRefusal::FilesInTheWay { .. } => SWITCH_FILES_IN_THE_WAY.to_owned(),
        SwitchMutationRefusal::UntrackedConsentRequired { .. } => {
            SWITCH_UNTRACKED_CONSENT_REQUIRED.to_owned()
        }
        SwitchMutationRefusal::SubmoduleChanges { path } => {
            format!("Submodule {path} has local changes; resolve them before switching")
        }
        SwitchMutationRefusal::CheckedOutElsewhere { branch_name, .. } => {
            switch_checked_out_elsewhere(branch_name)
        }
        SwitchMutationRefusal::DetachedHead => SWITCH_DETACHED_HEAD.to_owned(),
        SwitchMutationRefusal::AgentWorktree => SWITCH_AGENT_WORKTREE.to_owned(),
        SwitchMutationRefusal::StashOperationFailed { detail, .. } => {
            format!("The stash step of this switch failed: {detail}")
        }
    }
}

pub fn switch_success_detail(outcome: &SwitchWithChangesOutcome) -> Option<String> {
    let mut lines = Vec::new();
    if let Some(returned) = &outcome.switch_return {
        let mut line = match returned.status {
            SwitchReturnStatus::Applied => SWITCH_RETURN_APPLIED.to_owned(),
            SwitchReturnStatus::AppliedEntryKept => SWITCH_RETURN_APPLIED_ENTRY_KEPT.to_owned(),
            SwitchReturnStatus::Kept => SWITCH_RETURN_KEPT.to_owned(),
        };
        if let Some(detail) = &returned.detail {
            line.push_str(": ");
            line.push_str(detail);
        }
        lines.push(line);
    }
    if let Some(warning) = &outcome.post_checkout_warning {
        lines.push(warning.clone());
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

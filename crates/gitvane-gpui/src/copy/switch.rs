use shared_errors::{SwitchMutationRefusal, render_conflict_location};
use shared_types::{SwitchReturnStatus, SwitchWithChangesOutcome};

use crate::model::rebase::short_oid;

pub const SWITCH_DIALOG_HEAD_MOVED: &str =
    "The branch or commit moved. Choose how to continue again.";
pub const SWITCH_DIALOG_DETACHED: &str = "Restore later needs a branch; HEAD is detached.";
pub const SWITCH_DIALOG_UNBORN: &str = "There is no commit yet; changes cannot be stashed.";
pub const SWITCH_DIALOG_CARRY: &str = "Take the changes along";
pub const SWITCH_DIALOG_STASH_RETURN: &str = "Stash, switch, restore later";
pub const SWITCH_DIALOG_STASH_SWITCH: &str = "Stash and switch";
pub const SWITCH_DIALOG_CANCEL: &str = "Cancel";
pub const SWITCH_DIALOG_TRACKED_HEADER: &str = "Tracked files";
pub const SWITCH_DIALOG_UNTRACKED_HEADER: &str = "Untracked files";
pub const SWITCH_DIALOG_IGNORED_HEADER: &str = "Ignored files";
pub const SWITCH_DIALOG_TRACKED_HINT: &str =
    "Stashing takes every local change to tracked files, not only the files listed above.";
pub const SWITCH_DIALOG_IGNORED_HINT: &str =
    "Move these files out of the repository, then retry the operation.";
pub const SWITCH_DIALOG_UNTRACKED_REQUIRED: &str =
    "Turn on the switch above to stash the untracked files blocking this operation.";
pub const OPEN_THAT_WORKTREE: &str = "Open that worktree";
pub const SWITCH_BLOCKED_OPEN_REPOSITORY: &str =
    "Open the repository window to choose how to handle these changes.";

const SWITCH_RETURN_APPLIED: &str = "Local changes are back on this branch";
const SWITCH_RETURN_APPLIED_ENTRY_KEPT: &str =
    "Local changes are back on this branch; the stash entry could not be removed";
const SWITCH_RETURN_KEPT: &str = "Local changes stayed in the stash";
const SWITCH_UNTRACKED_CONSENT_REQUIRED: &str =
    "Untracked files are in the way of this switch; agree to stash them and retry.";

pub fn switch_dialog_title(target: &str) -> String {
    format!("Switching to {target} is blocked by local changes")
}

pub fn switch_checked_out_elsewhere(branch_name: &str) -> String {
    format!("{branch_name} is already checked out in another worktree")
}

pub fn switch_dialog_untracked_checkbox(listed: usize) -> String {
    format!("Stash every untracked file in the repository, not only the {listed} listed above")
}

pub fn switch_refusal_detail(reason: &SwitchMutationRefusal) -> String {
    match reason {
        SwitchMutationRefusal::FilesInTheWay { tracked, untracked, ignored, .. } => {
            let paths: Vec<String> =
                tracked.iter().chain(untracked).chain(ignored).cloned().collect();
            format!(
                "Local changes are in the way of this switch{}",
                render_conflict_location(&paths)
            )
        }
        SwitchMutationRefusal::UntrackedConsentRequired { .. } => {
            SWITCH_UNTRACKED_CONSENT_REQUIRED.to_owned()
        }
        other => other.to_string(),
    }
}

pub fn switch_success_detail(outcome: &SwitchWithChangesOutcome) -> Option<String> {
    let mut lines = Vec::new();
    if let Some(returned) = &outcome.switch_return {
        let line = local_changes_detail(returned);
        lines.push(line);
    }
    if let Some(warning) = &outcome.post_checkout_warning {
        lines.push(warning.clone());
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub const MERGE_DIALOG_TITLE: &str = "Merging is blocked by local changes";
pub const PULL_DIALOG_TITLE: &str = "Pulling is blocked by local changes";
pub const PULL_REBASE_DIALOG_TITLE: &str = "Pulling with rebase is blocked by local changes";
pub const MERGE_DIALOG_STASH: &str = "Stash and merge";
pub const PULL_DIALOG_STASH: &str = "Stash and pull";

pub fn local_changes_detail(returned: &shared_types::SwitchReturnOutcome) -> String {
    let stash = short_oid(&returned.stash_oid);
    let mut line = match returned.status {
        SwitchReturnStatus::Applied => SWITCH_RETURN_APPLIED.to_owned(),
        SwitchReturnStatus::AppliedEntryKept => {
            format!("{SWITCH_RETURN_APPLIED_ENTRY_KEPT}: {stash}")
        }
        SwitchReturnStatus::Kept => format!("{SWITCH_RETURN_KEPT}: {stash}"),
    };
    if let Some(detail) = &returned.detail {
        line.push_str(": ");
        line.push_str(detail);
    }
    line
}

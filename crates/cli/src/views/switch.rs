use super::{checkout, sanitize};
use shared_types::{SwitchReturnStatus, SwitchWithChangesOutcome};

const STASHED_PREFIX: &str = "Local changes are stashed as ";
const RETURN_APPLIED: &str = "Local changes are on this branch; removed stash ";
const RETURN_APPLIED_ENTRY_KEPT: &str =
    "Local changes are already applied; entry could not be removed: stash ";
const RETURN_KEPT_PREFIX: &str = "Local changes stayed in stash ";

pub fn render(outcome: &SwitchWithChangesOutcome) -> String {
    let mut text = checkout(&outcome.checkout);
    if let Some(warning) = &outcome.post_checkout_warning {
        text.push_str(&format!("Note: {}\n", sanitize(warning)));
    }
    if let Some(stash) = outcome.stash_left_aside() {
        text.push_str(&format!("{STASHED_PREFIX}{}\n", sanitize(&stash.oid)));
    }
    if let Some(returned) = &outcome.switch_return {
        text.push_str(&local_changes(returned));
    }
    text
}

pub fn local_changes(outcome: &shared_types::SwitchReturnOutcome) -> String {
    let prefix = match outcome.status {
        SwitchReturnStatus::Applied => RETURN_APPLIED,
        SwitchReturnStatus::AppliedEntryKept => RETURN_APPLIED_ENTRY_KEPT,
        SwitchReturnStatus::Kept => RETURN_KEPT_PREFIX,
    };
    let mut text = format!("{prefix}{}\n", sanitize(&outcome.stash_oid));
    if let Some(detail) = &outcome.detail {
        text.push_str(&format!("{}\n", sanitize(detail)));
    }
    text
}

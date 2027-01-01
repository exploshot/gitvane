use super::{checkout, sanitize};
use crate::copy;
use shared_types::{SwitchReturnStatus, SwitchWithChangesOutcome};

pub fn render(outcome: &SwitchWithChangesOutcome) -> String {
    let mut text = checkout(&outcome.checkout);
    if let Some(warning) = &outcome.post_checkout_warning {
        text.push_str(&format!("{}\n", copy::switch_note(sanitize(warning))));
    }
    if let Some(stash) = outcome.stash_left_aside() {
        text.push_str(&format!("{}\n", copy::switch_stashed(sanitize(&stash.oid))));
    }
    if let Some(returned) = &outcome.switch_return {
        text.push_str(&local_changes(returned));
    }
    text
}

pub fn local_changes(outcome: &shared_types::SwitchReturnOutcome) -> String {
    let stash = sanitize(&outcome.stash_oid);
    let line = match outcome.status {
        SwitchReturnStatus::Applied => copy::switch_return_applied_line(stash),
        SwitchReturnStatus::AppliedEntryKept => copy::switch_return_entry_kept_line(stash),
        SwitchReturnStatus::Kept => copy::switch_return_kept_line(stash),
    };
    let mut text = format!("{line}\n");
    if let Some(detail) = &outcome.detail {
        text.push_str(&format!("{}\n", sanitize(detail)));
    }
    text
}

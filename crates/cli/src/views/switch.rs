use super::{checkout, sanitize};
use shared_types::{SwitchReturnStatus, SwitchWithChangesOutcome};

const STASHED_PREFIX: &str = "Local changes are stashed as ";
const RETURN_APPLIED: &str = "Local changes came along; applied and removed stash ";
const RETURN_APPLIED_ENTRY_KEPT: &str =
    "Local changes are already applied; entry could not be removed: stash ";
const RETURN_KEPT_PREFIX: &str = "Local changes stayed in stash ";

pub fn render(outcome: &SwitchWithChangesOutcome) -> String {
    let mut text = checkout(&outcome.checkout);
    if let Some(warning) = &outcome.post_checkout_warning {
        text.push_str(&format!("Note: {}\n", sanitize(warning)));
    }
    if let Some(stash) = &outcome.stash
        && !outcome.switch_return.as_ref().is_some_and(|returned| returned.stash_oid == stash.oid)
    {
        text.push_str(&format!("{STASHED_PREFIX}{}\n", sanitize(&stash.oid)));
    }
    if let Some(returned) = &outcome.switch_return {
        let prefix = match returned.status {
            SwitchReturnStatus::Applied => RETURN_APPLIED,
            SwitchReturnStatus::AppliedEntryKept => RETURN_APPLIED_ENTRY_KEPT,
            SwitchReturnStatus::Kept => RETURN_KEPT_PREFIX,
        };
        text.push_str(&format!("{prefix}{}\n", sanitize(&returned.stash_oid)));
        if let Some(detail) = &returned.detail {
            text.push_str(&format!("{}\n", sanitize(detail)));
        }
    }
    text
}

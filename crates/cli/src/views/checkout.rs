use super::sanitize;
use shared_types::{CheckoutOutcome, SwitchReturnStatus};

const DETACHED_PREFIX: &str = "Checked out ";
const BRANCH_PREFIX: &str = "Switched to branch ";
const NO_HEAD: &str = "(no commit)";
const WARNING_PREFIX: &str = "Note: ";
const RETURN_APPLIED: &str = "Local changes came back from the stash.\n";
const RETURN_APPLIED_ENTRY_KEPT: &str = "Local changes came back from the stash; the stash entry could not be \
    removed and was kept.\n";
const RETURN_KEPT_PREFIX: &str = "Local changes stayed in the stash as ";

pub fn render(outcome: &CheckoutOutcome) -> String {
    let mut text = match &outcome.branch_name {
        Some(branch) => format!("{BRANCH_PREFIX}{}\n", sanitize(branch)),
        None => {
            let head = match &outcome.head_oid {
                Some(head) => head.as_str(),
                None => NO_HEAD,
            };
            format!("{DETACHED_PREFIX}{}\n", sanitize(head))
        }
    };
    if let Some(warning) = &outcome.post_checkout_warning {
        text.push_str(WARNING_PREFIX);
        text.push_str(&sanitize(warning));
        text.push('\n');
    }
    if let Some(switch_return) = &outcome.switch_return {
        match switch_return.status {
            SwitchReturnStatus::Applied => text.push_str(RETURN_APPLIED),
            SwitchReturnStatus::AppliedEntryKept => text.push_str(RETURN_APPLIED_ENTRY_KEPT),
            SwitchReturnStatus::Kept => {
                text.push_str(RETURN_KEPT_PREFIX);
                text.push_str(&sanitize(&switch_return.stash_oid));
                text.push('\n');
            }
        }
    }
    text
}

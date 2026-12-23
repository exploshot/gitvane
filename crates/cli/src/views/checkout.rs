use super::sanitize;
use shared_types::CheckoutOutcome;

const DETACHED_PREFIX: &str = "Checked out ";
const BRANCH_PREFIX: &str = "Switched to branch ";
const NO_HEAD: &str = "(no commit)";

pub fn render(outcome: &CheckoutOutcome) -> String {
    match &outcome.branch_name {
        Some(branch) => format!("{BRANCH_PREFIX}{}\n", sanitize(branch)),
        None => {
            let head = match &outcome.head_oid {
                Some(head) => head.as_str(),
                None => NO_HEAD,
            };
            format!("{DETACHED_PREFIX}{}\n", sanitize(head))
        }
    }
}

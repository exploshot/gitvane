use super::sanitize;
use crate::copy;
use shared_types::CheckoutOutcome;

pub fn render(outcome: &CheckoutOutcome) -> String {
    match &outcome.branch_name {
        Some(branch) => format!("{}\n", copy::checkout_branch(sanitize(branch))),
        None => {
            let head = match &outcome.head_oid {
                Some(head) => head.as_str(),
                None => &copy::CHECKOUT_NO_COMMIT,
            };
            format!("{}\n", copy::checkout_detached(sanitize(head)))
        }
    }
}

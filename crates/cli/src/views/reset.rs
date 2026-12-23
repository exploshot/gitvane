use super::{DISCARD_AVAILABLE_HINT, sanitize};
use shared_types::ResetOutcome;

const RESET_TO: &str = "Reset";

pub fn render(branch: &str, outcome: &ResetOutcome) -> String {
    let mut text =
        format!("{RESET_TO} {} to {}\n", sanitize(branch), sanitize(&outcome.commit.commit_oid));
    if outcome.discard_id.is_some() {
        text.push_str(DISCARD_AVAILABLE_HINT);
    }
    text
}

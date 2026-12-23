use super::{discard_note, sanitize};
use shared_types::ResetOutcome;

const RESET_TO: &str = "Reset";

pub fn render(branch: &str, outcome: &ResetOutcome) -> String {
    let mut text =
        format!("{RESET_TO} {} to {}\n", sanitize(branch), sanitize(&outcome.commit.commit_oid));
    text.push_str(&discard_note(&outcome.discard));
    text
}

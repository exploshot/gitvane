use super::{DISCARD_AVAILABLE_HINT, discard_unsaved_note, sanitize};
use shared_types::ResetOutcome;

const RESET_TO: &str = "Reset";

pub fn render(branch: &str, outcome: &ResetOutcome) -> String {
    let mut text =
        format!("{RESET_TO} {} to {}\n", sanitize(branch), sanitize(&outcome.commit.commit_oid));
    if outcome.discard.discard_id.is_some() {
        text.push_str(DISCARD_AVAILABLE_HINT);
    }
    text.push_str(&discard_unsaved_note(&outcome.discard.unsaved_paths));
    text
}

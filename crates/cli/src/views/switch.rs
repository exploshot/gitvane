use super::{checkout, sanitize};
use shared_types::SwitchWithChangesOutcome;

const STASHED_PREFIX: &str = "Local changes are stashed as ";

pub fn render(outcome: &SwitchWithChangesOutcome) -> String {
    let mut text = checkout(&outcome.checkout);
    if let Some(stash) = &outcome.stash {
        text.push_str(STASHED_PREFIX);
        text.push_str(&sanitize(&stash.oid));
        text.push('\n');
    }
    text
}

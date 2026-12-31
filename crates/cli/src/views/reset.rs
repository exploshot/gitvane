use super::{discard_note, sanitize};
use crate::copy;
use shared_types::ResetOutcome;

pub fn render(branch: &str, outcome: &ResetOutcome) -> String {
    let line = copy::reset_done(sanitize(branch), sanitize(&outcome.commit.commit_oid));
    let mut text = format!("{line}\n");
    text.push_str(&discard_note(&outcome.discard));
    text
}

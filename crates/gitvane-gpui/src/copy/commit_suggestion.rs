use shared_types::text_safety::sanitize;

use super::{ai_help_consent_omitted_line, ai_help_consent_shortened_line};
use crate::model::CommitSuggestionFacts;

pub const COMMIT_SUGGESTION_BUTTON: &str = "Suggest message";
pub const COMMIT_SUGGESTION_RUNNING: &str = "Suggesting…";
pub const COMMIT_SUGGESTION_CANCEL: &str = "Cancel";
pub const COMMIT_SUGGESTION_AGAIN: &str = "Again";
pub const COMMIT_SUGGESTION_SHORTER: &str = "Shorter";
pub const COMMIT_SUGGESTION_MORE_DETAIL: &str = "More detail";
pub const COMMIT_SUGGESTION_BRING_BACK: &str = "Bring back my text";
pub const COMMIT_SUGGESTION_OFFER_NOTICE: &str = "A suggestion is ready; your typed text was kept.";
pub const COMMIT_SUGGESTION_OFFER_USE: &str = "Use the suggestion";
pub const COMMIT_SUGGESTION_OFFER_DISMISS: &str = "Keep what I typed";
pub const COMMIT_SUGGESTION_OFF: &str = "Turn on AI help to suggest a message.";
pub const COMMIT_SUGGESTION_OFF_SETTINGS: &str = "Settings";
pub const COMMIT_SUGGESTION_NOTHING_STAGED: &str = "Stage a change first.";
pub const COMMIT_SUGGESTION_FAILED: &str = "The commit message could not be suggested";
pub const COMMIT_SUGGESTION_PAID_USE_UNSAVED: &str =
    "The paid request was not recorded; GitVane shows the size again next time";
const COMMIT_SUGGESTION_CUT_OFF: &str = "The answer was cut off before it finished";
const COMMIT_SUGGESTION_NOTE_FILES: usize = 12;

pub fn commit_suggestion_operation_blocked(operation_label: &'static str) -> String {
    format!("{operation_label}; suggest a message once it is resolved.")
}

fn commit_suggestion_counts(facts: &CommitSuggestionFacts) -> Vec<String> {
    [(facts.omitted.len(), "left out"), (facts.shortened.len(), "shortened")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect()
}

pub fn commit_suggestion_note(facts: &CommitSuggestionFacts) -> Option<(String, String)> {
    let cut_off = facts.cut_off.then(|| COMMIT_SUGGESTION_CUT_OFF.to_owned());
    let summary: Vec<String> =
        cut_off.clone().into_iter().chain(commit_suggestion_counts(facts)).collect();
    let omitted =
        facts.omitted.iter().map(|entry| ai_help_consent_omitted_line(&entry.path, &entry.reason));
    let shortened = facts
        .shortened
        .iter()
        .map(|entry| ai_help_consent_shortened_line(&entry.path, entry.reason));
    let files: Vec<String> = omitted.chain(shortened).map(|line| sanitize(&line)).collect();
    let unlisted = files.len().saturating_sub(COMMIT_SUGGESTION_NOTE_FILES);
    let full: Vec<String> = cut_off
        .into_iter()
        .chain(files.into_iter().take(COMMIT_SUGGESTION_NOTE_FILES))
        .chain((unlisted > 0).then(|| format!("and {unlisted} more")))
        .collect();
    (!summary.is_empty()).then(|| (summary.join(", "), full.join("\n")))
}

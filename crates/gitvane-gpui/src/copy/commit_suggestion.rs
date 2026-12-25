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
pub const COMMIT_SUGGESTION_CHANGED: &str =
    "The staged change, branch or amend choice moved on since this was shown; suggest again.";

pub fn commit_suggestion_operation_blocked(operation_label: &'static str) -> String {
    format!("{operation_label}; suggest a message once it is resolved.")
}

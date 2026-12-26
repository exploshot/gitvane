pub const MENU_EXPLAIN: &str = "Explain";

pub const EXPLAIN_MODAL_TITLE: &str = "Explain";
pub const EXPLAIN_WAITING: &str =
    "The answer appears here. The request is listed in Background jobs and can be cancelled there.";
pub const EXPLAIN_COPY: &str = "Copy";
pub const EXPLAIN_ASK_AGAIN: &str = "Ask again";
pub const EXPLAIN_CLOSE: &str = "Close";
pub const EXPLAIN_COPIED: &str = "Answer copied";
pub const EXPLAIN_FAILED: &str = "This could not be explained";
pub const EXPLAIN_SAVED_UNREADABLE: &str = "Saved Explain answers could not be used";
pub const EXPLAIN_NOT_SAVED: &str = "The answer could not be saved for next time";
pub const JOB_EXPLAINING: &str = "Explaining";

pub fn explain_written_by(model: &str) -> String {
    format!("Written by {model}")
}

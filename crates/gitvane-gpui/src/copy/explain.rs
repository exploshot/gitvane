pub const MENU_EXPLAIN: &str = "Explain";
pub const MENU_EXPLAIN_RANGE: &str = "Explain these commits";

pub const EXPLAIN_MODAL_TITLE: &str = "Explain";
pub const EXPLAIN_WAITING: &str = "Asking…";
pub const EXPLAIN_COPY: &str = "Copy";
pub const EXPLAIN_ASK_AGAIN: &str = "Ask again";
pub const EXPLAIN_CLOSE: &str = "Close";
pub const EXPLAIN_COPIED: &str = "Answer copied";
pub const EXPLAIN_FAILED: &str = "This could not be explained";
pub const JOB_EXPLAINING: &str = "Explaining";

pub fn explain_written_by(model: &str) -> String {
    format!("Written by {model}")
}

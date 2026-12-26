use shared_types::text_safety::sanitize;

use super::compare_subject;
use crate::model::{ExplainTarget, short_oid};

pub const MENU_EXPLAIN: &str = "Explain";

pub const EXPLAIN_MODAL_TITLE: &str = "Explain";
pub const EXPLAIN_WAITING: &str =
    "Waiting for the answer. Closing this window cancels the request.";
pub const EXPLAIN_COPY: &str = "Copy";
pub const EXPLAIN_ASK_AGAIN: &str = "Ask again";
pub const EXPLAIN_CLOSE: &str = "Close";
pub const EXPLAIN_COPIED: &str = "Answer copied";
pub const EXPLAIN_FAILED: &str = "This could not be explained";
pub const EXPLAIN_SAVED_UNREADABLE: &str = "Saved Explain answers could not be used";
pub const EXPLAIN_NOT_SAVED: &str = "The answer could not be saved for next time";

pub fn explain_target_label(target: &ExplainTarget, subject: Option<&str>) -> String {
    let label = match (target, subject) {
        (ExplainTarget::Commit(sha), Some(subject)) => format!("{} {subject}", short_oid(sha)),
        (ExplainTarget::Commit(sha), None) => short_oid(sha),
        (ExplainTarget::Range { old, new }, _) => {
            compare_subject(&short_oid(old), &short_oid(new), None)
        }
        (ExplainTarget::File { sha, path }, _) => format!("{path} in {}", short_oid(sha)),
    };
    sanitize(&label)
}

pub fn job_explaining(target_label: &str) -> String {
    format!("Explaining {target_label}")
}

pub fn explain_written_by(model: &str) -> String {
    format!("Written by {model}")
}

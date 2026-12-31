use shared_types::text_safety::sanitize;

use super::compare_subject;
use crate::model::{ExplainTarget, short_oid};

pub fn explain_target_label(target: &ExplainTarget, subject: Option<&str>) -> String {
    let label = match (target, subject) {
        (ExplainTarget::Commit(sha), Some(subject)) => format!("{} {subject}", short_oid(sha)),
        (ExplainTarget::Commit(sha), None) => short_oid(sha),
        (ExplainTarget::Range { old, new }, _) => {
            compare_subject(&short_oid(old), &short_oid(new), None)
        }
        (ExplainTarget::File { sha, path }, _) => super::explain_file_at(path, short_oid(sha)),
    };
    sanitize(&label)
}

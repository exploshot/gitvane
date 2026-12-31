use super::sanitize;
use crate::copy;
use shared_types::CommitOutcome;

pub fn render(outcome: &CommitOutcome) -> String {
    format!("{}\n", copy::revert_done(sanitize(&outcome.commit_oid)))
}

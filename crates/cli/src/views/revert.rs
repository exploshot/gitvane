use super::sanitize;
use shared_types::CommitOutcome;

const REVERTED_AS: &str = "Reverted as";

pub fn render(outcome: &CommitOutcome) -> String {
    format!("{REVERTED_AS} {}\n", sanitize(&outcome.commit_oid))
}

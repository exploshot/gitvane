use super::sanitize;
use shared_types::CommitOutcome;

const RESET_TO: &str = "Reset";

pub fn render(branch: &str, outcome: &CommitOutcome) -> String {
    format!("{RESET_TO} {} to {}\n", sanitize(branch), sanitize(&outcome.commit_oid))
}

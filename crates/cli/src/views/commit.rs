use super::sanitize;
use shared_types::CommitOutcome;

const CREATED: &str = "Created commit";
const AMENDED: &str = "Amended commit";

pub fn render(amend: bool, outcome: &CommitOutcome) -> String {
    let verb = if amend { AMENDED } else { CREATED };
    format!("{verb} {}\n", sanitize(&outcome.commit_oid))
}

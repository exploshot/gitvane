use super::sanitize;
use crate::copy;
use shared_types::CommitOutcome;

pub fn render(amend: bool, outcome: &CommitOutcome) -> String {
    let oid = sanitize(&outcome.commit_oid);
    let line = if amend { copy::commit_amended(oid) } else { copy::commit_created(oid) };
    format!("{line}\n")
}

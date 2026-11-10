use super::sanitize;
use shared_types::RefWriteOutcome;

pub fn set(outcome: &RefWriteOutcome) -> String {
    let target: String = outcome.new_oid.iter().map(|oid| sanitize(oid)).collect();
    format!("Set {} to {target}\n", sanitize(&outcome.ref_name))
}

pub fn deleted(outcome: &RefWriteOutcome) -> String {
    format!("Deleted ref {}\n", sanitize(&outcome.ref_name))
}

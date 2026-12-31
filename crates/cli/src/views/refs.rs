use super::sanitize;
use crate::copy;
use shared_types::RefWriteOutcome;

pub fn set(outcome: &RefWriteOutcome) -> String {
    let target: String = outcome.new_oid.iter().map(|oid| sanitize(oid)).collect();
    format!("{}\n", copy::ref_set(sanitize(&outcome.ref_name), target))
}

pub fn deleted(outcome: &RefWriteOutcome) -> String {
    format!("{}\n", copy::ref_deleted(sanitize(&outcome.ref_name)))
}

use providers::contract::time::Timestamp;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderCheck;

pub const CHECK_SUCCESS_STATES: [&str; 1] = ["success"];
pub const CHECK_FAILURE_STATES: [&str; 4] = ["failure", "failed", "error", "timed_out"];
pub const CHECK_NEUTRAL_STATES: [&str; 4] = ["neutral", "skipped", "cancelled", "canceled"];
const CHECK_COMPLETED_STATUS: &str = "completed";
const CHECK_TIME_FIELD: &str = "check completion time";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CiFinished {
    pub at: String,
    pub failed: bool,
}

pub fn check_state(check: &ProviderCheck) -> &str {
    if let Some(conclusion) = &check.conclusion { conclusion } else { &check.status }
}

pub fn ci_finished<'a>(
    checks: impl Iterator<Item = &'a ProviderCheck>,
    head_oid: &str,
) -> Result<Option<CiFinished>> {
    let mut latest: Option<Timestamp> = None;
    let mut failed = false;
    for check in checks.filter(|check| check.head_oid.is_empty() || check.head_oid == head_oid) {
        if check.status != CHECK_COMPLETED_STATUS {
            return Ok(None);
        }
        let completed = check
            .completed_at
            .as_deref()
            .ok_or_else(|| Error::Validation { reason: CHECK_TIME_FIELD.to_owned() })?;
        latest = latest.max(Some(Timestamp::parse(completed, CHECK_TIME_FIELD)?));
        failed |= CHECK_FAILURE_STATES.contains(&check_state(check));
    }
    Ok(latest.map(|at| CiFinished { at: at.as_str().to_owned(), failed }))
}

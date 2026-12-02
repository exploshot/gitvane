use providers::contract::time::Timestamp;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderCheck;

pub const CHECK_FAILURE_STATES: [&str; 4] = ["failure", "failed", "error", "timed_out"];
const CHECK_COMPLETED_STATUS: &str = "completed";
const CHECK_TIME_FIELD: &str = "check completion time";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CiFinished {
    pub epoch_seconds: i64,
    pub failed: bool,
}

pub fn check_state(check: &ProviderCheck) -> &str {
    if let Some(conclusion) = &check.conclusion { conclusion } else { &check.status }
}

pub fn ci_finished<'a>(
    checks: impl Iterator<Item = &'a ProviderCheck>,
    head_oid: &str,
) -> Result<Option<CiFinished>> {
    let mut latest: Option<i64> = None;
    let mut failed = false;
    for check in checks.filter(|check| check.head_oid.is_empty() || check.head_oid == head_oid) {
        if check.status != CHECK_COMPLETED_STATUS {
            return Ok(None);
        }
        let completed = check
            .completed_at
            .as_deref()
            .ok_or_else(|| Error::Validation { reason: CHECK_TIME_FIELD.to_owned() })?;
        let epoch = Timestamp::parse(completed, CHECK_TIME_FIELD)?.epoch_seconds();
        latest = latest.max(Some(epoch));
        failed |= CHECK_FAILURE_STATES.contains(&check_state(check));
    }
    Ok(latest.map(|epoch_seconds| CiFinished { epoch_seconds, failed }))
}

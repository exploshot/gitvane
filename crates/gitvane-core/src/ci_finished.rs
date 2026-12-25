use providers::contract::time::Timestamp;
use shared_errors::{Error, Result};
use shared_types::check_outcome::CheckOutcome;
use shared_types::provider::ProviderCheck;

const CHECK_COMPLETED_STATUS: &str = "completed";
const CHECK_TIME_FIELD: &str = "check completion time";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CiFinished {
    pub at: String,
    pub outcome: CheckOutcome,
}

pub fn ci_finished<'a>(
    checks: impl Iterator<Item = &'a ProviderCheck> + Clone,
    head_oid: &str,
) -> Result<Option<CiFinished>> {
    let current = checks.filter(|check| {
        !check.superseded && (check.head_oid.is_empty() || check.head_oid == head_oid)
    });
    if current.clone().any(|check| {
        check.status != CHECK_COMPLETED_STATUS
            || matches!(
                CheckOutcome::of_check(check),
                CheckOutcome::Running | CheckOutcome::Pending
            )
    }) {
        return Ok(None);
    }
    let mut latest: Option<Timestamp> = None;
    let mut outcome = CheckOutcome::Neutral;
    for check in current {
        let completed = check
            .completed_at
            .as_deref()
            .ok_or_else(|| Error::Validation { reason: CHECK_TIME_FIELD.to_owned() })?;
        latest = latest.max(Some(Timestamp::parse(completed, CHECK_TIME_FIELD)?));
        outcome = match (outcome, CheckOutcome::of_check(check)) {
            (CheckOutcome::Failed, _) | (_, CheckOutcome::Failed) => CheckOutcome::Failed,
            (CheckOutcome::Cancelled, _) | (_, CheckOutcome::Cancelled) => CheckOutcome::Cancelled,
            (CheckOutcome::Unknown, _) | (_, CheckOutcome::Unknown) => CheckOutcome::Unknown,
            (CheckOutcome::Passed, _) | (_, CheckOutcome::Passed) => CheckOutcome::Passed,
            (kept, _) => kept,
        };
    }
    Ok(latest.map(|at| CiFinished { at: at.as_str().to_owned(), outcome }))
}

// see NGG-4162
use shared_errors::{Error, Result};
use store::{SqlStore, StoredPullRequestDeferral};

use crate::cli_provider::LinkedAccount;

pub const MAX_DEFER_MINUTES: u64 = 366 * 24 * 60;
const MILLIS_PER_MINUTE: i64 = 60_000;
const INVALID_DURATION: &str = "Enter a whole number followed by m, h, d or w, up to one year";
const DURATION_UNITS: [(char, u64); 4] = [('w', 10_080), ('d', 1_440), ('h', 60), ('m', 1)];
const MINUTE_UNIT: (char, u64) = ('m', 1);
const MILLIS_PER_MINUTE_UNSIGNED: u64 = 60_000;
const PULL_REQUEST_NOT_CACHED: &str = "pull request is not in the local cache";

pub type PullRequestDeferral = StoredPullRequestDeferral;

pub fn is_deferred(deferral: &PullRequestDeferral, now_ms: i64) -> bool {
    deferral.until_ms > now_ms
}

pub fn deferral_until(
    pull_request_key: &str,
    now_ms: i64,
    minutes: u64,
) -> Result<PullRequestDeferral> {
    if minutes == 0 || minutes > MAX_DEFER_MINUTES {
        return Err(Error::Validation { reason: INVALID_DURATION.to_owned() });
    }
    let span = i64::try_from(minutes)
        .ok()
        .and_then(|minutes| minutes.checked_mul(MILLIS_PER_MINUTE))
        .and_then(|span| now_ms.checked_add(span))
        .ok_or_else(|| Error::Validation { reason: INVALID_DURATION.to_owned() })?;
    Ok(PullRequestDeferral {
        pull_request_key: pull_request_key.to_owned(),
        deferred_at_ms: now_ms,
        until_ms: span,
    })
}

pub async fn defer_pull_request(
    store: &SqlStore,
    pull_request_key: &str,
    now_ms: i64,
    minutes: u64,
) -> Result<PullRequestDeferral> {
    let deferral = deferral_until(pull_request_key, now_ms, minutes)?;
    store.defer_pull_request(deferral.clone(), minutes).await?;
    Ok(deferral)
}

pub async fn undefer_pull_request(store: &SqlStore, pull_request_key: &str) -> Result<()> {
    store.undefer_pull_request(pull_request_key.to_owned()).await
}

pub async fn list_deferrals(store: &SqlStore) -> Result<Vec<PullRequestDeferral>> {
    store.list_pull_request_deferrals().await
}

pub async fn last_defer_minutes(store: &SqlStore) -> Result<Option<u64>> {
    store.last_pull_request_defer_minutes().await
}

pub fn pull_request_key(connection_id: &str, pull_request_id: &str) -> String {
    format!("{connection_id}-{pull_request_id}")
}

pub async fn linked_pull_request_key(
    linked: &LinkedAccount,
    store: &SqlStore,
    number: u64,
) -> Result<String> {
    let repository = linked.cached_repository(store).await?;
    let number = i32::try_from(number)
        .map_err(|_| Error::Validation { reason: PULL_REQUEST_NOT_CACHED.to_owned() })?;
    let record = store
        .find_pull_request_by_provider_repository_and_number(repository.id, number)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::PULL_REQUEST_TABLE,
            detail: PULL_REQUEST_NOT_CACHED.to_owned(),
        })?;
    Ok(pull_request_key(&linked.profile.account.connection_id, record.id.as_str()))
}

pub fn parse_defer_minutes(text: &str) -> Result<u64> {
    let invalid = || Error::Validation { reason: INVALID_DURATION.to_owned() };
    let trimmed = text.trim().to_lowercase();
    let unit_start = trimmed.find(|c: char| !c.is_ascii_digit()).ok_or_else(invalid)?;
    let (digits, unit) = trimmed.split_at(unit_start);
    let amount: u64 = digits.parse().map_err(|_| invalid())?;
    let mut unit_chars = unit.chars();
    let per_unit = unit_chars
        .next()
        .and_then(|symbol| DURATION_UNITS.iter().find(|(known, _)| *known == symbol))
        .filter(|_| unit_chars.next().is_none())
        .map(|(_, minutes)| *minutes)
        .ok_or_else(invalid)?;
    amount
        .checked_mul(per_unit)
        .filter(|minutes| (1..=MAX_DEFER_MINUTES).contains(minutes))
        .ok_or_else(invalid)
}

pub fn format_defer_minutes(minutes: u64) -> String {
    let (symbol, per_unit) = DURATION_UNITS.iter().fold(MINUTE_UNIT, |best, unit| {
        if minutes.is_multiple_of(unit.1) && unit.1 > best.1 { *unit } else { best }
    });
    format!("{}{symbol}", minutes / per_unit)
}

pub fn remaining_minutes(deferral: &PullRequestDeferral, now_ms: i64) -> Option<u64> {
    u64::try_from(deferral.until_ms - now_ms)
        .ok()
        .filter(|millis| *millis > 0)
        .map(|millis| millis.div_ceil(MILLIS_PER_MINUTE_UNSIGNED))
}

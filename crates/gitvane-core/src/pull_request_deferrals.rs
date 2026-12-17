// see NGG-4162
use shared_errors::{Error, Result};
use store::{SqlStore, StoredPullRequestDeferral};

pub const MAX_DEFER_MINUTES: u64 = 366 * 24 * 60;
const MILLIS_PER_MINUTE: i64 = 60_000;
const INVALID_DURATION: &str = "defer duration must be between one minute and one year";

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

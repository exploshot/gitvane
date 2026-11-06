use std::sync::OnceLock;
use std::time::Duration;

use reqwest::{Client, Request, Response, StatusCode};
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::time::{Clock, SystemClock};
use crate::transport::rate_limit::{RateLimitLedger, RateLimitStatus};

const PROVIDER: &str = "issue tracker transport";
const RETRY_DELAY: Duration = Duration::from_millis(500);
const RATE_LIMIT_DETAIL_PREFIX: &str = "retry after ";
const RATE_LIMIT_DETAIL_SUFFIX: &str = " seconds";
const RETRYABLE_STATUSES: &[StatusCode] =
    &[StatusCode::BAD_GATEWAY, StatusCode::SERVICE_UNAVAILABLE, StatusCode::GATEWAY_TIMEOUT];
static LEDGER: OnceLock<RateLimitLedger> = OnceLock::new();

fn ledger() -> Result<&'static RateLimitLedger> {
    if let Some(ledger) = LEDGER.get() {
        return Ok(ledger);
    }
    let created = RateLimitLedger::new()?;
    Ok(LEDGER.get_or_init(|| created))
}

pub fn rate_limit_seconds(error: &Error) -> Result<Option<u64>> {
    let Error::RateLimited { detail, .. } = error else {
        return Ok(None);
    };
    let seconds = detail
        .strip_prefix(RATE_LIMIT_DETAIL_PREFIX)
        .and_then(|value| value.strip_suffix(RATE_LIMIT_DETAIL_SUFFIX))
        .ok_or_else(|| failure("issue tracker rate limit detail is invalid"))?
        .parse()
        .map_err(|_| failure("issue tracker rate limit detail is invalid"))?;
    Ok(Some(seconds))
}

pub async fn send(
    client: &Client,
    request: Request,
    key: &str,
    retryable: bool,
) -> Result<Response> {
    let ledger = ledger()?;
    if let RateLimitStatus::Limited { until, retry_in_seconds, .. } =
        ledger.verdict_key(key, &SystemClock.now()?)?.status
    {
        return Err(Error::RateLimited {
            provider: PROVIDER.to_owned(),
            detail: format!(
                "{RATE_LIMIT_DETAIL_PREFIX}{retry_in_seconds}{RATE_LIMIT_DETAIL_SUFFIX}"
            ),
            reset_at: Some(until.epoch_seconds()),
        });
    }
    let retry = if retryable { request.try_clone() } else { None };
    let first =
        client.execute(request).await.map_err(|_| failure("issue tracker is unreachable"))?;
    ledger.observe_key(key, first.status(), first.headers(), &SystemClock.now()?)?;
    if !RETRYABLE_STATUSES.contains(&first.status()) {
        return Ok(first);
    }
    let Some(retry) = retry else {
        return Ok(first);
    };
    tokio::time::sleep(RETRY_DELAY).await;
    let second = client.execute(retry).await.map_err(|_| failure("issue tracker retry failed"))?;
    ledger.observe_key(key, second.status(), second.headers(), &SystemClock.now()?)?;
    Ok(second)
}

pub async fn read_json(mut response: Response, limit: usize) -> Result<Value> {
    if response.content_length().is_some_and(|length| length > limit as u64) {
        return Err(failure("issue tracker response exceeds its limit"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) =
        response.chunk().await.map_err(|_| failure("issue tracker response interrupted"))?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(failure("issue tracker response exceeds its limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| failure("issue tracker response is invalid"))
}

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.to_owned(), detail: detail.to_owned() }
}

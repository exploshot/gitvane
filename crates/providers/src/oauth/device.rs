use std::sync::Arc;

use reqwest::{StatusCode, Url};
use shared_errors::{Error, Result};
use shared_types::gitvane_account::{MIN_POLL_INTERVAL_SECONDS, SLOW_DOWN_INCREMENT_SECONDS};

use super::config::{
    GITHUB_DEVICE_CODE_URL, GITHUB_DEVICE_GRANT, GITHUB_TOKEN_URL, GITHUB_VERIFICATION_URL,
};
use super::form::{endpoint, post_form};
use super::grant::{GrantedToken, provider_error_code};
use super::secret::OAuthSecret;
use crate::contract::identity::ProviderKind;
use crate::transport::HttpTransport;

pub const MAX_DEVICE_LIFETIME_SECONDS: u64 = 60 * 30;
pub const MAX_USER_CODE_BYTES: usize = 32;

pub(crate) const AUTHORIZATION_PENDING: &str = "authorization_pending";
pub(crate) const SLOW_DOWN: &str = "slow_down";
pub(crate) const ACCESS_DENIED: &str = "access_denied";
pub(crate) const EXPIRED_TOKEN: &str = "expired_token";
const REJECTED_DEVICE: &str = "GitHub device authorization response is malformed";
const REFRESH_GRANT: &str = "refresh_token";
const BAD_REFRESH_TOKEN: &str = "bad_refresh_token";
const INVALID_GRANT: &str = "invalid_grant";
const REJECTED_REFRESH: &str = "GitHub refused the refresh request";
const REJECTED_POLL: &str = "GitHub rejected the device authorization request";
pub const DEVICE_ENDPOINT_ENV: &str = "GITVANE_OAUTH_DEVICE_ENDPOINT";
const LOOPBACK_HOST: &str = "127.0.0.1";
const LOOPBACK_SCHEME: &str = "http";
const INVALID_DEVICE_ENDPOINT: &str = "provider OAuth device endpoint is invalid";

fn device_endpoint() -> Result<Url> {
    let raw = match std::env::var(DEVICE_ENDPOINT_ENV) {
        Ok(raw) => raw,
        Err(std::env::VarError::NotPresent) => {
            return endpoint(GITHUB_DEVICE_CODE_URL, ProviderKind::GitHub);
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(Error::Validation { reason: INVALID_DEVICE_ENDPOINT.to_owned() });
        }
    };
    let url = Url::parse(&raw)
        .map_err(|_| Error::Validation { reason: INVALID_DEVICE_ENDPOINT.to_owned() })?;
    if url.scheme() != LOOPBACK_SCHEME
        || url.host_str() != Some(LOOPBACK_HOST)
        || url.username() != ""
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
    {
        return Err(Error::Validation { reason: INVALID_DEVICE_ENDPOINT.to_owned() });
    }
    Ok(url)
}

#[derive(Debug)]
pub struct DeviceAuthorization {
    pub device_code: OAuthSecret,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_seconds: u64,
    pub interval_seconds: u64,
}

#[derive(Debug)]
pub enum DevicePoll {
    Pending,
    SlowDown,
    Denied,
    Expired,
    Granted(Box<GrantedToken>),
}

pub async fn request_device_code(
    transport: &Arc<dyn HttpTransport>,
    client_id: &str,
    scopes: &[String],
) -> Result<DeviceAuthorization> {
    let malformed = || Error::Validation { reason: REJECTED_DEVICE.to_owned() };
    let scope = scopes.join(" ");
    let value = post_form(
        transport,
        device_endpoint()?,
        &[("client_id", client_id), ("scope", &scope)],
        ProviderKind::GitHub.label(),
    )
    .await?;
    if let Some(code) = provider_error_code(&value) {
        return Err(Error::Provider {
            provider: ProviderKind::GitHub.label().to_owned(),
            detail: format!("{REJECTED_POLL}: {}", sanitized(code)),
        });
    }
    let device_code =
        value.get("device_code").and_then(serde_json::Value::as_str).ok_or_else(malformed)?;
    let user_code =
        value.get("user_code").and_then(serde_json::Value::as_str).ok_or_else(malformed)?;
    if !valid_user_code(user_code) {
        return Err(malformed());
    }
    let verification_url = match value.get("verification_uri") {
        None | Some(serde_json::Value::Null) => GITHUB_VERIFICATION_URL.to_owned(),
        Some(serde_json::Value::String(raw)) => endpoint(raw, ProviderKind::GitHub)?.to_string(),
        Some(_) => return Err(malformed()),
    };
    let expires_in =
        value.get("expires_in").and_then(serde_json::Value::as_u64).ok_or_else(malformed)?;
    let interval = match value.get("interval") {
        None | Some(serde_json::Value::Null) => MIN_POLL_INTERVAL_SECONDS,
        Some(raw) => raw.as_u64().ok_or_else(malformed)?,
    };
    let (expires_in_seconds, interval_seconds) =
        checked_lifetime(expires_in, interval).ok_or_else(malformed)?;
    Ok(DeviceAuthorization {
        device_code: OAuthSecret::new(device_code)?,
        user_code: user_code.to_owned(),
        verification_url,
        expires_in_seconds,
        interval_seconds,
    })
}

pub async fn poll_device_token(
    transport: &Arc<dyn HttpTransport>,
    client_id: &str,
    device_code: &OAuthSecret,
) -> Result<DevicePoll> {
    let response = post_form(
        transport,
        endpoint(GITHUB_TOKEN_URL, ProviderKind::GitHub)?,
        &[
            ("client_id", client_id),
            ("device_code", device_code.expose()),
            ("grant_type", GITHUB_DEVICE_GRANT),
        ],
        ProviderKind::GitHub.label(),
    )
    .await;
    let value = match response {
        Ok(value) => value,
        Err(Error::ProviderResponse { status_code, .. })
            if status_code == StatusCode::TOO_MANY_REQUESTS.as_u16() =>
        {
            return Ok(DevicePoll::SlowDown);
        }
        Err(error) => return Err(error),
    };
    match provider_error_code(&value) {
        Some(AUTHORIZATION_PENDING) => Ok(DevicePoll::Pending),
        Some(SLOW_DOWN) => Ok(DevicePoll::SlowDown),
        Some(ACCESS_DENIED) => Ok(DevicePoll::Denied),
        Some(EXPIRED_TOKEN) => Ok(DevicePoll::Expired),
        Some(code) => Err(Error::Provider {
            provider: ProviderKind::GitHub.label().to_owned(),
            detail: format!("{REJECTED_POLL}: {}", sanitized(code)),
        }),
        None => Ok(DevicePoll::Granted(Box::new(GrantedToken::parse(&value)?))),
    }
}

pub(crate) fn checked_lifetime(expires_in: u64, interval: u64) -> Option<(u64, u64)> {
    let interval = interval.max(MIN_POLL_INTERVAL_SECONDS);
    ((1..=MAX_DEVICE_LIFETIME_SECONDS).contains(&expires_in) && interval < expires_in)
        .then_some((expires_in, interval))
}

pub(crate) fn valid_user_code(user_code: &str) -> bool {
    !user_code.is_empty()
        && user_code.len() <= MAX_USER_CODE_BYTES
        && user_code.chars().all(|character| character.is_ascii_graphic())
}

pub fn next_interval(current: u64) -> u64 {
    current.saturating_add(SLOW_DOWN_INCREMENT_SECONDS)
}

pub const MAX_ERROR_CODE_BYTES: usize = 64;

pub(crate) fn sanitized(code: &str) -> String {
    code.chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .take(MAX_ERROR_CODE_BYTES)
        .collect()
}

pub async fn refresh_grant(
    transport: &Arc<dyn HttpTransport>,
    client_id: &str,
    refresh: &OAuthSecret,
) -> Result<GrantedToken> {
    let value = post_form(
        transport,
        endpoint(GITHUB_TOKEN_URL, ProviderKind::GitHub)?,
        &[
            ("client_id", client_id),
            ("refresh_token", refresh.expose()),
            ("grant_type", REFRESH_GRANT),
        ],
        ProviderKind::GitHub.label(),
    )
    .await?;
    match provider_error_code(&value) {
        Some(BAD_REFRESH_TOKEN | INVALID_GRANT | EXPIRED_TOKEN) => Err(Error::Authentication {
            host: ProviderKind::GitHub.label().to_owned(),
            username: None,
        }),
        Some(_) => Err(Error::Provider {
            provider: ProviderKind::GitHub.label().to_owned(),
            detail: REJECTED_REFRESH.to_owned(),
        }),
        None => GrantedToken::parse(&value),
    }
}

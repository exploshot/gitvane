use std::sync::Arc;

use reqwest::{
    Method, Request, StatusCode, Url,
    header::{ACCEPT, CONTENT_TYPE, HeaderValue, USER_AGENT},
};
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::contract::identity::ProviderKind;
use crate::transport::HttpTransport;

pub const MAX_OAUTH_RESPONSE_BYTES: usize = 64 * 1024;
pub const MAX_OAUTH_REQUEST_BYTES: usize = 8 * 1024;

const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";
pub(crate) const JSON_CONTENT_TYPE: &str = "application/json";
const USER_AGENT_VALUE: &str = "GitVane/0.1";
const HTTPS_SCHEME: &str = "https";
const ENCODING_BASE: &str = "https://encode.invalid/";
pub const GITHUB_OAUTH_HOST: &str = "github.com";
pub const GITLAB_OAUTH_HOST: &str = "gitlab.com";

const REJECTED_ENDPOINT: &str = "provider OAuth endpoint is not an allowed https origin";
const REJECTED_REQUEST: &str = "provider OAuth request could not be encoded";
const REJECTED_RESPONSE: &str = "provider OAuth response could not be read";
const UNAVAILABLE_RESPONSE: &str = "provider OAuth endpoint is unavailable";
const OVERSIZED_RESPONSE: &str = "provider OAuth response exceeds its size limit";

pub fn encode_form(pairs: &[(&str, &str)]) -> Result<String> {
    let mut url = Url::parse(ENCODING_BASE)
        .map_err(|_| Error::Validation { reason: REJECTED_REQUEST.to_owned() })?;
    {
        let mut query = url.query_pairs_mut();
        for (name, value) in pairs {
            query.append_pair(name, value);
        }
    }
    let body = match url.query() {
        Some(query) => query.to_owned(),
        None => String::new(),
    };
    if body.is_empty() || body.len() > MAX_OAUTH_REQUEST_BYTES {
        return Err(Error::Validation { reason: REJECTED_REQUEST.to_owned() });
    }
    Ok(body)
}

pub fn endpoint(raw: &str, kind: ProviderKind) -> Result<Url> {
    let expected = match kind {
        ProviderKind::GitHub => GITHUB_OAUTH_HOST,
        ProviderKind::GitLab => GITLAB_OAUTH_HOST,
        ProviderKind::Forgejo => return Err(super::config::unsupported_sign_in()),
    };
    let url =
        Url::parse(raw).map_err(|_| Error::Validation { reason: REJECTED_ENDPOINT.to_owned() })?;
    let allowed = url.scheme() == HTTPS_SCHEME
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.query().is_none()
        && url.port().is_none()
        && url.host_str() == Some(expected);
    if !allowed {
        return Err(Error::Validation { reason: REJECTED_ENDPOINT.to_owned() });
    }
    Ok(url)
}

pub(crate) fn insert_json_client_headers(headers: &mut reqwest::header::HeaderMap) {
    headers.insert(ACCEPT, HeaderValue::from_static(JSON_CONTENT_TYPE));
    headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
}

pub async fn post_form(
    transport: &Arc<dyn HttpTransport>,
    url: Url,
    pairs: &[(&str, &str)],
    provider: &str,
) -> Result<Value> {
    let body = encode_form(pairs)?;
    let mut request = Request::new(Method::POST, url);
    let headers = request.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(FORM_CONTENT_TYPE));
    insert_json_client_headers(headers);
    *request.body_mut() = Some(body.into_bytes().into());
    let response = transport.send(request).await.map_err(|fault| fault.error)?;
    if response.body.len() > MAX_OAUTH_RESPONSE_BYTES {
        return Err(Error::Provider {
            provider: provider.to_owned(),
            detail: OVERSIZED_RESPONSE.to_owned(),
        });
    }
    if response.status == StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::ProviderResponse {
            provider: provider.to_owned(),
            status_code: response.status.as_u16(),
            detail: UNAVAILABLE_RESPONSE.to_owned(),
        });
    }
    if response.status.is_server_error() {
        return Err(Error::ProviderResponse {
            provider: provider.to_owned(),
            status_code: response.status.as_u16(),
            detail: UNAVAILABLE_RESPONSE.to_owned(),
        });
    }
    let value: Value = serde_json::from_slice(&response.body).map_err(|_| Error::Provider {
        provider: provider.to_owned(),
        detail: REJECTED_RESPONSE.to_owned(),
    })?;
    if !response.status.is_success()
        && !(response.status.is_client_error()
            && super::grant::provider_error_code(&value).is_some()
            && value.get("access_token").is_none())
    {
        return Err(Error::ProviderResponse {
            provider: provider.to_owned(),
            status_code: response.status.as_u16(),
            detail: REJECTED_RESPONSE.to_owned(),
        });
    }
    Ok(value)
}

use std::sync::Arc;

use reqwest::Url;
use shared_errors::{Error, Result};

use super::config::{
    GITHUB_CALLBACK_PATH, GITLAB_AUTHORIZE_URL, GITLAB_CALLBACK_PATH, GITLAB_REDIRECT_URI,
    GITLAB_TOKEN_URL, OAUTH_CALLBACK_HOST, OAUTH_CALLBACK_SCHEME,
};
use super::form::{endpoint, post_form};
use super::grant::{GrantedToken, provider_error_code};
use super::pkce::{CHALLENGE_METHOD, PkcePair};
use super::secret::OAuthSecret;
use crate::contract::identity::ProviderKind;
use crate::transport::HttpTransport;

pub const MAX_CALLBACK_BYTES: usize = 4 * 1024;
pub const MAX_CODE_BYTES: usize = 1024;

const RESPONSE_TYPE: &str = "code";
const AUTHORIZATION_CODE_GRANT: &str = "authorization_code";
const REFRESH_TOKEN_GRANT: &str = "refresh_token";
const INVALID_GRANT: &str = "invalid_grant";
const CODE_PARAMETER: &str = "code";
const STATE_PARAMETER: &str = "state";
const ERROR_PARAMETER: &str = "error";
const ACCESS_DENIED: &str = "access_denied";
pub const REJECTED_CALLBACK: &str = "provider OAuth callback was rejected";
const REJECTED_EXCHANGE: &str = "GitLab rejected the authorization code exchange";
const REVOKED_REFRESH: &str = "GitLab refused the refresh token; reconnect the account";

pub struct AuthorizationRequest {
    url: Url,
    state: OAuthSecret,
    pkce: PkcePair,
}

impl AuthorizationRequest {
    pub fn build(client_id: &str, scopes: &[String]) -> Result<Self> {
        let state = super::pkce::random_secret()?;
        let pkce = PkcePair::generate()?;
        let mut url = endpoint(GITLAB_AUTHORIZE_URL, ProviderKind::GitLab)?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("client_id", client_id);
            query.append_pair("redirect_uri", GITLAB_REDIRECT_URI);
            query.append_pair("response_type", RESPONSE_TYPE);
            query.append_pair("state", state.expose());
            query.append_pair("scope", &scopes.join(" "));
            query.append_pair("code_challenge", pkce.challenge());
            query.append_pair("code_challenge_method", CHALLENGE_METHOD);
        }
        Ok(Self { url, state, pkce })
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn state(&self) -> &OAuthSecret {
        &self.state
    }

    pub fn pkce(&self) -> &PkcePair {
        &self.pkce
    }

    pub fn into_parts(self) -> (OAuthSecret, OAuthSecret) {
        (self.state, self.pkce.into_verifier())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Callback {
    pub kind: ProviderKind,
    pub state: String,
    pub code: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallbackOutcome {
    Authorized(Callback),
    Denied { kind: ProviderKind, state: String },
}

fn callback_kind(path: &str) -> Option<ProviderKind> {
    match path {
        GITLAB_CALLBACK_PATH => Some(ProviderKind::GitLab),
        GITHUB_CALLBACK_PATH => Some(ProviderKind::GitHub),
        _ => None,
    }
}

pub fn parse_callback(raw: &str) -> Result<CallbackOutcome> {
    let rejected = || Error::Validation { reason: REJECTED_CALLBACK.to_owned() };
    if raw.is_empty() || raw.len() > MAX_CALLBACK_BYTES || raw.chars().any(char::is_control) {
        return Err(rejected());
    }
    let url = Url::parse(raw).map_err(|_| rejected())?;
    if url.scheme() != OAUTH_CALLBACK_SCHEME || url.host_str() != Some(OAUTH_CALLBACK_HOST) {
        return Err(rejected());
    }
    let kind = callback_kind(url.path()).ok_or_else(rejected)?;
    if url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(rejected());
    }
    let mut state = None;
    let mut code = None;
    let mut failure = None;
    for (name, value) in url.query_pairs() {
        let slot = match name.as_ref() {
            STATE_PARAMETER => &mut state,
            CODE_PARAMETER => &mut code,
            ERROR_PARAMETER => &mut failure,
            _ => continue,
        };
        if slot.is_some() {
            return Err(rejected());
        }
        *slot = Some(value.into_owned());
    }
    let state = state.ok_or_else(rejected)?;
    if state.is_empty()
        || state.len() > MAX_CODE_BYTES
        || !state.chars().all(|character| character.is_ascii_graphic())
    {
        return Err(rejected());
    }
    if let Some(failure) = failure {
        if code.is_some() {
            return Err(rejected());
        }
        if failure == ACCESS_DENIED {
            return Ok(CallbackOutcome::Denied { kind, state });
        }
        return Err(rejected());
    }
    let code = code.ok_or_else(rejected)?;
    if code.is_empty()
        || code.len() > MAX_CODE_BYTES
        || !code.chars().all(|character| character.is_ascii_graphic())
    {
        return Err(rejected());
    }
    Ok(CallbackOutcome::Authorized(Callback { kind, state, code }))
}

pub async fn exchange_code(
    transport: &Arc<dyn HttpTransport>,
    client_id: &str,
    code: &str,
    verifier: &OAuthSecret,
) -> Result<GrantedToken> {
    let value = post_form(
        transport,
        endpoint(GITLAB_TOKEN_URL, ProviderKind::GitLab)?,
        &[
            ("client_id", client_id),
            ("code", code),
            ("grant_type", AUTHORIZATION_CODE_GRANT),
            ("redirect_uri", GITLAB_REDIRECT_URI),
            ("code_verifier", verifier.expose()),
        ],
        ProviderKind::GitLab.label(),
    )
    .await?;
    if let Some(failure) = provider_error_code(&value) {
        return Err(Error::Provider {
            provider: ProviderKind::GitLab.label().to_owned(),
            detail: format!("{REJECTED_EXCHANGE}: {}", sanitized(failure)),
        });
    }
    GrantedToken::parse(&value)
}

pub async fn refresh_grant(
    transport: &Arc<dyn HttpTransport>,
    client_id: &str,
    refresh: &OAuthSecret,
) -> Result<GrantedToken> {
    let pairs = vec![
        ("client_id", client_id),
        ("refresh_token", refresh.expose()),
        ("grant_type", REFRESH_TOKEN_GRANT),
        ("redirect_uri", GITLAB_REDIRECT_URI),
    ];
    let value = post_form(
        transport,
        endpoint(GITLAB_TOKEN_URL, ProviderKind::GitLab)?,
        &pairs,
        ProviderKind::GitLab.label(),
    )
    .await?;
    match provider_error_code(&value) {
        Some(INVALID_GRANT) => Err(Error::Authentication {
            host: ProviderKind::GitLab.label().to_owned(),
            username: None,
        }),
        Some(_) => Err(Error::Provider {
            provider: ProviderKind::GitLab.label().to_owned(),
            detail: REVOKED_REFRESH.to_owned(),
        }),
        None => GrantedToken::parse(&value),
    }
}

const MAX_ERROR_CODE_BYTES: usize = 64;

fn sanitized(code: &str) -> String {
    code.chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
        .take(MAX_ERROR_CODE_BYTES)
        .collect()
}

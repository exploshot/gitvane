use agents::{
    CodexCredentialLock, CredentialPublication, lock_codex_credential, read_selected_cli_credential,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{SecondsFormat, Utc};
use reqwest::{Method, Request, StatusCode, Url, header::CONTENT_TYPE};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, AgentToolingRejection, Error, Result};
use shared_types::account_registry::AccountToolKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::transport::HttpTransport;

const CODEX_REFRESH_URL: &str = "https://auth.openai.com/oauth/token";
const CODEX_OAUTH_ISSUER: &str = "https://auth.openai.com";
const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const MAX_CODEX_CLIENT_ID_BYTES: usize = 256;
const CODEX_AUTH_MODE: &str = "chatgpt";
const OAUTH_REFRESH_GRANT_TYPE: &str = "refresh_token";
const CODEX_ACCESS_REFRESH_WINDOW_SECONDS: u64 = 5 * 60;
const MILLISECONDS_PER_SECOND: u64 = 1_000;
const MAX_REFRESH_RESPONSE_BYTES: usize = 64 * 1024;
const JSON_CONTENT_TYPE: &str = "application/json";
const REFRESH_REASON: &str = "proactive_expiry";
const GUEST_REFRESH_HANDLE_PREFIX: &str = "gitvane-refresh-";
const REFRESH_HANDLE_KEY_BYTES: usize = 32;
const HOST_REFRESH_LOCK_WAIT: Duration = Duration::from_secs(35);
const GUEST_REFRESH_LOCK_WAIT: Duration = Duration::from_secs(10);
static REFRESH_HANDLE_KEY: OnceLock<std::result::Result<[u8; REFRESH_HANDLE_KEY_BYTES], ()>> =
    OnceLock::new();

pub struct GuestCodexRefresh {
    current: CodexCredential,
    refresh_token: String,
    outbound_body: Vec<u8>,
    guest_handle: String,
    refreshed_elsewhere: Option<Vec<u8>>,
    lock: CodexCredentialLock,
}

impl GuestCodexRefresh {
    pub fn outbound_body(&self) -> &[u8] {
        &self.outbound_body
    }

    pub fn refreshed_elsewhere(&self) -> Option<&[u8]> {
        self.refreshed_elsewhere.as_deref()
    }
}

struct CodexCredential {
    bytes: Vec<u8>,
    value: Value,
    account_id: String,
    expiration: u64,
}

impl CodexCredential {
    fn read(profile_root: &Path, directory: &Path) -> Result<Self> {
        let bytes = read_selected_cli_credential(AccountToolKind::Codex, profile_root, directory)
            .map_err(|_| unavailable())?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| refresh_failed())?;
        if value.get("auth_mode").and_then(Value::as_str) != Some(CODEX_AUTH_MODE) {
            return Err(refresh_failed());
        }
        let tokens = codex_tokens(&value)?;
        let access =
            tokens.get("access_token").and_then(Value::as_str).ok_or_else(refresh_failed)?;
        let (expiration, access_account_id) = access_claims(access)?;
        let account_id = credential_account_id(tokens, access_account_id)?;
        Ok(Self { bytes, value, account_id, expiration })
    }

    fn near_expiry(&self) -> Result<bool> {
        Ok(self.expiration <= now_seconds()?.saturating_add(CODEX_ACCESS_REFRESH_WINDOW_SECONDS))
    }

    fn refresh_token(&self) -> Result<String> {
        codex_tokens(&self.value)?
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(refresh_failed)
    }

    fn settle(
        &mut self,
        lock: &CodexCredentialLock,
        response: &Value,
        refresh_token: &str,
    ) -> Result<()> {
        apply_codex_refresh(&mut self.value, response, &self.account_id, refresh_token)
            .map_err(|_| refresh_interrupted())?;
        let persisted = serde_json::to_vec(&self.value).map_err(|_| refresh_interrupted())?;
        lock.publish_if_unchanged(&self.bytes, &persisted)
            .map_err(publication_error)
            .and_then(require_published)
    }
}

fn guest_token_response(
    source: &serde_json::Map<String, Value>,
    guest_handle: &str,
) -> Result<Vec<u8>> {
    let mut response = json!({
        "access_token": source.get("access_token").ok_or_else(refresh_failed)?,
        "refresh_token": guest_handle,
    });
    if let Some(id_token) = source.get("id_token") {
        response["id_token"] = id_token.clone();
    }
    serde_json::to_vec(&response).map_err(|_| refresh_failed())
}

fn refresh_failed() -> Error {
    Error::AgentRun { reason: AgentRunError::SubscriptionRefreshFailed }
}

fn refresh_interrupted() -> Error {
    Error::SubscriptionRefreshInterrupted
}

fn refresh_reply(status: u16, body: &[u8]) -> Result<Value> {
    match StatusCode::from_u16(status) {
        Ok(StatusCode::OK) if body.len() <= MAX_REFRESH_RESPONSE_BYTES => {
            serde_json::from_slice(body).map_err(|_| refresh_interrupted())
        }
        Ok(StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED) => Err(refresh_failed()),
        Ok(_) | Err(_) => Err(refresh_interrupted()),
    }
}

fn unavailable() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::ModelUnavailable }
}

fn require_published(publication: CredentialPublication) -> Result<()> {
    match publication {
        CredentialPublication::Published => Ok(()),
        CredentialPublication::ConcurrentLoginRestored
        | CredentialPublication::ConcurrentWritesPreserved => Err(refresh_interrupted()),
    }
}

fn publication_error(error: Error) -> Error {
    match error {
        Error::CredentialPublicationPreserved { .. } => error,
        _ => refresh_interrupted(),
    }
}

fn now_seconds() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| refresh_failed())
}

fn guest_refresh_handle(directory: &Path, account_id: &str) -> Result<String> {
    let key = REFRESH_HANDLE_KEY.get_or_init(|| {
        let mut key = [0_u8; REFRESH_HANDLE_KEY_BYTES];
        getrandom::fill(&mut key).map(|()| key).map_err(|_| ())
    });
    let key = key.as_ref().map_err(|_| refresh_failed())?;
    let mut digest = Sha256::new();
    let directory_bytes = directory.as_os_str().as_bytes();
    digest.update(directory_bytes.len().to_le_bytes());
    digest.update(directory_bytes);
    digest.update(account_id.len().to_le_bytes());
    digest.update(account_id.as_bytes());
    digest.update(key);
    Ok(format!("{GUEST_REFRESH_HANDLE_PREFIX}{}", URL_SAFE_NO_PAD.encode(digest.finalize())))
}

fn jwt_claims(token: &str) -> Result<serde_json::Map<String, Value>> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refresh_failed());
    };
    if header.is_empty() || payload.is_empty() || signature.is_empty() {
        return Err(refresh_failed());
    }
    let decoded = URL_SAFE_NO_PAD.decode(payload).map_err(|_| refresh_failed())?;
    serde_json::from_slice(&decoded).map_err(|_| refresh_failed())
}

fn account_id_claim(claims: &serde_json::Map<String, Value>) -> Result<Option<String>> {
    let auth = match claims.get("https://api.openai.com/auth") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(auth)) => auth,
        _ => return Err(refresh_failed()),
    };
    match auth.get("chatgpt_account_id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(account_id)) if !account_id.is_empty() => {
            Ok(Some(account_id.to_owned()))
        }
        _ => Err(refresh_failed()),
    }
}

fn access_claims(token: &str) -> Result<(u64, Option<String>)> {
    let claims = jwt_claims(token)?;
    let expiration = claims.get("exp").and_then(Value::as_u64).ok_or_else(refresh_failed)?;
    Ok((expiration, account_id_claim(&claims)?))
}

fn id_token_account_id(token: &str) -> Result<Option<String>> {
    account_id_claim(&jwt_claims(token)?)
}

fn verify_account_id(expected: Option<&str>, observed: Option<&str>) -> Result<()> {
    if matches!((expected, observed), (Some(expected), Some(observed)) if expected != observed) {
        return Err(refresh_failed());
    }
    Ok(())
}

fn credential_account_id(
    tokens: &serde_json::Map<String, Value>,
    access_account_id: Option<String>,
) -> Result<String> {
    let stored_account_id = match tokens.get("account_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(account_id)) if !account_id.is_empty() => Some(account_id.as_str()),
        _ => return Err(refresh_failed()),
    };
    let id_account_id = match tokens.get("id_token") {
        None | Some(Value::Null) => None,
        Some(Value::String(token)) => id_token_account_id(token)?,
        _ => return Err(refresh_failed()),
    };
    let account_id =
        access_account_id.as_deref().or(stored_account_id).or(id_account_id.as_deref());
    verify_account_id(account_id, access_account_id.as_deref())?;
    verify_account_id(account_id, stored_account_id)?;
    verify_account_id(account_id, id_account_id.as_deref())?;
    account_id.map(str::to_owned).ok_or_else(refresh_failed)
}

fn codex_tokens(value: &Value) -> Result<&serde_json::Map<String, Value>> {
    value.get("tokens").and_then(Value::as_object).ok_or_else(refresh_failed)
}

fn codex_client_id(tokens: &serde_json::Map<String, Value>) -> Result<&str> {
    let provenance = match tokens.get("oauth_provenance") {
        None | Some(Value::Null) => return Ok(CODEX_CLIENT_ID),
        Some(provenance) => provenance,
    };
    let issuer = provenance.get("issuer").and_then(Value::as_str).ok_or_else(refresh_failed)?;
    if issuer != CODEX_OAUTH_ISSUER {
        return Err(refresh_failed());
    }
    provenance
        .get("client_id")
        .and_then(Value::as_str)
        .filter(|id| {
            !id.is_empty()
                && id.len() <= MAX_CODEX_CLIENT_ID_BYTES
                && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
        .ok_or_else(refresh_failed)
}

async fn refresh_codex_token(
    transport: &Arc<dyn HttpTransport>,
    refresh_token: &str,
    client_id: &str,
) -> Result<Value> {
    let url = Url::parse(CODEX_REFRESH_URL).map_err(|_| refresh_failed())?;
    let mut request = Request::new(Method::POST, url);
    request
        .headers_mut()
        .insert(CONTENT_TYPE, JSON_CONTENT_TYPE.parse().map_err(|_| refresh_failed())?);
    *request.body_mut() = Some(
        serde_json::to_vec(&json!({
            "grant_type": OAUTH_REFRESH_GRANT_TYPE,
            "client_id": client_id,
            "refresh_token": refresh_token,
            "refresh_reason": REFRESH_REASON,
        }))
        .map_err(|_| refresh_failed())?
        .into(),
    );
    let response = transport.send(request).await.map_err(|_| refresh_interrupted())?;
    refresh_reply(response.status.as_u16(), &response.body)
}

fn apply_codex_refresh(
    credential: &mut Value,
    response: &Value,
    account_id: &str,
    refresh_token: &str,
) -> Result<()> {
    let next_access = response
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(refresh_failed)?;
    let (next_expiration, next_account_id) = access_claims(next_access)?;
    if next_expiration <= now_seconds()?.saturating_add(CODEX_ACCESS_REFRESH_WINDOW_SECONDS) {
        return Err(refresh_failed());
    }
    verify_account_id(Some(account_id), next_account_id.as_deref())?;
    let next_refresh = match response.get("refresh_token") {
        None | Some(Value::Null) => refresh_token,
        Some(value) => {
            value.as_str().filter(|value| !value.is_empty()).ok_or_else(refresh_failed)?
        }
    };
    let tokens =
        credential.get_mut("tokens").and_then(Value::as_object_mut).ok_or_else(refresh_failed)?;
    tokens.insert("access_token".to_owned(), Value::String(next_access.to_owned()));
    tokens.insert("refresh_token".to_owned(), Value::String(next_refresh.to_owned()));
    if let Some(id_token_value) = response.get("id_token") {
        let id_token = id_token_value.as_str().ok_or_else(refresh_failed)?;
        let id_account_id = id_token_account_id(id_token)?;
        verify_account_id(Some(account_id), id_account_id.as_deref())?;
        verify_account_id(next_account_id.as_deref(), id_account_id.as_deref())?;
        tokens.insert("id_token".to_owned(), Value::String(id_token.to_owned()));
    }
    credential["last_refresh"] =
        Value::String(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    Ok(())
}

pub async fn begin_guest_codex_refresh(
    profile_root: &Path,
    directory: &Path,
    request_body: &[u8],
) -> Result<GuestCodexRefresh> {
    if request_body.len() > MAX_REFRESH_RESPONSE_BYTES {
        return Err(refresh_failed());
    }
    let request: Value = serde_json::from_slice(request_body).map_err(|_| refresh_failed())?;
    let read = || CodexCredential::read(profile_root, directory).map_err(|_| refresh_failed());
    let before = read()?;
    let lock = lock_codex_credential(profile_root, directory, GUEST_REFRESH_LOCK_WAIT).await?;
    let current = read()?;
    let tokens = codex_tokens(&current.value)?;
    let refresh_token = current.refresh_token()?;
    let guest_handle = guest_refresh_handle(directory, &current.account_id)?;
    if guest_handle == refresh_token {
        return Err(refresh_failed());
    }
    if request.get("grant_type").and_then(Value::as_str) != Some(OAUTH_REFRESH_GRANT_TYPE)
        || request.get("client_id").and_then(Value::as_str) != Some(codex_client_id(tokens)?)
        || request.get("refresh_token").and_then(Value::as_str) != Some(guest_handle.as_str())
    {
        return Err(refresh_failed());
    }
    let outbound_body = serde_json::to_vec(&json!({
        "grant_type": OAUTH_REFRESH_GRANT_TYPE,
        "client_id": codex_client_id(tokens)?,
        "refresh_token": refresh_token,
    }))
    .map_err(|_| refresh_failed())?;
    let refreshed_elsewhere = if current.bytes != before.bytes && !current.near_expiry()? {
        Some(guest_token_response(tokens, &guest_handle)?)
    } else {
        None
    };
    Ok(GuestCodexRefresh {
        current,
        refresh_token,
        outbound_body,
        guest_handle,
        refreshed_elsewhere,
        lock,
    })
}

pub fn settle_guest_codex_refresh(
    mut pending: GuestCodexRefresh,
    status: u16,
    response_body: &[u8],
) -> Result<Vec<u8>> {
    let response = refresh_reply(status, response_body)?;
    pending.current.settle(&pending.lock, &response, &pending.refresh_token)?;
    guest_token_response(response.as_object().ok_or_else(refresh_failed)?, &pending.guest_handle)
}

pub async fn settle_guest_codex_refresh_stream(
    pending: GuestCodexRefresh,
    status: u16,
    mut receiver: tokio::sync::mpsc::Receiver<Result<Option<Vec<u8>>>>,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        match receiver.recv().await {
            Some(Ok(Some(chunk))) => {
                let length = body.len().checked_add(chunk.len()).ok_or_else(refresh_interrupted)?;
                if length > MAX_REFRESH_RESPONSE_BYTES {
                    return Err(refresh_interrupted());
                }
                body.extend_from_slice(&chunk);
            }
            Some(Ok(None)) => break,
            Some(Err(_)) | None => return Err(refresh_interrupted()),
        }
    }
    settle_guest_codex_refresh(pending, status, &body)
}

pub enum SubscriptionSource {
    Profile { tool: AccountToolKind, profile_root: PathBuf, directory: PathBuf },
    Payload { tool: AccountToolKind, bytes: Vec<u8> },
}

impl SubscriptionSource {
    pub(crate) fn access_token(&self) -> Result<String> {
        let (tool, bytes) = match self {
            Self::Profile { tool, profile_root, directory } => (
                *tool,
                read_selected_cli_credential(*tool, profile_root, directory)
                    .map_err(|_| unavailable())?,
            ),
            Self::Payload { tool, bytes } => (*tool, bytes.clone()),
        };
        let pointer = match tool {
            AccountToolKind::ClaudeCode => "/claudeAiOauth/accessToken",
            AccountToolKind::Codex => "/tokens/access_token",
            AccountToolKind::Antigravity => return Err(unavailable()),
        };
        let credential: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        credential
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(unavailable)
    }
}

pub async fn prepare_guest_subscription_credential(
    tool: AccountToolKind,
    profile_root: &Path,
    directory: &Path,
    transport: &Arc<dyn HttpTransport>,
) -> Result<Vec<u8>> {
    match tool {
        AccountToolKind::Codex => {}
        AccountToolKind::ClaudeCode => return prepare_claude_credential(profile_root, directory),
        AccountToolKind::Antigravity => return Err(Error::ModelProviderLoginUnavailable),
    }
    let mut current = CodexCredential::read(profile_root, directory)?;
    let mut refreshed = false;
    if current.near_expiry()? {
        let lock = lock_codex_credential(profile_root, directory, HOST_REFRESH_LOCK_WAIT).await?;
        current = CodexCredential::read(profile_root, directory)?;
        if current.near_expiry()? {
            let transport = Arc::clone(transport);
            current = tokio::spawn(async move {
                let refresh = current.refresh_token()?;
                let client_id = codex_client_id(codex_tokens(&current.value)?)?;
                let response = refresh_codex_token(&transport, &refresh, client_id).await?;
                current.settle(&lock, &response, &refresh)?;
                Ok::<_, Error>(current)
            })
            .await
            .map_err(|_| refresh_interrupted())??;
            refreshed = true;
        }
    }
    let CodexCredential { value: mut credential, account_id, .. } = current;
    if !refreshed {
        credential["last_refresh"] =
            Value::String(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true));
    }
    let handle = guest_refresh_handle(directory, &account_id)?;
    let tokens =
        credential.get_mut("tokens").and_then(Value::as_object_mut).ok_or_else(refresh_failed)?;
    if tokens.get("refresh_token").and_then(Value::as_str) == Some(handle.as_str()) {
        return Err(refresh_failed());
    }
    tokens.insert("refresh_token".to_owned(), Value::String(handle));
    serde_json::to_vec(&credential).map_err(|_| refresh_failed())
}

fn prepare_claude_credential(profile_root: &Path, directory: &Path) -> Result<Vec<u8>> {
    let bytes = read_selected_cli_credential(AccountToolKind::ClaudeCode, profile_root, directory)
        .map_err(|_| unavailable())?;
    let mut credential: Value = serde_json::from_slice(&bytes).map_err(|_| refresh_failed())?;
    let oauth = credential
        .get_mut("claudeAiOauth")
        .and_then(Value::as_object_mut)
        .ok_or_else(refresh_failed)?;
    let expires_at = oauth.get("expiresAt").and_then(Value::as_u64).ok_or_else(refresh_failed)?;
    let now_millis =
        now_seconds()?.checked_mul(MILLISECONDS_PER_SECOND).ok_or_else(refresh_failed)?;
    let refresh_window_millis = CODEX_ACCESS_REFRESH_WINDOW_SECONDS
        .checked_mul(MILLISECONDS_PER_SECOND)
        .ok_or_else(refresh_failed)?;
    if expires_at <= now_millis.saturating_add(refresh_window_millis) {
        return Err(refresh_failed());
    }
    oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(refresh_failed)?;
    oauth.remove("refreshToken");
    serde_json::to_vec(&credential).map_err(|_| refresh_failed())
}

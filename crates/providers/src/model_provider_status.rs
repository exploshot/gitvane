use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use tokio::task::JoinSet;
use tokio::time::Instant;

const ENDPOINT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const MODEL_CREDENTIAL_SERVICE: &str = "com.gitvane.model.credentials.v1";
const KEYCHAIN_PREFIX: &str = "keychain:";
const LOOPBACK_HOST: &str = "localhost";
const HTTPS_SCHEME: &str = "https";
const CLAUDE_CONFIG_DIRECTORY: &str = "CLAUDE_CONFIG_DIR";
const CODEX_CONFIG_DIRECTORY: &str = "CODEX_HOME";
const SAFE_VENDOR_PATH: &str = "/usr/bin:/bin";
const ENV_EXECUTABLE: &str = "/usr/bin/env";
const MODEL_PROVIDER_PROBE_TASK_FAILED: &str = "model provider probe task failed";

pub async fn next_probe_result(
    tasks: &mut JoinSet<(usize, Result<bool>)>,
    deadline: Instant,
) -> Result<Option<(usize, Result<bool>)>> {
    match tokio::time::timeout_at(deadline, tasks.join_next()).await {
        Ok(Some(Ok((index, ready)))) => Ok(Some((index, ready))),
        Ok(Some(Err(_))) => Err(Error::Ipc { detail: MODEL_PROVIDER_PROBE_TASK_FAILED.to_owned() }),
        Ok(None) | Err(_) => Ok(None),
    }
}

fn subscription_command(tool: AccountToolKind) -> (&'static str, &'static [&'static str]) {
    match tool {
        AccountToolKind::ClaudeCode => (CLAUDE_CONFIG_DIRECTORY, &["auth", "status"]),
        AccountToolKind::Codex => (CODEX_CONFIG_DIRECTORY, &["login", "status"]),
    }
}

pub fn terminal_login_command(
    tool: AccountToolKind,
    profile: &Path,
    executable: &Path,
) -> Result<String> {
    let (environment, probe_arguments) = subscription_command(tool);
    let arguments = match probe_arguments {
        ["auth", "status"] => "auth login",
        ["login", "status"] => "login",
        _ => return Err(Error::AgentRun { reason: AgentRunError::Persistence }),
    };
    let profile =
        profile.to_str().ok_or_else(|| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let executable = executable
        .to_str()
        .filter(|path| Path::new(path).is_absolute())
        .ok_or_else(|| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let escaped = profile.replace('\'', "'\\''");
    let executable = executable.replace('\'', "'\\''");
    Ok(format!(
        "{ENV_EXECUTABLE} -i PATH='{SAFE_VENDOR_PATH}' HOME='{escaped}' XDG_CONFIG_HOME='{escaped}' {environment}='{escaped}' '{executable}' {arguments}"
    ))
}

pub fn api_key_available(handle: &str) -> Result<bool> {
    let reference = handle.strip_prefix(KEYCHAIN_PREFIX).ok_or_else(|| Error::Validation {
        reason: "invalid model credential reference".to_owned(),
    })?;
    let entry = keyring::Entry::new(MODEL_CREDENTIAL_SERVICE, reference).map_err(|_| {
        Error::Authentication { host: MODEL_CREDENTIAL_SERVICE.to_owned(), username: None }
    })?;
    match entry.get_secret() {
        Ok(secret) => Ok(!secret.is_empty()),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(_) => {
            Err(Error::Authentication { host: MODEL_CREDENTIAL_SERVICE.to_owned(), username: None })
        }
    }
}

pub fn endpoint_allowed(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else { return false };
    url.scheme() == HTTPS_SCHEME
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            host == LOOPBACK_HOST
                || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
        })
}

pub async fn endpoint_reachable(url: &str) -> bool {
    if !endpoint_allowed(url) {
        return false;
    }
    let Ok(client) =
        reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build()
    else {
        return false;
    };
    client
        .get(url)
        .timeout(ENDPOINT_PROBE_TIMEOUT)
        .send()
        .await
        .is_ok_and(|response| response.status().is_success())
}

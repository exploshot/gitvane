use std::net::IpAddr;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::Instant;

const ENDPOINT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const MODEL_CREDENTIAL_SERVICE: &str = "com.gitvane.model.credentials.v1";
const KEYCHAIN_PREFIX: &str = "keychain:";
const LOOPBACK_HOST: &str = "localhost";
const HTTPS_SCHEME: &str = "https";
const SUBSCRIPTION_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const CLAUDE_PROGRAM: &str = "claude";
const CODEX_PROGRAM: &str = "codex";
const CLAUDE_CONFIG_DIRECTORY: &str = "CLAUDE_CONFIG_DIR";
const CODEX_CONFIG_DIRECTORY: &str = "CODEX_HOME";
const PATH_VARIABLE: &str = "PATH";
const HOME_VARIABLE: &str = "HOME";
const XDG_CONFIG_DIRECTORY: &str = "XDG_CONFIG_HOME";
const MODEL_PROVIDER_PROBE_TASK_FAILED: &str = "model provider probe task failed";

pub async fn next_probe_result(
    tasks: &mut JoinSet<(usize, Result<bool>)>,
    deadline: Instant,
) -> Result<Option<(usize, bool)>> {
    match tokio::time::timeout_at(deadline, tasks.join_next()).await {
        Ok(Some(Ok((index, Ok(ready))))) => Ok(Some((index, ready))),
        Ok(Some(Ok((_, Err(error))))) => Err(error),
        Ok(Some(Err(_))) => Err(Error::Ipc { detail: MODEL_PROVIDER_PROBE_TASK_FAILED.to_owned() }),
        Ok(None) | Err(_) => Ok(None),
    }
}

fn subscription_command(
    tool: AccountToolKind,
) -> (&'static str, &'static str, &'static [&'static str]) {
    match tool {
        AccountToolKind::ClaudeCode => {
            (CLAUDE_PROGRAM, CLAUDE_CONFIG_DIRECTORY, &["auth", "status"])
        }
        AccountToolKind::Codex => (CODEX_PROGRAM, CODEX_CONFIG_DIRECTORY, &["login", "status"]),
    }
}

pub fn subscription_program(tool: AccountToolKind) -> &'static str {
    subscription_command(tool).0
}

pub fn terminal_login_command(tool: AccountToolKind, profile: &Path) -> Result<String> {
    let (program, environment, _) = subscription_command(tool);
    let arguments = match tool {
        AccountToolKind::ClaudeCode => "auth login",
        AccountToolKind::Codex => "login",
    };
    let profile =
        profile.to_str().ok_or_else(|| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let escaped = profile.replace('\'', "'\\''");
    Ok(format!(
        "env -i PATH=\"$PATH\" HOME='{escaped}' XDG_CONFIG_HOME='{escaped}' {environment}='{escaped}' {program} {arguments}"
    ))
}

pub async fn subscription_authenticated(
    tool: AccountToolKind,
    profile: &Path,
    executable: &Path,
) -> Result<bool> {
    if !profile.is_dir() {
        return Ok(false);
    }
    let (_, environment, arguments) = subscription_command(tool);
    let path = std::env::var_os(PATH_VARIABLE)
        .ok_or_else(|| Error::AgentRun { reason: AgentRunError::Persistence })?;
    let mut command = Command::new(executable);
    command
        .args(arguments)
        .env_clear()
        .env(PATH_VARIABLE, path)
        .env(HOME_VARIABLE, profile)
        .env(XDG_CONFIG_DIRECTORY, profile)
        .env(environment, profile)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = match tokio::time::timeout(SUBSCRIPTION_PROBE_TIMEOUT, command.status()).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Ok(Err(_)) | Err(_) => return Err(Error::AgentRun { reason: AgentRunError::Persistence }),
    };
    Ok(status.success())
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

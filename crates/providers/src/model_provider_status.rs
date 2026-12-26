use std::ffi::OsStr;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use tokio::task::JoinSet;
use tokio::time::Instant;

const ENDPOINT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const LOOPBACK_HOST: &str = "localhost";
const HTTPS_SCHEME: &str = "https";
const CLAUDE_CONFIG_DIRECTORY: &str = "CLAUDE_CONFIG_DIR";
const CODEX_CONFIG_DIRECTORY: &str = "CODEX_HOME";
const CLAUDE_PROGRAM: &str = "claude";
const CODEX_PROGRAM: &str = "codex";
const ENV_EXECUTABLE: &str = "/usr/bin/env";
const TERMINAL_PATH: &str = "PATH=\"$PATH\"";
const PERSONAL_VARIABLES: &str = "HOME=\"$HOME\" USER=\"$USER\" LOGNAME=\"$LOGNAME\"";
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

fn subscription_command(
    tool: AccountToolKind,
) -> Result<(&'static str, &'static str, &'static str)> {
    match tool {
        AccountToolKind::ClaudeCode => Ok((CLAUDE_CONFIG_DIRECTORY, CLAUDE_PROGRAM, "auth login")),
        AccountToolKind::Codex => Ok((CODEX_CONFIG_DIRECTORY, CODEX_PROGRAM, "login")),
        AccountToolKind::Antigravity => Err(Error::ModelProviderLoginUnavailable),
    }
}

pub fn terminal_login_command(tool: AccountToolKind, profile: &Path) -> Result<String> {
    let (environment, program, arguments) = subscription_command(tool)?;
    let variables = match tool {
        AccountToolKind::ClaudeCode => {
            let mut variables = vec![PERSONAL_VARIABLES.to_owned()];
            for (key, value) in agents::claude_config_environment(profile)? {
                variables.push(format!("{}={}", key.to_string_lossy(), quoted(&value)?));
            }
            variables.join(" ")
        }
        _ => {
            let profile = quoted(profile.as_os_str())?;
            format!("HOME={profile} XDG_CONFIG_HOME={profile} {environment}={profile}")
        }
    };
    Ok(format!("{ENV_EXECUTABLE} -i {TERMINAL_PATH} {variables} {program} {arguments}"))
}

fn quoted(value: &OsStr) -> Result<String> {
    let value = value.to_str().ok_or(Error::AgentRun { reason: AgentRunError::Persistence })?;
    Ok(format!("'{}'", value.replace('\'', "'\\''")))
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

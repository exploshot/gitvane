use crate::cli_driver::CLAUDE_CONFIG_DIR_KEY;
use crate::vendor_auth_probe::{VendorSignIn, classify};
use serde::Deserialize;
use shared_errors::{AgentToolingRejection, Error, Result};
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

const ANTHROPIC_CONFIG_DIR_KEY: &str = "ANTHROPIC_CONFIG_DIR";
const ANTHROPIC_DIRECTORY: &str = "anthropic";
const HOME_KEY: &str = "HOME";
const USER_KEYS: [&str; 2] = ["USER", "LOGNAME"];
const PATH_KEY: &str = "PATH";
const STATUS_ARGUMENTS: [&str; 3] = ["auth", "status", "--json"];
const LOGOUT_ARGUMENTS: [&str; 2] = ["auth", "logout"];
const SUBSCRIPTION_METHOD: &str = "claude.ai";
const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
const ANSWER_POLL: Duration = Duration::from_millis(20);
const ANSWER_LIMIT: u64 = 65_536;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
    auth_method: Option<String>,
    email: Option<String>,
}

pub fn claude_config_environment(profile: &Path) -> Result<[(OsString, OsString); 2]> {
    if !profile.is_absolute() {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    Ok([
        (CLAUDE_CONFIG_DIR_KEY.into(), profile.into()),
        (ANTHROPIC_CONFIG_DIR_KEY.into(), profile.join(ANTHROPIC_DIRECTORY).into()),
    ])
}

pub fn claude_account_environment(profile: &Path) -> Result<Vec<(OsString, OsString)>> {
    let home = std::env::var_os(HOME_KEY)
        .filter(|home| !home.is_empty())
        .ok_or(Error::ModelProviderLoginUnavailable)?;
    let mut environment = vec![(OsString::from(HOME_KEY), home)];
    environment.extend(
        USER_KEYS
            .iter()
            .filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value))),
    );
    environment.extend(claude_config_environment(profile)?);
    Ok(environment)
}

pub fn claude_sign_in(program: &Path, root: &Path, profile: &Path) -> Result<VendorSignIn> {
    if !own_folder(root, profile)? {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    let (exit, answer) = ask(program, profile, &STATUS_ARGUMENTS)?;
    let status: AuthStatus = serde_json::from_slice(&answer).map_err(|_| refused(exit))?;
    Ok(VendorSignIn {
        signed_in: status.logged_in && status.auth_method.as_deref() == Some(SUBSCRIPTION_METHOD),
        email: classify(Ok(status.email)),
    })
}

pub fn claude_sign_out(program: &Path, root: &Path, profile: &Path) -> Result<()> {
    own_folder(root, profile)?;
    let (exit, _) = ask(program, profile, &LOGOUT_ARGUMENTS)?;
    if exit.success() { Ok(()) } else { Err(refused(exit)) }
}

fn own_folder(root: &Path, profile: &Path) -> Result<bool> {
    let refused_path = || Error::AgentTooling { reason: AgentToolingRejection::PathRejected };
    if profile.parent() != Some(root) {
        return Err(refused_path());
    }
    match std::fs::symlink_metadata(profile) {
        Ok(found) if found.is_dir() => Ok(true),
        Ok(_) => Err(refused_path()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(refused(error)),
    }
}

fn ask(program: &Path, profile: &Path, arguments: &[&str]) -> Result<(ExitStatus, Vec<u8>)> {
    let environment = claude_account_environment(profile)?;
    let directory = program.parent().ok_or(Error::ModelProviderLoginUnavailable)?;
    let path = std::env::join_paths(
        std::iter::once(directory.to_path_buf()).chain(crate::cli_launch_paths()?),
    )
    .map_err(refused)?;
    let mut child = shared_types::child_environment::command(program)
        .args(arguments)
        .current_dir(profile.parent().ok_or(Error::ModelProviderLoginUnavailable)?)
        .env_clear()
        .env(PATH_KEY, path)
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(refused)?;
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    let exit = loop {
        if let Some(exit) = child.try_wait().map_err(refused)? {
            break exit;
        }
        if Instant::now() >= deadline {
            child.kill().map_err(refused)?;
            child.wait().map_err(refused)?;
            return Err(Error::ModelProviderLoginTimedOut);
        }
        std::thread::sleep(ANSWER_POLL);
    };
    let mut answer = Vec::new();
    child
        .stdout
        .take()
        .ok_or(Error::ModelProviderLoginUnavailable)?
        .take(ANSWER_LIMIT)
        .read_to_end(&mut answer)
        .map_err(refused)?;
    Ok((exit, answer))
}

fn refused(cause: impl std::fmt::Display) -> Error {
    Error::ModelProviderLoginRejected { detail: cause.to_string() }
}

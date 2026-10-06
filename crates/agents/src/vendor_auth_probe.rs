use crate::{
    MAX_WORKER_PROCESS_RUNTIME, MAX_WORKER_PROFILE_ARGUMENTS, MAX_WORKER_PROFILE_ENVIRONMENT,
    WorkerProcessProfile,
};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

const CLAUDE_PROGRAM: &str = "claude";
const CODEX_PROGRAM: &str = "codex";
const CLAUDE_CONFIG_DIRECTORY: &str = "CLAUDE_CONFIG_DIR";
const CODEX_CONFIG_DIRECTORY: &str = "CODEX_HOME";
const HOME_VARIABLE: &str = "HOME";
const PATH_VARIABLE: &str = "PATH";
const XDG_CONFIG_DIRECTORY: &str = "XDG_CONFIG_HOME";
const AUTH_PROBE_RUNTIME: Duration = Duration::from_secs(2);

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn program(tool: AccountToolKind) -> &'static str {
    match tool {
        AccountToolKind::ClaudeCode => CLAUDE_PROGRAM,
        AccountToolKind::Codex => CODEX_PROGRAM,
    }
}

fn profile_command(tool: AccountToolKind) -> (&'static str, &'static [&'static str]) {
    match tool {
        AccountToolKind::ClaudeCode => (CLAUDE_CONFIG_DIRECTORY, &["auth", "status"]),
        AccountToolKind::Codex => (CODEX_CONFIG_DIRECTORY, &["login", "status"]),
    }
}

pub fn resolve_vendor_cli(tool: AccountToolKind) -> Result<PathBuf> {
    let search_path = std::env::var_os(PATH_VARIABLE).ok_or_else(unavailable)?;
    for directory in std::env::split_paths(&search_path) {
        if directory.as_os_str().is_empty() || !directory.is_absolute() {
            continue;
        }
        let candidate = directory.join(program(tool));
        let Ok(metadata) = fs::metadata(&candidate) else { continue };
        if !metadata.is_file() {
            continue;
        }
        let Ok(canonical) = fs::canonicalize(candidate) else { continue };
        if is_executable(&canonical) {
            return Ok(canonical);
        }
    }
    Err(unavailable())
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

fn canonical_profile(profile_root: &Path, profile: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(profile).map_err(|_| unavailable())?;
    if !metadata.file_type().is_dir() {
        return Err(unavailable());
    }
    let canonical_root = fs::canonicalize(profile_root).map_err(|_| unavailable())?;
    let canonical_profile = fs::canonicalize(profile).map_err(|_| unavailable())?;
    if canonical_profile != profile || !canonical_profile.starts_with(canonical_root) {
        return Err(unavailable());
    }
    Ok(canonical_profile)
}

pub async fn vendor_auth_probe(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    executable: &Path,
) -> Result<bool> {
    let canonical_executable = fs::canonicalize(executable).map_err(|_| unavailable())?;
    if canonical_executable != executable || !is_executable(executable) {
        return Err(unavailable());
    }
    let profile = canonical_profile(profile_root, profile)?;
    let (config_directory, arguments) = profile_command(tool);
    let path = std::env::var_os(PATH_VARIABLE).ok_or_else(unavailable)?;
    if arguments.len() > MAX_WORKER_PROFILE_ARGUMENTS
        || AUTH_PROBE_RUNTIME > MAX_WORKER_PROCESS_RUNTIME
    {
        return Err(unavailable());
    }
    let environment = vec![
        (OsString::from(PATH_VARIABLE), path),
        (OsString::from(HOME_VARIABLE), profile.as_os_str().to_owned()),
        (OsString::from(XDG_CONFIG_DIRECTORY), profile.as_os_str().to_owned()),
        (OsString::from(config_directory), profile.as_os_str().to_owned()),
    ];
    if environment.len() > MAX_WORKER_PROFILE_ENVIRONMENT {
        return Err(unavailable());
    }
    let launch = WorkerProcessProfile::new(
        executable.to_path_buf(),
        arguments.iter().map(OsString::from).collect(),
        environment,
    )
    .map_err(|_| unavailable())?;
    let mut command = Command::new(launch.executable());
    command
        .args(launch.arguments())
        .env_clear()
        .envs(launch.environment().iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(AUTH_PROBE_RUNTIME, command.status()).await {
        Ok(Ok(status)) => Ok(status.success()),
        Ok(Err(_)) | Err(_) => Err(unavailable()),
    }
}

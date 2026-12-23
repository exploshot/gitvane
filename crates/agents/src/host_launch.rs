use crate::GuestCommandSpec;
use crate::cli_driver::{CLAUDE_CONFIG_DIR_KEY, CLAUDE_PROGRAM, CODEX_HOME_KEY, CODEX_PROGRAM};
use crate::conflict_delivery::STAGED_CONFLICT_BUNDLE_PATH_ENV;
use crate::host_runner::{environment_refused, filtered_host_environment};
use shared_errors::{AgentToolingRejection, Error, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
pub const HOST_KEY_RUN_BASE_URL_ENV: &str = "GITVANE_HOST_KEY_BASE_URL";
pub const HOST_KEY_RUN_VALUE_ENV: &str = "GITVANE_HOST_KEY_RUN_VALUE";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

pub struct HostCliLocations {
    pub claude: PathBuf,
    pub codex: PathBuf,
}

pub fn host_executable(sentinel: &'static str, locations: &HostCliLocations) -> Result<PathBuf> {
    match sentinel {
        CLAUDE_PROGRAM => Ok(locations.claude.clone()),
        CODEX_PROGRAM => Ok(locations.codex.clone()),
        _ => Err(rejected(AgentToolingRejection::ProtocolRejected)),
    }
}

pub struct HostKeyRunValue(String);

impl HostKeyRunValue {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

pub struct HostKeyRunCredential {
    pub base_url: String,
    pub run_value: HostKeyRunValue,
}

const HOST_ENVIRONMENT_PASSTHROUGH: &[&str] =
    &[CLAUDE_CONFIG_DIR_KEY, CODEX_HOME_KEY, STAGED_CONFLICT_BUNDLE_PATH_ENV];

pub async fn host_cli_environment(
    spec: &GuestCommandSpec,
    worktree: &Path,
    key_run: Option<&HostKeyRunCredential>,
) -> Result<Vec<(OsString, OsString)>> {
    if !worktree.is_absolute() {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    let mut environment = filtered_host_environment(&[]).await?;
    let has_config_dir = spec
        .environment
        .iter()
        .any(|(key, _)| key == CLAUDE_CONFIG_DIR_KEY || key == CODEX_HOME_KEY);
    if !has_config_dir {
        return Err(environment_refused());
    }
    for (key, value) in spec
        .environment
        .iter()
        .filter(|(key, _)| HOST_ENVIRONMENT_PASSTHROUGH.contains(&key.as_str()))
    {
        environment.push((OsString::from(key.as_str()), OsString::from(value.as_str())));
    }
    git_engine::stage_microvm_worktree_gitdir(worktree)?;
    environment.push((
        OsString::from(GIT_DIR_ENV),
        worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).into_os_string(),
    ));
    environment.push((OsString::from(GIT_WORK_TREE_ENV), worktree.as_os_str().to_owned()));
    if let Some(credential) = key_run {
        if credential.base_url.is_empty() || credential.run_value.expose().is_empty() {
            return Err(environment_refused());
        }
        environment.push((
            OsString::from(HOST_KEY_RUN_BASE_URL_ENV),
            OsString::from(credential.base_url.clone()),
        ));
        environment.push((
            OsString::from(HOST_KEY_RUN_VALUE_ENV),
            OsString::from(credential.run_value.expose().to_owned()),
        ));
    }
    Ok(environment)
}

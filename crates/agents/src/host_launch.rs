use crate::GuestCommandSpec;
use crate::cli_driver::{
    ANTHROPIC_BASE_URL_KEY, CLAUDE_CONFIG_DIR_KEY, CLAUDE_ENV_KEY, CLAUDE_PROGRAM, CODEX_ENV_KEY,
    CODEX_HOME_KEY, CODEX_PROGRAM, codex_key_config_args,
};
use crate::conflict_delivery::STAGED_CONFLICT_BUNDLE_PATH_ENV;
use crate::host_runner::filtered_host_environment;
use shared_errors::{AgentToolingRejection, Error, Result};
use std::ffi::OsString;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const KEY_CONFIG_DIRECTORY_MODE: u32 = 0o700;
const PERMISSION_MODE_MASK: u32 = 0o7777;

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

pub fn locate_host_cli(name: &str) -> Result<PathBuf> {
    for directory in crate::host_process::cli_launch_paths()? {
        let candidate = directory.join(name);
        if crate::host_process::executable_file(&candidate) {
            return Ok(candidate);
        }
    }
    Err(rejected(AgentToolingRejection::HostProfileRequired))
}

pub fn host_cli_locations_for(sentinel: &'static str) -> Result<HostCliLocations> {
    let name = match sentinel {
        CLAUDE_PROGRAM => "claude",
        CODEX_PROGRAM => "codex",
        _ => return Err(rejected(AgentToolingRejection::ProtocolRejected)),
    };
    let resolved = locate_host_cli(name)?;
    Ok(HostCliLocations { claude: resolved.clone(), codex: resolved })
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
    config_directory: tempfile::TempDir,
}

impl HostKeyRunCredential {
    pub fn new(base_url: String, run_value: HostKeyRunValue, config_root: &Path) -> Result<Self> {
        if !config_root.is_absolute() {
            return Err(rejected(AgentToolingRejection::HostKeyConfigurationRejected));
        }
        let config_directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(KEY_CONFIG_DIRECTORY_MODE))
            .tempdir_in(config_root)
            .map_err(|_| rejected(AgentToolingRejection::HostKeyConfigurationRejected))?;
        Ok(Self { base_url, run_value, config_directory })
    }

    pub fn config_directory(&self) -> &Path {
        self.config_directory.path()
    }

    fn check_config_directory(&self, worktree: &Path) -> Result<()> {
        let refused = || rejected(AgentToolingRejection::HostKeyConfigurationRejected);
        let path = self.config_directory();
        let worktree = worktree.canonicalize().map_err(|_| refused())?;
        if path.canonicalize().map_err(|_| refused())?.starts_with(worktree) {
            return Err(refused());
        }
        let metadata = std::fs::symlink_metadata(path).map_err(|_| refused())?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & PERMISSION_MODE_MASK != KEY_CONFIG_DIRECTORY_MODE
            || std::fs::read_dir(path)
                .map_err(|_| refused())?
                .next()
                .transpose()
                .map_err(|_| refused())?
                .is_some()
        {
            return Err(refused());
        }
        Ok(())
    }
}

const HOST_ENVIRONMENT_PASSTHROUGH: &[&str] =
    &[CLAUDE_CONFIG_DIR_KEY, CODEX_HOME_KEY, STAGED_CONFLICT_BUNDLE_PATH_ENV];

pub async fn host_cli_environment(
    spec: &mut GuestCommandSpec,
    worktree: &Path,
    key_run: Option<&HostKeyRunCredential>,
) -> Result<Vec<(OsString, OsString)>> {
    if !worktree.is_absolute() {
        return Err(rejected(AgentToolingRejection::ProtocolRejected));
    }
    let has_config_dir = spec
        .environment
        .iter()
        .any(|(key, _)| key == CLAUDE_CONFIG_DIR_KEY || key == CODEX_HOME_KEY);
    if !has_config_dir && key_run.is_none() {
        return Err(rejected(AgentToolingRejection::HostProfileRequired));
    }
    let mut environment = Vec::new();
    let mut key_arguments = Vec::new();
    if let Some(credential) = key_run {
        if credential.base_url.is_empty() || credential.run_value.expose().is_empty() {
            return Err(rejected(AgentToolingRejection::HostKeyCredentialInvalid));
        }
        if has_config_dir {
            return Err(rejected(AgentToolingRejection::HostKeyConfigurationRejected));
        }
        credential.check_config_directory(worktree)?;
        let (key, config_key) = match spec.program {
            CLAUDE_PROGRAM => {
                environment.push((
                    OsString::from(ANTHROPIC_BASE_URL_KEY),
                    OsString::from(credential.base_url.as_str()),
                ));
                (CLAUDE_ENV_KEY, CLAUDE_CONFIG_DIR_KEY)
            }
            CODEX_PROGRAM => {
                key_arguments = codex_key_config_args(&credential.base_url);
                (CODEX_ENV_KEY, CODEX_HOME_KEY)
            }
            _ => return Err(rejected(AgentToolingRejection::HostKeyProgramUnsupported)),
        };
        environment.push((OsString::from(key), OsString::from(credential.run_value.expose())));
        environment.push((
            OsString::from(config_key),
            credential.config_directory().as_os_str().to_owned(),
        ));
    }
    environment.extend(filtered_host_environment(&[]).await?);
    for (key, value) in spec
        .environment
        .iter()
        .filter(|(key, _)| HOST_ENVIRONMENT_PASSTHROUGH.contains(&key.as_str()))
    {
        environment.push((OsString::from(key.as_str()), OsString::from(value.as_str())));
    }
    environment.push((
        OsString::from(GIT_DIR_ENV),
        worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).into_os_string(),
    ));
    environment.push((OsString::from(GIT_WORK_TREE_ENV), worktree.as_os_str().to_owned()));
    git_engine::stage_microvm_worktree_gitdir(worktree)?;
    spec.arguments.splice(0..0, key_arguments);
    Ok(environment)
}

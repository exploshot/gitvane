use crate::GuestCommandSpec;
use crate::cli_driver::{
    ANTHROPIC_BASE_URL_KEY, CLAUDE_CONFIG_DIR_KEY, CLAUDE_ENV_KEY, CLAUDE_PROGRAM, CODEX_ENV_KEY,
    CODEX_HOME_KEY, CODEX_PROGRAM, CODEX_STDIN_ARGUMENT, codex_key_config_args,
    codex_writable_roots,
};
use crate::conflict_delivery::STAGED_CONFLICT_BUNDLE_PATH_ENV;
use crate::host_runner::filtered_host_environment;
use crate::microvm::backend::{AccountDisks, GuestLayerDisk};
use crate::microvm::protocol::SHARE_MOUNT_POINT;
use crate::{HostRelayListener, LaneLaunch};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::account_registry::AccountId;
use shared_types::agent_runtime::{AgentRunId, IsolationClass};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::watch;

const CLAUDE_RESUME_ARGUMENT: &str = "--resume";
const CODEX_RESUME_COMMAND: &str = "resume";
pub(crate) const GIT_DIR_ENV: &str = "GIT_DIR";
pub(crate) const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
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

pub trait HostKeyLease: Send + Sync {
    fn base_url(&self) -> &str;
    fn run_value(&self) -> &str;
    fn revoke(&self);
    fn refusal(&self) -> watch::Receiver<Option<Error>>;
}

pub type HostKeyLeaseOpener = Arc<
    dyn Fn(AccountId, AgentRunId) -> crate::AgentRunFuture<Box<dyn HostKeyLease>> + Send + Sync,
>;

pub struct HostKeyRunCredential {
    lease: Box<dyn HostKeyLease>,
    config_directory: PathBuf,
}

impl HostKeyRunCredential {
    pub fn new(lease: Box<dyn HostKeyLease>, config_directory: PathBuf) -> Result<Self> {
        if !config_directory.is_absolute() {
            return Err(rejected(AgentToolingRejection::HostKeyConfigurationRejected));
        }
        Ok(Self { lease, config_directory })
    }

    pub fn base_url(&self) -> &str {
        self.lease.base_url()
    }

    pub fn run_value(&self) -> &str {
        self.lease.run_value()
    }

    pub fn revoke(&self) {
        self.lease.revoke();
    }

    pub fn refusal(&self) -> watch::Receiver<Option<Error>> {
        self.lease.refusal()
    }

    pub fn config_directory(&self) -> &Path {
        &self.config_directory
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
            || metadata.file_type().is_symlink()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & PERMISSION_MODE_MASK != KEY_CONFIG_DIRECTORY_MODE
        {
            return Err(refused());
        }
        Ok(())
    }
}

const HOME_ENV: &str = "HOME";
const CLAUDE_SETTINGS_ARGUMENT: &str = "--settings";
const CLAUDE_MEMORY_EXCLUDES_KEY: &str = "claudeMdExcludes";
const PERSONAL_MEMORY_PATTERNS: [&str; 3] = ["CLAUDE.md", "CLAUDE.local.md", ".claude/**"];
const HOST_ENVIRONMENT_PASSTHROUGH: &[&str] =
    &[CLAUDE_CONFIG_DIR_KEY, CODEX_HOME_KEY, STAGED_CONFLICT_BUNDLE_PATH_ENV];

pub async fn host_cli_environment(
    spec: &mut GuestCommandSpec,
    worktree: &Path,
    key_run: Option<&HostKeyRunCredential>,
    cancel: &git_engine::CloneCancelHandle,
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
        if credential.base_url().is_empty() || credential.run_value().is_empty() {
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
                    OsString::from(credential.base_url()),
                ));
                (CLAUDE_ENV_KEY, CLAUDE_CONFIG_DIR_KEY)
            }
            CODEX_PROGRAM => {
                key_arguments = codex_key_config_args(credential.base_url());
                (CODEX_ENV_KEY, CODEX_HOME_KEY)
            }
            _ => return Err(rejected(AgentToolingRejection::HostKeyProgramUnsupported)),
        };
        environment.push((OsString::from(key), OsString::from(credential.run_value())));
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
    if spec.program == CLAUDE_PROGRAM {
        separate_from_personal_setup(&mut environment, &mut spec.arguments)?;
    }
    environment.push((
        OsString::from(GIT_DIR_ENV),
        worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).into_os_string(),
    ));
    environment.push((OsString::from(GIT_WORK_TREE_ENV), worktree.as_os_str().to_owned()));
    git_engine::stage_microvm_worktree_gitdir(worktree, cancel)?;
    let guest_roots = codex_writable_roots(Path::new(SHARE_MOUNT_POINT))?;
    for argument in spec.arguments.iter_mut().filter(|argument| **argument == guest_roots) {
        *argument = codex_writable_roots(worktree)?;
    }
    spec.arguments.splice(0..0, key_arguments);
    add_resume_arguments(spec)?;
    Ok(environment)
}

fn separate_from_personal_setup(
    environment: &mut Vec<(OsString, OsString)>,
    arguments: &mut Vec<String>,
) -> Result<()> {
    let value = |wanted: &str| {
        environment.iter().find(|(key, _)| key == wanted).map(|(_, value)| PathBuf::from(value))
    };
    let refused = || rejected(AgentToolingRejection::HostProfileRequired);
    let config = value(CLAUDE_CONFIG_DIR_KEY).ok_or_else(refused)?;
    let home = value(HOME_ENV).ok_or_else(refused)?;
    let [_, anthropic] = crate::claude_config_environment(&config)?;
    environment.push(anthropic);
    let excluded = PERSONAL_MEMORY_PATTERNS
        .iter()
        .map(|pattern| home.join(pattern).into_os_string().into_string().map_err(|_| refused()))
        .collect::<Result<Vec<_>>>()?;
    arguments.extend([
        CLAUDE_SETTINGS_ARGUMENT.to_owned(),
        serde_json::json!({ CLAUDE_MEMORY_EXCLUDES_KEY: excluded }).to_string(),
    ]);
    Ok(())
}

fn add_resume_arguments(spec: &mut GuestCommandSpec) -> Result<()> {
    let Some(session) = spec.resume_session.take() else {
        return Ok(());
    };
    let resume = match spec.program {
        CLAUDE_PROGRAM => CLAUDE_RESUME_ARGUMENT,
        CODEX_PROGRAM => CODEX_RESUME_COMMAND,
        _ => return Err(rejected(AgentToolingRejection::ProtocolRejected)),
    };
    if spec.program == CODEX_PROGRAM {
        if spec.arguments.pop().as_deref() != Some(CODEX_STDIN_ARGUMENT) {
            return Err(rejected(AgentToolingRejection::ProtocolRejected));
        }
        spec.arguments.extend([resume.to_owned(), session.into(), CODEX_STDIN_ARGUMENT.to_owned()]);
    } else {
        spec.arguments.extend([resume.to_owned(), session.into()]);
    }
    Ok(())
}

pub struct PreparedLaneLaunch {
    pub launch: LaneLaunch,
    pub relay: Option<HostRelayListener>,
    pub host_key: Option<HostKeyRunCredential>,
    pub server_environment: Vec<(OsString, OsString)>,
    pub account_disks: Option<AccountDisks>,
    pub keyed_program: Option<GuestLayerDisk>,
}

impl PreparedLaneLaunch {
    pub fn guest(launch: LaneLaunch) -> Self {
        Self {
            launch,
            relay: None,
            host_key: None,
            server_environment: Vec::new(),
            account_disks: None,
            keyed_program: None,
        }
    }

    pub fn command(&self) -> &GuestCommandSpec {
        self.launch.command()
    }

    pub fn model_host(&self) -> Option<&str> {
        self.launch.model_host()
    }

    pub fn restricted_to_reading(self, isolation: IsolationClass) -> Result<Self> {
        let command = self.command().clone().restricted_to_reading(isolation)?;
        Ok(self.with_command(command))
    }

    pub fn allowing_file_reads(self, isolation: IsolationClass) -> Result<Self> {
        let command = self.command().clone().allowing_file_reads(isolation)?;
        Ok(self.with_command(command))
    }

    pub fn allowing_provider_web(self) -> Self {
        let command = self.command().clone().allowing_provider_web();
        self.with_command(command)
    }

    pub fn allowing_file_edits(self, isolation: IsolationClass) -> Result<Self> {
        let command = self.command().clone().allowing_file_edits(isolation)?;
        Ok(self.with_command(command))
    }

    pub fn with_command(self, command: GuestCommandSpec) -> Self {
        Self { launch: self.launch.with_command(command), ..self }
    }
}

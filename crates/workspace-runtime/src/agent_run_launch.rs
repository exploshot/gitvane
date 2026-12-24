pub use agents::{GuestLaunchProfile, GuestRunLaunch};
use agents::{
    MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROFILE_ENVIRONMENT, MAX_WORKER_PROFILE_VALUE_BYTES,
    WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
};
pub use agents::{
    cli_launch_paths, cli_search_paths, cli_search_paths_in, cli_search_paths_without_shell,
    run_host_relay_helper,
};

use shared_errors::{
    AgentRunError, Error, InvalidRequestSite, MicroVmRefusal, MicroVmStage, Result,
};
use shared_types::AgentCli;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const GUEST_PROGRAM_CODEX: &str = "codex";
const GUEST_PROGRAM_CLAUDE: &str = "claude";
const GUEST_PROGRAM_ANTIGRAVITY: &str = "antigravity";
pub const LOCAL_TASK_PROFILE: &str = "local-task";
const WORKER_TTL: Duration = Duration::from_secs(3600);
const WORKER_HEARTBEAT: Duration = Duration::from_secs(1);
const WORKER_RUNTIME: Duration = Duration::from_secs(3600);
const WORKER_STOP_WINDOW: Duration = Duration::from_secs(5);
const WORKER_OUTPUT_UPDATES: usize = MAX_WORKER_OUTPUT_UPDATES;
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;

#[derive(Clone, Default)]
pub struct RunLaunchConfig {
    profiles: BTreeMap<String, Arc<WorkerProcessProfile>>,
    guest_profiles: BTreeMap<String, GuestLaunchProfile>,
    installed_guest_profiles: Option<[GuestLaunchProfile; 3]>,
    invalid: bool,
}

impl RunLaunchConfig {
    pub fn from_store_and_host_environment(store: &store::SqlStore) -> Result<Self> {
        let mut config = Self::default();
        match store::load_local_task_launch_override(store) {
            Ok(Some(profile)) => {
                if config.apply_persisted_override(profile).is_err() {
                    config.invalid = true;
                }
            }
            Ok(None) => {}
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestProtocol, .. }) => {
                config.invalid = true;
            }
            Err(error) => return Err(error),
        }
        Ok(config)
    }

    fn apply_persisted_override(&mut self, profile: store::LocalTaskLaunchOverride) -> Result<()> {
        let environment = environment_from_allowlist(profile.environment_allowlist)?;
        self.profiles.remove(LOCAL_TASK_PROFILE);
        self.guest_profiles.remove(LOCAL_TASK_PROFILE);
        self.insert(
            LOCAL_TASK_PROFILE.to_owned(),
            profile.program,
            profile.arguments.into_iter().map(OsString::from).collect(),
            environment,
        )?;
        if let Some(program) = profile.guest_program {
            self.insert_guest(
                LOCAL_TASK_PROFILE.to_owned(),
                program,
                profile.guest_arguments,
                profile.guest_environment_names,
            )?;
        } else if !profile.guest_arguments.is_empty() || !profile.guest_environment_names.is_empty()
        {
            return Err(invalid_profile());
        }
        Ok(())
    }

    pub fn resolve_guest_run(&self, cli: AgentCli) -> Result<GuestRunLaunch> {
        if self.invalid {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        let program = guest_program(cli);
        let (profile, environment) = if self.guest_profiles.contains_key(LOCAL_TASK_PROFILE) {
            let host = self.profiles.get(LOCAL_TASK_PROFILE).ok_or_else(invalid_profile)?;
            (self.resolve_guest(LOCAL_TASK_PROFILE)?, host.environment().to_vec())
        } else {
            let profiles = self
                .installed_guest_profiles
                .as_ref()
                .ok_or_else(|| local_task_error(MicroVmRefusal::MissingLaunchProfile))?;
            let profile = match cli {
                AgentCli::Codex => &profiles[0],
                AgentCli::ClaudeCode => &profiles[1],
                AgentCli::Antigravity => &profiles[2],
            };
            (profile.clone(), Vec::new())
        };
        if profile.program != program {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(GuestRunLaunch { profile, environment, limits: worker_limits() })
    }

    pub fn with_installed_guest_image(mut self) -> Self {
        self.installed_guest_profiles =
            Some([AgentCli::Codex, AgentCli::ClaudeCode, AgentCli::Antigravity].map(|cli| {
                GuestLaunchProfile {
                    program: guest_program(cli).to_owned(),
                    arguments: Vec::new(),
                    environment_names: Vec::new(),
                }
            }));
        self
    }

    pub fn insert(
        &mut self,
        name: String,
        program: PathBuf,
        arguments: Vec<OsString>,
        environment: Vec<(OsString, OsString)>,
    ) -> Result<()> {
        validate_host_executable(&program)?;
        self.insert_profile(name, program, arguments, environment)
    }

    fn insert_profile(
        &mut self,
        name: String,
        program: PathBuf,
        arguments: Vec<OsString>,
        environment: Vec<(OsString, OsString)>,
    ) -> Result<()> {
        if name.is_empty()
            || name.chars().any(char::is_control)
            || self.profiles.contains_key(&name)
            || !program.is_absolute()
            || !program
                .components()
                .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
        {
            return Err(invalid_profile());
        }
        let profile = WorkerProcessProfile::new(program, arguments, environment)
            .map_err(|_| invalid_profile())?;
        self.profiles.insert(name, Arc::new(profile));
        Ok(())
    }

    pub fn insert_guest(
        &mut self,
        name: String,
        program: String,
        arguments: Vec<String>,
        environment_names: Vec<String>,
    ) -> Result<()> {
        if !self.profiles.contains_key(&name)
            || self.guest_profiles.contains_key(&name)
            || !matches!(program.as_str(), GUEST_PROGRAM_CODEX | GUEST_PROGRAM_CLAUDE)
            || arguments.len() > agents::MAX_WORKER_PROFILE_ARGUMENTS
            || environment_names.len() > MAX_WORKER_PROFILE_ENVIRONMENT
            || arguments.iter().any(|value| {
                !value.starts_with("--")
                    || value.len() <= 2
                    || value.len() > MAX_WORKER_PROFILE_VALUE_BYTES
                    || !value[2..].bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
            || environment_names.iter().any(|name| {
                name.is_empty()
                    || name.len() > MAX_WORKER_PROFILE_VALUE_BYTES
                    || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
            || environment_names.iter().collect::<BTreeSet<_>>().len() != environment_names.len()
        {
            return Err(invalid_profile());
        }
        self.guest_profiles
            .insert(name, GuestLaunchProfile { program, arguments, environment_names });
        Ok(())
    }

    pub fn resolve_guest(&self, name: &str) -> Result<GuestLaunchProfile> {
        if self.invalid {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        if !self.profiles.contains_key(name) {
            return Err(invalid_profile());
        }
        self.guest_profiles.get(name).cloned().ok_or_else(invalid_profile)
    }

    pub fn timing(&self) -> WorkerTiming {
        WorkerTiming { ttl: WORKER_TTL, heartbeat_interval: WORKER_HEARTBEAT }
    }
}

pub fn parse_local_task_launch_override(raw: &str) -> Result<store::LocalTaskLaunchOverride> {
    if raw.len() > store::DURABLE_RECORD_BUDGET_BYTES {
        return Err(invalid_profile());
    }
    serde_json::from_str(raw).map_err(|_| invalid_profile())
}

pub fn set_local_task_launch_override(
    store: &store::SqlStore,
    profile: Option<store::LocalTaskLaunchOverride>,
) -> Result<RunLaunchConfig> {
    let mut config = RunLaunchConfig::default();
    match profile {
        Some(profile) => {
            config.apply_persisted_override(profile.clone()).map_err(|error| match error {
                Error::AgentRun {
                    reason: AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::CliProfileInvalid,
                    },
                } => {
                    local_task_error(MicroVmRefusal::InvalidGuestProtocol)
                }
                error => error,
            })?;
            store::put_local_task_launch_override(store, &profile)?;
        }
        None => store::clear_local_task_launch_override(store)?,
    }
    Ok(config)
}

fn validate_host_executable(program: &Path) -> Result<()> {
    let metadata = match std::fs::metadata(program) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(invalid_profile());
        }
        Err(error) => {
            return Err(local_task_error(MicroVmRefusal::LaunchExecutableUnreadable(
                error.kind().into(),
            )));
        }
    };
    if !metadata.is_file() || metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK == 0 {
        return Err(invalid_profile());
    }
    Ok(())
}

fn guest_program(cli: AgentCli) -> &'static str {
    match cli {
        AgentCli::Codex => GUEST_PROGRAM_CODEX,
        AgentCli::ClaudeCode => GUEST_PROGRAM_CLAUDE,
        AgentCli::Antigravity => GUEST_PROGRAM_ANTIGRAVITY,
    }
}

fn environment_from_allowlist(names: Vec<String>) -> Result<Vec<(OsString, OsString)>> {
    if names.len() > MAX_WORKER_PROFILE_ENVIRONMENT {
        return Err(invalid_profile());
    }
    names
        .into_iter()
        .map(|key| {
            if key.is_empty()
                || key.len() > MAX_WORKER_PROFILE_VALUE_BYTES
                || !key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err(invalid_profile());
            }
            let value = std::env::var_os(&key).ok_or_else(invalid_profile)?;
            Ok((OsString::from(key), value))
        })
        .collect()
}

fn worker_limits() -> WorkerProcessLimits {
    WorkerProcessLimits {
        max_runtime: WORKER_RUNTIME,
        termination_grace: WORKER_STOP_WINDOW,
        drain_deadline: WORKER_STOP_WINDOW,
        output_updates: WORKER_OUTPUT_UPDATES,
    }
}

fn invalid_profile() -> Error {
    Error::invalid_agent_run(InvalidRequestSite::CliProfileInvalid)
}

fn local_task_error(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason }
}

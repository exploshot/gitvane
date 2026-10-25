use agents::{
    MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROFILE_ENVIRONMENT, MAX_WORKER_PROFILE_VALUE_BYTES,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
};
use serde::Deserialize;
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::AgentCli;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const CONFIG_ENVIRONMENT: &str = "GITVANE_AGENT_RUNNER_PROFILES";
const PATH_ENVIRONMENT: &str = "PATH";
const GUEST_PROGRAM_CODEX: &str = "codex";
const GUEST_PROGRAM_CLAUDE: &str = "claude";
const LOCAL_TASK_REFS_ENVIRONMENT: &str = "GITVANE_AGENT_LOCAL_TASK_REFS";
const INVALID_HOST_CONFIGURATION: &str = "agent run launch configuration is invalid";
pub const LOCAL_TASK_PROFILE: &str = "local-task";
const WORKER_TTL: Duration = Duration::from_secs(3600);
const WORKER_HEARTBEAT: Duration = Duration::from_secs(1);
const WORKER_RUNTIME: Duration = Duration::from_secs(3600);
const WORKER_STOP_WINDOW: Duration = Duration::from_secs(5);
const WORKER_OUTPUT_UPDATES: usize = MAX_WORKER_OUTPUT_UPDATES;
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
const THIRD_PARTY_TASK_PREFIXES: &[&str] =
    &["provider", "pr", "review", "github", "gitlab", "thirdparty"];

#[derive(Clone, Default)]
pub struct RunLaunchConfig {
    profiles: BTreeMap<String, Arc<WorkerProcessProfile>>,
    guest_profiles: BTreeMap<String, GuestLaunchProfile>,
    local_task_refs: BTreeSet<String>,
    search_paths: Option<Vec<PathBuf>>,
    invalid: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostProfile {
    program: PathBuf,
    arguments: Vec<String>,
    environment_allowlist: Vec<String>,
    #[serde(default)]
    guest_program: Option<String>,
    #[serde(default)]
    guest_arguments: Vec<String>,
    #[serde(default)]
    guest_environment_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestLaunchProfile {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment_names: Vec<String>,
}

impl RunLaunchConfig {
    pub fn from_host_environment() -> Self {
        match Self::parse_host_environment() {
            Ok(config) => config,
            Err(_) => {
                eprintln!("{INVALID_HOST_CONFIGURATION}");
                Self {
                    profiles: BTreeMap::new(),
                    guest_profiles: BTreeMap::new(),
                    local_task_refs: BTreeSet::new(),
                    search_paths: None,
                    invalid: true,
                }
            }
        }
    }

    fn parse_host_environment() -> Result<Self> {
        let mut config = Self::default();
        if let Some(raw) = std::env::var_os(LOCAL_TASK_REFS_ENVIRONMENT) {
            let raw = raw.into_string().map_err(|_| invalid_profile())?;
            let refs: BTreeSet<String> =
                serde_json::from_str(&raw).map_err(|_| invalid_profile())?;
            for task_ref in refs {
                config.register_local_task_ref(task_ref)?;
            }
        }
        let Some(raw) = std::env::var_os(CONFIG_ENVIRONMENT) else {
            return Ok(config);
        };
        let raw = raw.into_string().map_err(|_| invalid_profile())?;
        let entries: BTreeMap<String, HostProfile> =
            serde_json::from_str(&raw).map_err(|_| invalid_profile())?;
        for (name, profile) in entries {
            if profile.environment_allowlist.len() > MAX_WORKER_PROFILE_ENVIRONMENT {
                return Err(invalid_profile());
            }
            let environment = profile
                .environment_allowlist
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
                .collect::<Result<Vec<_>>>()?;
            let guest_arguments = profile.guest_arguments;
            let guest_environment_names = profile.guest_environment_names;
            let guest_program = profile.guest_program;
            config.insert(
                name.clone(),
                profile.program,
                profile.arguments.into_iter().map(OsString::from).collect(),
                environment,
            )?;
            if let Some(guest_program) = guest_program {
                config.insert_guest(
                    name,
                    guest_program,
                    guest_arguments,
                    guest_environment_names,
                )?;
            } else if !guest_arguments.is_empty() || !guest_environment_names.is_empty() {
                return Err(invalid_profile());
            }
        }
        Ok(config)
    }

    pub fn ensure_local_task_profile(
        &mut self,
        cli: AgentCli,
    ) -> std::result::Result<(), MicroVmRefusal> {
        if let Some(paths) = self.search_paths.clone() {
            return self.ensure_local_task_profile_in_paths(cli, paths);
        }
        let Some(paths) = std::env::var_os(PATH_ENVIRONMENT) else {
            return self.ensure_local_task_profile_with_executable(cli, None);
        };
        self.ensure_local_task_profile_in_paths(cli, std::env::split_paths(&paths))
    }

    pub fn with_search_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.search_paths = Some(paths);
        self
    }

    pub fn ensure_local_task_profile_in_paths(
        &mut self,
        cli: AgentCli,
        paths: impl IntoIterator<Item = PathBuf>,
    ) -> std::result::Result<(), MicroVmRefusal> {
        let program = match cli {
            AgentCli::Codex => GUEST_PROGRAM_CODEX,
            AgentCli::ClaudeCode => GUEST_PROGRAM_CLAUDE,
        };
        let mut executable = None;
        for directory in paths.into_iter().filter(|directory| directory.is_absolute()) {
            let candidate = directory.join(program);
            match std::fs::metadata(&candidate) {
                Ok(metadata)
                    if metadata.is_file()
                        && metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK != 0 =>
                {
                    executable = Some(candidate);
                    break;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(MicroVmRefusal::LaunchExecutableUnreadable(error.kind().into()));
                }
            }
        }
        self.ensure_local_task_profile_with_executable(cli, executable)
    }

    pub fn resolve_local_task(&self, cli: AgentCli) -> Result<WorkerProcessLaunch> {
        if self.invalid {
            return Err(local_task_error(MicroVmRefusal::MissingLaunchProfile));
        }
        if self.profiles.contains_key(LOCAL_TASK_PROFILE) {
            return self.resolve(LOCAL_TASK_PROFILE);
        }
        let mut derived = Self::default();
        derived.search_paths = self.search_paths.clone();
        derived.ensure_local_task_profile(cli).map_err(local_task_error)?;
        derived.resolve(LOCAL_TASK_PROFILE)
    }

    pub fn resolve_guest_local_task(&self, cli: AgentCli) -> Result<GuestLaunchProfile> {
        if self.guest_profiles.contains_key(LOCAL_TASK_PROFILE) {
            return self.resolve_guest(LOCAL_TASK_PROFILE);
        }
        self.resolve_local_task(cli)?;
        let program = match cli {
            AgentCli::Codex => GUEST_PROGRAM_CODEX,
            AgentCli::ClaudeCode => GUEST_PROGRAM_CLAUDE,
        };
        Ok(GuestLaunchProfile {
            program: program.to_owned(),
            arguments: Vec::new(),
            environment_names: Vec::new(),
        })
    }

    pub fn ensure_local_task_profile_with_executable(
        &mut self,
        cli: AgentCli,
        executable: Option<PathBuf>,
    ) -> std::result::Result<(), MicroVmRefusal> {
        if self.invalid {
            return Err(MicroVmRefusal::MissingLaunchProfile);
        }
        let program = match cli {
            AgentCli::Codex => GUEST_PROGRAM_CODEX,
            AgentCli::ClaudeCode => GUEST_PROGRAM_CLAUDE,
        };
        if !self.profiles.contains_key(LOCAL_TASK_PROFILE) {
            let executable = executable.ok_or(MicroVmRefusal::MissingLaunchProfile)?;
            self.insert(LOCAL_TASK_PROFILE.to_owned(), executable, Vec::new(), Vec::new())
                .map_err(|error| match error {
                    Error::MicroVmRefused { reason, .. } => reason,
                    _ => MicroVmRefusal::MissingLaunchProfile,
                })?;
        }
        if !self.guest_profiles.contains_key(LOCAL_TASK_PROFILE) {
            self.insert_guest(
                LOCAL_TASK_PROFILE.to_owned(),
                program.to_owned(),
                Vec::new(),
                Vec::new(),
            )
            .map_err(|_| MicroVmRefusal::MissingLaunchProfile)?;
        }
        Ok(())
    }

    pub fn register_local_task_ref(&mut self, task_ref: String) -> Result<()> {
        let prefix = task_ref.split('-').next().ok_or_else(invalid_profile)?;
        if task_ref.is_empty()
            || !task_ref.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || THIRD_PARTY_TASK_PREFIXES
                .iter()
                .any(|reserved| prefix.eq_ignore_ascii_case(reserved))
            || !self.local_task_refs.insert(task_ref)
        {
            return Err(invalid_profile());
        }
        Ok(())
    }

    pub fn proves_local_task_ref(&self, task_ref: &str) -> bool {
        !self.invalid && self.local_task_refs.contains(task_ref)
    }

    pub fn insert(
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
        let metadata = match std::fs::metadata(&program) {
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
        let profile = WorkerProcessProfile::new(program, arguments, environment)
            .map_err(|_| invalid_profile())?;
        self.profiles.insert(name, Arc::new(profile));
        Ok(())
    }

    pub fn resolve(&self, name: &str) -> Result<WorkerProcessLaunch> {
        if self.invalid {
            return Err(invalid_profile());
        }
        let profile = self.profiles.get(name).ok_or_else(invalid_profile)?;
        Ok(WorkerProcessLaunch {
            profile: Arc::clone(profile),
            input: None,
            limits: WorkerProcessLimits {
                max_runtime: WORKER_RUNTIME,
                termination_grace: WORKER_STOP_WINDOW,
                drain_deadline: WORKER_STOP_WINDOW,
                output_updates: WORKER_OUTPUT_UPDATES,
            },
        })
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
        if self.invalid || !self.profiles.contains_key(name) {
            return Err(invalid_profile());
        }
        self.guest_profiles.get(name).cloned().ok_or_else(invalid_profile)
    }

    pub fn timing(&self) -> WorkerTiming {
        WorkerTiming { ttl: WORKER_TTL, heartbeat_interval: WORKER_HEARTBEAT }
    }
}

fn invalid_profile() -> Error {
    Error::AgentRun { reason: AgentRunError::InvalidRequest }
}

fn local_task_error(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason }
}

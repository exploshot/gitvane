pub use agents::{GuestLaunchProfile, GuestRunLaunch};
use agents::{
    MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROFILE_ENVIRONMENT, MAX_WORKER_PROFILE_VALUE_BYTES,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
};
#[cfg(feature = "test-support")]
use serde::Deserialize;
use shared_errors::{
    AgentRunError, AgentRunRequestField, Error, MicroVmRefusal, MicroVmStage, Result,
};
use shared_types::AgentCli;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

#[cfg(feature = "test-support")]
const CONFIG_ENVIRONMENT: &str = "GITVANE_AGENT_RUNNER_PROFILES";
const PATH_ENVIRONMENT: &str = "PATH";
const LOGIN_SHELL_ENVIRONMENT: &str = "SHELL";
const HOME_ENVIRONMENT: &str = "HOME";
const LOGIN_SHELL_FLAG: &str = "-l";
const LOGIN_SHELL_COMMAND_FLAG: &str = "-c";
const LOGIN_SHELL_PATH_COMMAND: &str = "printf '\\0%s\\0' \"$PATH\"";
const LOGIN_SHELL_PATH_TIMEOUT: Duration = Duration::from_secs(2);
const LOGIN_SHELL_PATH_MAX_BYTES: usize = 16_384;
const WELL_KNOWN_CLI_DIRECTORIES: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
const HOME_CLI_DIRECTORIES: [&str; 5] =
    [".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin", ".volta/bin"];
const GUEST_PROGRAM_CODEX: &str = "codex";
const GUEST_PROGRAM_CLAUDE: &str = "claude";
const CODEX_LOCAL_TASK_ARGUMENTS: [&str; 2] = ["exec", "-"];
const CLAUDE_LOCAL_TASK_ARGUMENTS: [&str; 1] = ["-p"];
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
static LOGIN_SHELL_PATH: OnceLock<Vec<PathBuf>> = OnceLock::new();

#[derive(Clone, Default)]
pub struct RunLaunchConfig {
    profiles: BTreeMap<String, Arc<WorkerProcessProfile>>,
    guest_profiles: BTreeMap<String, GuestLaunchProfile>,
    local_task_refs: BTreeSet<String>,
    invalid: bool,
    default_local_task: bool,
}

#[cfg(feature = "test-support")]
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

impl RunLaunchConfig {
    pub fn from_store_and_host_environment(store: &store::SqlStore) -> Result<Self> {
        let mut config = Self::from_host_environment();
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

    pub fn from_host_environment() -> Self {
        match Self::parse_host_environment() {
            Ok(config) => config,
            Err(_) => {
                eprintln!("{INVALID_HOST_CONFIGURATION}");
                Self {
                    profiles: BTreeMap::new(),
                    guest_profiles: BTreeMap::new(),
                    local_task_refs: BTreeSet::new(),
                    invalid: true,
                    default_local_task: false,
                }
            }
        }
    }

    fn parse_host_environment() -> Result<Self> {
        let mut config = Self { default_local_task: true, ..Self::default() };
        if let Some(raw) = std::env::var_os(LOCAL_TASK_REFS_ENVIRONMENT) {
            let raw = raw.into_string().map_err(|_| invalid_profile())?;
            let refs: BTreeSet<String> =
                serde_json::from_str(&raw).map_err(|_| invalid_profile())?;
            for task_ref in refs {
                config.register_local_task_ref(task_ref)?;
            }
        }
        #[cfg(feature = "test-support")]
        if let Some(raw) = std::env::var_os(CONFIG_ENVIRONMENT) {
            let raw = raw.into_string().map_err(|_| invalid_profile())?;
            let entries: BTreeMap<String, HostProfile> =
                serde_json::from_str(&raw).map_err(|_| invalid_profile())?;
            for (name, profile) in entries {
                let environment = environment_from_allowlist(profile.environment_allowlist)?;
                let guest_arguments = profile.guest_arguments;
                let guest_environment_names = profile.guest_environment_names;
                let guest_program = profile.guest_program;
                config.insert_profile(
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
        }
        Ok(config)
    }

    pub fn resolve_explicit_local_task(&self) -> Result<WorkerProcessLaunch> {
        self.resolve_explicit_local_task_for(AgentCli::Codex)
    }

    pub fn resolve_configured_local_task(&self) -> Result<WorkerProcessLaunch> {
        if self.invalid {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        if !self.profiles.contains_key(LOCAL_TASK_PROFILE) {
            return Err(local_task_error(MicroVmRefusal::MissingLaunchProfile));
        }
        self.resolve(LOCAL_TASK_PROFILE).map_err(|error| match error {
            Error::AgentRun { reason: AgentRunError::InvalidRequest } => {
                local_task_error(MicroVmRefusal::MissingLaunchProfile)
            }
            error => error,
        })
    }

    pub fn resolve_explicit_local_task_for(&self, cli: AgentCli) -> Result<WorkerProcessLaunch> {
        if self.invalid {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        if self.profiles.contains_key(LOCAL_TASK_PROFILE) {
            return self.resolve_configured_local_task();
        }
        if !self.default_local_task {
            return Err(local_task_error(MicroVmRefusal::MissingLaunchProfile));
        }
        let program = guest_program(cli);
        let executable = cli_search_paths_without_shell()
            .into_iter()
            .map(|directory| directory.join(program))
            .find(|candidate| executable_file(candidate));
        let executable = match executable {
            Some(executable) => executable,
            None => cli_search_paths()?
                .into_iter()
                .map(|directory| directory.join(program))
                .find(|candidate| executable_file(candidate))
                .ok_or_else(|| local_task_error(MicroVmRefusal::MissingLaunchProfile))?,
        };
        let arguments = match cli {
            AgentCli::Codex => CODEX_LOCAL_TASK_ARGUMENTS.as_slice(),
            AgentCli::ClaudeCode => CLAUDE_LOCAL_TASK_ARGUMENTS.as_slice(),
        };
        let environment = [PATH_ENVIRONMENT, HOME_ENVIRONMENT]
            .into_iter()
            .filter_map(|name| std::env::var_os(name).map(|value| (OsString::from(name), value)))
            .collect();
        let profile = WorkerProcessProfile::new(
            executable,
            arguments.iter().map(OsString::from).collect(),
            environment,
        )
        .map_err(|_| local_task_error(MicroVmRefusal::InvalidGuestProtocol))?;
        Ok(WorkerProcessLaunch { profile: Arc::new(profile), input: None, limits: worker_limits() })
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
            (
                GuestLaunchProfile {
                    program: program.to_owned(),
                    arguments: Vec::new(),
                    environment_names: Vec::new(),
                },
                Vec::new(),
            )
        };
        if profile.program != program {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(GuestRunLaunch { profile, environment, limits: worker_limits() })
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
            return Err(Error::AgentRun {
                reason: AgentRunError::InvalidRequestField {
                    field: AgentRunRequestField::LocalTaskRef,
                },
            });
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

    pub fn resolve(&self, name: &str) -> Result<WorkerProcessLaunch> {
        if self.invalid {
            return Err(local_task_error(MicroVmRefusal::InvalidGuestProtocol));
        }
        let profile = self.profiles.get(name).ok_or_else(invalid_profile)?;
        validate_host_executable(profile.executable())?;
        Ok(WorkerProcessLaunch {
            profile: Arc::clone(profile),
            input: None,
            limits: worker_limits(),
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

fn executable_file(path: &Path) -> bool {
    path.is_absolute()
        && std::fs::metadata(path).is_ok_and(|metadata| {
            metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK != 0
        })
}

fn path_directories(path: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|directory| directory.is_absolute())
        .collect()
}

fn login_shell_directories()
-> std::result::Result<Vec<PathBuf>, shared_errors::GuestImageProbeFailure> {
    let Some(shell) = std::env::var_os(LOGIN_SHELL_ENVIRONMENT).map(PathBuf::from) else {
        return Ok(Vec::new());
    };
    let directory = std::env::current_dir().map_err(|error| error.kind())?;
    login_shell_directories_in(shell, directory, std::env::vars_os().collect())
}

pub fn login_shell_directories_in(
    shell: PathBuf,
    directory: PathBuf,
    environment: Vec<(OsString, OsString)>,
) -> std::result::Result<Vec<PathBuf>, shared_errors::GuestImageProbeFailure> {
    if !executable_file(&shell) {
        return Err(shared_errors::GuestImageProbeFailure::InvalidInput);
    }
    let output = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.kind())?;
        runtime.block_on(async move {
            tokio::time::timeout(LOGIN_SHELL_PATH_TIMEOUT, async move {
                let process = agents::start_bounded_host_process_stdout(
                    &shell,
                    &[LOGIN_SHELL_FLAG, LOGIN_SHELL_COMMAND_FLAG, LOGIN_SHELL_PATH_COMMAND],
                    &directory,
                    environment,
                )
                .map_err(|_| std::io::ErrorKind::Other)?;
                let mut child = process.child;
                let mut output = process.output;
                let mut captured = Vec::new();
                let mut status = None;
                let mut output_open = true;
                while status.is_none() || output_open {
                    tokio::select! {
                        exit = child.wait(), if status.is_none() => status = Some(exit.map_err(|error| error.kind())?),
                        chunk = output.recv(), if output_open => match chunk {
                            Some(Ok(bytes)) if bytes.len() <= LOGIN_SHELL_PATH_MAX_BYTES - captured.len() => captured.extend(bytes),
                            Some(Ok(_)) => return Err(std::io::ErrorKind::InvalidData),
                            Some(Err(_)) => return Err(std::io::ErrorKind::Other),
                            None => output_open = false,
                        },
                    }
                }
                if !status.is_some_and(|exit| exit.success()) {
                    return Err(std::io::ErrorKind::Other);
                }
                Ok(captured)
            })
            .await
            .map_err(|_| std::io::ErrorKind::TimedOut)?
        })
    })
    .join()
    .map_err(|_| std::io::ErrorKind::Other)??;
    let end = output.iter().rposition(|byte| *byte == 0).ok_or(std::io::ErrorKind::InvalidData)?;
    let start =
        output[..end].iter().rposition(|byte| *byte == 0).ok_or(std::io::ErrorKind::InvalidData)?;
    Ok(path_directories(Some(std::ffi::OsStr::from_bytes(&output[start + 1..end]))))
}

pub fn cli_search_paths_in(
    process_path: Option<&std::ffi::OsStr>,
    shell: &[PathBuf],
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = path_directories(process_path);
    directories.extend_from_slice(shell);
    directories.extend(WELL_KNOWN_CLI_DIRECTORIES.map(PathBuf::from));
    if let Some(home) = home.filter(|path| path.is_absolute()) {
        directories.extend(HOME_CLI_DIRECTORIES.map(|directory| home.join(directory)));
    }
    directories
}

pub fn cli_search_paths() -> Result<Vec<PathBuf>> {
    let shell = match LOGIN_SHELL_PATH.get() {
        Some(shell) => shell,
        None => {
            let discovered = login_shell_directories().map_err(|failure| {
                local_task_error(MicroVmRefusal::LaunchPathDiscoveryFailed(failure))
            })?;
            LOGIN_SHELL_PATH.get_or_init(|| discovered)
        }
    };
    let home = std::env::var_os(HOME_ENVIRONMENT).map(PathBuf::from);
    Ok(cli_search_paths_in(std::env::var_os(PATH_ENVIRONMENT).as_deref(), shell, home.as_deref()))
}

pub fn cli_search_paths_without_shell() -> Vec<PathBuf> {
    let home = std::env::var_os(HOME_ENVIRONMENT).map(PathBuf::from);
    cli_search_paths_in(std::env::var_os(PATH_ENVIRONMENT).as_deref(), &[], home.as_deref())
}

fn guest_program(cli: AgentCli) -> &'static str {
    match cli {
        AgentCli::Codex => GUEST_PROGRAM_CODEX,
        AgentCli::ClaudeCode => GUEST_PROGRAM_CLAUDE,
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
    Error::AgentRun { reason: AgentRunError::InvalidRequest }
}

fn local_task_error(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Preflight, reason }
}

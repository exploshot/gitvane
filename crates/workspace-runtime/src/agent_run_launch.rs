use agents::{
    MAX_WORKER_PROFILE_ENVIRONMENT, MAX_WORKER_PROFILE_VALUE_BYTES, MIN_WORKER_OUTPUT_UPDATES,
    WorkerProcessLaunch, WorkerProcessLimits, WorkerProcessProfile, WorkerTiming,
};
use serde::Deserialize;
use shared_errors::{AgentRunError, Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const CONFIG_ENVIRONMENT: &str = "GITVANE_AGENT_RUNNER_PROFILES";
const LOCAL_TASK_REFS_ENVIRONMENT: &str = "GITVANE_AGENT_LOCAL_TASK_REFS";
const INVALID_HOST_CONFIGURATION: &str = "agent run launch configuration is invalid";
pub const LOCAL_TASK_PROFILE: &str = "local-task";
const WORKER_TTL: Duration = Duration::from_secs(3600);
const WORKER_HEARTBEAT: Duration = Duration::from_secs(1);
const WORKER_RUNTIME: Duration = Duration::from_secs(3600);
const WORKER_STOP_WINDOW: Duration = Duration::from_secs(5);
const WORKER_OUTPUT_UPDATES: usize = MIN_WORKER_OUTPUT_UPDATES;
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
const THIRD_PARTY_TASK_PREFIXES: &[&str] =
    &["provider", "pr", "review", "github", "gitlab", "thirdparty"];

#[derive(Clone, Default)]
pub struct RunLaunchConfig {
    profiles: BTreeMap<String, Arc<WorkerProcessProfile>>,
    local_task_refs: BTreeSet<String>,
    invalid: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostProfile {
    program: PathBuf,
    arguments: Vec<String>,
    environment_allowlist: Vec<String>,
}

impl RunLaunchConfig {
    pub fn from_host_environment() -> Self {
        match Self::parse_host_environment() {
            Ok(config) => config,
            Err(_) => {
                eprintln!("{INVALID_HOST_CONFIGURATION}");
                Self { profiles: BTreeMap::new(), local_task_refs: BTreeSet::new(), invalid: true }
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
            config.insert(
                name,
                profile.program,
                profile.arguments.into_iter().map(OsString::from).collect(),
                environment,
            )?;
        }
        Ok(config)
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
        let executable = File::open(program).map_err(|_| invalid_profile())?;
        let metadata = executable.metadata().map_err(|_| invalid_profile())?;
        if !metadata.is_file() || metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK == 0 {
            return Err(invalid_profile());
        }
        let profile = WorkerProcessProfile::new_pinned(executable, arguments, environment)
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

    pub fn timing(&self) -> WorkerTiming {
        WorkerTiming { ttl: WORKER_TTL, heartbeat_interval: WORKER_HEARTBEAT }
    }
}

fn invalid_profile() -> Error {
    Error::AgentRun { reason: AgentRunError::InvalidRequest }
}

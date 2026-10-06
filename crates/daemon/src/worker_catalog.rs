use crate::config;
use crate::owned_runtime::{self, Result};
use agents::{
    MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROCESS_RUNTIME, WorkerProcessLimits,
    WorkerProcessProfile,
};
use daemon_binding::WorkerHost;
use serde::Deserialize;
use shared_errors::DaemonBootstrapError as Error;
use shared_types::remote_workers::{
    WorkerProfile, WorkerProfileId, WorkerProfileLabel, WorkerProfileList,
};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

const HOME_VARIABLE: &str = "HOME";
const CATALOG_DIRECTORY: [&str; 2] = [".config", "gitvane"];
const CATALOG_NAME: &str = "worker-profiles.json";
const CATALOG_LIMIT: u64 = 64 * 1024;
const CATALOG_VERSION: u16 = 2;
const CATALOG_OPERATION: &str = "worker_catalog";
const MALFORMED: &str = "worker profile catalog is malformed";
const SHELL_COMMAND: &str = "sh";
const GIT_COMMAND: &str = "git";
const NODE_COMMAND: &str = "node";
const PYTHON_COMMAND: &str = "python3";
const CLAUDE_COMMAND: &str = "claude";
const CODEX_COMMAND: &str = "codex";
const GUEST_SHELL: &str = "/bin/sh";
const GUEST_GIT: &str = "/bin/git";
const GUEST_NODE: &str = "/bin/node";
const GUEST_PYTHON: &str = "/bin/python3";
const GUEST_CLAUDE: &str = "/bin/claude";
const GUEST_CODEX: &str = "/bin/codex";
const LEASE_TTL: Duration = Duration::from_secs(60);
const HEARTBEAT: Duration = Duration::from_secs(10);
const LIMITS: WorkerProcessLimits = WorkerProcessLimits {
    max_runtime: MAX_WORKER_PROCESS_RUNTIME,
    termination_grace: Duration::from_secs(5),
    drain_deadline: Duration::from_secs(30),
    output_updates: MAX_WORKER_OUTPUT_UPDATES,
};

pub type Profiles = Vec<(WorkerProfile, WorkerProcessProfile)>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u16,
    profiles: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    label: String,
    command: String,
    arguments: Vec<String>,
    environment: Vec<Variable>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Variable {
    name: String,
    value: String,
}

pub fn host() -> Result<WorkerHost> {
    let profiles = load(std::env::var_os(HOME_VARIABLE))?;
    WorkerHost::new(profiles, LIMITS, LEASE_TTL, HEARTBEAT).map_err(refused)
}

fn load(home: Option<OsString>) -> Result<Profiles> {
    let Some(home) = home else {
        return Ok(Vec::new());
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        return Err(Error::InvalidPath);
    }
    let path = catalog_directory(&home);
    if !owned_runtime::optional_config_present(&path, CATALOG_NAME, CATALOG_OPERATION)? {
        return Ok(Vec::new());
    }
    let directory = owned_runtime::private_parent(&path)?;
    let mut file = config::private_file(&directory, CATALOG_NAME).map_err(refused)?;
    let bytes = config::read_bounded(&mut file, CATALOG_LIMIT).map_err(refused)?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Profiles> {
    let catalog: Catalog = serde_json::from_slice(bytes).map_err(|_| malformed())?;
    if catalog.version != CATALOG_VERSION {
        return Err(malformed());
    }
    let mut profiles = Vec::with_capacity(catalog.profiles.len());
    for entry in catalog.profiles {
        profiles.push(profile(entry)?);
    }
    let listed = profiles.iter().map(|(profile, _)| profile.clone()).collect::<Vec<_>>();
    WorkerProfileList::try_from(listed).map_err(refused)?;
    Ok(profiles)
}

fn profile(entry: Entry) -> Result<(WorkerProfile, WorkerProcessProfile)> {
    let executable = guest_command(&entry.command)?;
    agents::microvm::task_protocol::supported_executable(executable.as_path()).map_err(refused)?;
    let mut names = BTreeSet::new();
    let mut environment = Vec::with_capacity(entry.environment.len());
    for variable in entry.environment {
        if !names.insert(variable.name.clone()) {
            return Err(malformed());
        }
        environment.push((OsString::from(variable.name), OsString::from(variable.value)));
    }
    let arguments = entry.arguments.into_iter().map(OsString::from).collect();
    let process =
        WorkerProcessProfile::new(executable, arguments, environment).map_err(|_| malformed())?;
    let profile = WorkerProfile {
        profile_id: WorkerProfileId::try_from(entry.id).map_err(refused)?,
        label: WorkerProfileLabel::try_from(entry.label).map_err(refused)?,
    };
    Ok((profile, process))
}

fn guest_command(command: &str) -> Result<PathBuf> {
    let executable = match command {
        SHELL_COMMAND => GUEST_SHELL,
        GIT_COMMAND => GUEST_GIT,
        NODE_COMMAND => GUEST_NODE,
        PYTHON_COMMAND => GUEST_PYTHON,
        CLAUDE_COMMAND => GUEST_CLAUDE,
        CODEX_COMMAND => GUEST_CODEX,
        _ => {
            return Err(refused(shared_errors::Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::Preflight,
                reason: shared_errors::MicroVmRefusal::InvalidGuestProtocol,
            }));
        }
    };
    Ok(PathBuf::from(executable))
}

fn refused(source: shared_errors::Error) -> Error {
    owned_runtime::io(CATALOG_OPERATION, std::io::Error::other(source))
}
fn malformed() -> Error {
    refused(shared_errors::Error::Validation { reason: MALFORMED.to_owned() })
}
fn catalog_directory(home: &Path) -> PathBuf {
    CATALOG_DIRECTORY.iter().fold(home.to_path_buf(), |path, part| path.join(part))
}

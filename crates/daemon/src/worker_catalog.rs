use crate::config;
use crate::owned_runtime::{self, Result};
use agents::{
    MAX_WORKER_OUTPUT_UPDATES, MAX_WORKER_PROCESS_RUNTIME, WorkerProcessLimits,
    WorkerProcessProfile,
};
use daemon_binding::WorkerHost;
use serde::Deserialize;
use shared_errors::DaemonBootstrapError as Error;
use shared_errors::{MicroVmRefusal, MicroVmStage};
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
const CATALOG_VERSION: u16 = 1;
const CATALOG_OPERATION: &str = "worker_catalog";
const MALFORMED: &str = "worker profile catalog is malformed";
const GUEST_COMMANDS: [&str; 7] =
    ["/bin/cat", "/bin/claude", "/bin/codex", "/bin/git", "/bin/node", "/bin/python3", "/bin/sh"];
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
    executable: PathBuf,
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
    if !GUEST_COMMANDS.iter().any(|command| Path::new(*command) == entry.executable.as_path()) {
        return Err(refused(shared_errors::Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::UnsupportedGuestCommand,
        }));
    }
    let mut names = BTreeSet::new();
    let mut environment = Vec::with_capacity(entry.environment.len());
    for variable in entry.environment {
        if !names.insert(variable.name.clone()) {
            return Err(malformed());
        }
        environment.push((OsString::from(variable.name), OsString::from(variable.value)));
    }
    let arguments = entry.arguments.into_iter().map(OsString::from).collect();
    let process = WorkerProcessProfile::new(entry.executable, arguments, environment)
        .map_err(|_| malformed())?;
    let profile = WorkerProfile {
        profile_id: WorkerProfileId::try_from(entry.id).map_err(refused)?,
        label: WorkerProfileLabel::try_from(entry.label).map_err(refused)?,
    };
    Ok((profile, process))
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

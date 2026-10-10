use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::{Component, Path};

use git_engine::{RevisionBlobSource, RevisionTreeListingTruncation};
use serde::{Deserialize, Serialize};
use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, Result};

pub const AGENT_CONFIG_PATH: &str = ".gitvane/agent.yaml";
pub const AGENT_CONFIG_BYTES: usize = 64 * 1024;
pub const AGENT_SCHEMA_VERSION: u16 = 1;
const MAX_YAML_DEPTH: usize = 16;
const MAX_YAML_EVENTS: usize = 2048;
const MAX_YAML_NODES: usize = 1024;
const MAX_SETUP_COMMANDS: usize = 32;
const MAX_COMMAND_ARGUMENTS: usize = 64;
const MAX_COMMAND_VALUE_BYTES: usize = 4096;
const MAX_LAYERS: usize = 32;
const MAX_HOSTS_PER_PHASE: usize = 64;
const SHA256_PREFIX: &str = "sha256:";
const SHA256_HEX_BYTES: usize = 64;
const MAX_LOCKFILE_PATH_BYTES: usize = 4096;
const MAX_DNS_LABEL_BYTES: usize = 63;
const SNAPSHOT_KEY_DOMAIN: &[u8] = b"gitvane-agent-environment-v1\0";
const LOCKFILE_NAMES: [&str; 16] = [
    "Cargo.lock",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "poetry.lock",
    "uv.lock",
    "Pipfile.lock",
    "go.sum",
    "Gemfile.lock",
    "composer.lock",
    "pubspec.lock",
    "mix.lock",
    "gradle.lockfile",
    "flake.lock",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentEnvironmentConfig {
    pub schema_version: u16,
    #[serde(default)]
    pub setup: Vec<AgentSetupCommand>,
    #[serde(default)]
    pub toolchain_layers: Vec<String>,
    #[serde(default)]
    pub network: AgentNetworkPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSetupCommand {
    pub executable: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentNetworkPolicy {
    #[serde(default)]
    pub setup: Vec<String>,
    #[serde(default)]
    pub agent: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentEnvironmentPlan {
    pub config: AgentEnvironmentConfig,
    pub snapshot_key: String,
    pub lockfiles: BTreeMap<String, String>,
}

fn invalid() -> Error {
    Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid }
}

fn version() -> Error {
    Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationVersion }
}

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable }
}

pub fn parse_agent_environment(yaml: &str) -> Result<AgentEnvironmentConfig> {
    if yaml.len() > AGENT_CONFIG_BYTES || yaml.contains(char::REPLACEMENT_CHARACTER) {
        return Err(invalid());
    }
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_anchors: 0,
            max_aliases: 0,
            max_depth: MAX_YAML_DEPTH,
            max_events: MAX_YAML_EVENTS,
            max_nodes: MAX_YAML_NODES,
            max_total_scalar_bytes: AGENT_CONFIG_BYTES,
            max_total_comment_bytes: AGENT_CONFIG_BYTES,
            max_reader_input_bytes: Some(AGENT_CONFIG_BYTES),
            max_documents: 1,
        },
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        strict_booleans: true,
        no_schema: true,
        reject_unsupported_tags: true,
    };
    let config: AgentEnvironmentConfig =
        serde_saphyr::from_str_with_options(yaml, options).map_err(|_| invalid())?;
    config.validate()?;
    Ok(config)
}

impl AgentEnvironmentConfig {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != AGENT_SCHEMA_VERSION {
            return Err(version());
        }
        if self.setup.len() > MAX_SETUP_COMMANDS || self.toolchain_layers.len() > MAX_LAYERS {
            return Err(invalid());
        }
        for command in &self.setup {
            if !valid_executable(&command.executable)
                || command.args.len() > MAX_COMMAND_ARGUMENTS
                || command.args.iter().any(|argument| {
                    argument.len() > MAX_COMMAND_VALUE_BYTES
                        || argument.chars().any(char::is_control)
                })
            {
                return Err(invalid());
            }
        }
        let mut layers = BTreeSet::new();
        for layer in &self.toolchain_layers {
            let Some(digest) = layer.strip_prefix(SHA256_PREFIX) else {
                return Err(invalid());
            };
            if digest.len() != SHA256_HEX_BYTES
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                || !layers.insert(layer)
            {
                return Err(invalid());
            }
        }
        for phase in [&self.network.setup, &self.network.agent] {
            if phase.len() > MAX_HOSTS_PER_PHASE {
                return Err(invalid());
            }
            let mut hosts = BTreeSet::new();
            for host in phase {
                if !valid_host(host) || !hosts.insert(host) {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}

fn valid_executable(executable: &str) -> bool {
    if executable.is_empty()
        || executable.len() > MAX_COMMAND_VALUE_BYTES
        || executable.chars().any(char::is_control)
    {
        return false;
    }
    if executable.contains('/') {
        return Path::new(executable).is_absolute()
            && Path::new(executable)
                .components()
                .all(|component| matches!(component, Component::RootDir | Component::Normal(_)))
            && Path::new(executable).file_name().is_some();
    }
    executable
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && executable != "."
        && executable != ".."
}

fn valid_host(host: &str) -> bool {
    if host.is_empty()
        || host.len() > shared_types::microvm::MAX_EGRESS_HOST_BYTES
        || host.parse::<IpAddr>().is_ok()
        || !host.contains('.')
    {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= MAX_DNS_LABEL_BYTES
            && label
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && label
                .bytes()
                .last()
                .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

pub fn snapshot_key(
    repository_id: &str,
    config: &AgentEnvironmentConfig,
    lockfiles: &BTreeMap<String, String>,
) -> Result<String> {
    config.validate()?;
    shared_types::agent_runtime::validate_repository_id(repository_id)?;
    let encoded = serde_json::to_vec(config).map_err(|_| invalid())?;
    let mut digest = Sha256::new();
    digest.update(SNAPSHOT_KEY_DOMAIN);
    digest.update((repository_id.len() as u64).to_be_bytes());
    digest.update(repository_id.as_bytes());
    digest.update((encoded.len() as u64).to_be_bytes());
    digest.update(encoded);
    for (path, hash) in lockfiles {
        if path.is_empty()
            || path.len() > MAX_LOCKFILE_PATH_BYTES
            || hash.len() != SHA256_HEX_BYTES
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(invalid());
        }
        digest.update((path.len() as u64).to_be_bytes());
        digest.update(path.as_bytes());
        digest.update(hash.as_bytes());
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub fn agent_environment_at_revision(
    repository_path: &str,
    revision: &str,
    repository_id: &str,
) -> Result<Option<AgentEnvironmentPlan>> {
    let source = RevisionBlobSource::open(repository_path).map_err(|_| unavailable())?;
    let reader = source.revision(revision).map_err(|_| unavailable())?;
    let yaml = reader.read_blob_text(AGENT_CONFIG_PATH).map_err(|_| invalid())?;
    let Some(yaml) = yaml else {
        if reader.path_entry_exists(AGENT_CONFIG_PATH).map_err(|_| invalid())? {
            return Err(invalid());
        }
        return Ok(None);
    };
    let config = parse_agent_environment(&yaml)?;
    let names = LOCKFILE_NAMES.iter().map(|name| (*name).to_owned()).collect();
    let listing = reader.list_blob_paths_by_name(&names).map_err(|_| invalid())?;
    if listing.truncation != RevisionTreeListingTruncation::Complete {
        return Err(invalid());
    }
    let mut lockfiles = BTreeMap::new();
    for path in listing.paths {
        let digest = reader.agent_lockfile_sha256(&path).map_err(|_| invalid())?;
        lockfiles.insert(path, digest);
    }
    let snapshot_key = snapshot_key(repository_id, &config, &lockfiles)?;
    Ok(Some(AgentEnvironmentPlan { config, snapshot_key, lockfiles }))
}

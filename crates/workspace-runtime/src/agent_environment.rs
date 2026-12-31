use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};
use std::sync::Arc;

use git_engine::{RevisionBlobSource, RevisionTreeListingTruncation};
use glob::{MatchOptions, Pattern};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::microvm::valid_egress_host_pattern;

use crate::bounded_yaml::{YamlLimits, bounded_options};

pub const AGENT_CONFIG_PATH: &str = ".gitvane/agent.yaml";
pub const AGENT_CONFIG_BYTES: usize = 64 * 1024;
pub const AGENT_SCHEMA_VERSION: u16 = 2;
const MAX_SETUP_COMMANDS: usize = 32;
const MAX_DECLARED_INPUTS: usize = 64;
const MAX_MATCHED_INPUTS: usize = 4096;
const MAX_COMMAND_ARGUMENTS: usize = 64;
const MAX_COMMAND_VALUE_BYTES: usize = 4096;
const MAX_LAYERS: usize = 32;
const MAX_AGENT_HOSTS: usize = 64;
pub const MAX_SETUP_HOSTS: usize = 64;
pub const RUNTIME_CLI_LAYERS: [&str; 2] =
    [crate::guest_layers::CODEX_LAYER_NAME, crate::guest_layers::CLAUDE_CODE_LAYER_NAME];
const FORBIDDEN_SETUP_EXECUTABLES: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "env"];
const SHA256_PREFIX: &str = "sha256:";
const SHA256_HEX_BYTES: usize = 64;
const MAX_SETUP_INPUT_PATH_BYTES: usize = 4096;
const SNAPSHOT_KEY_DOMAIN: &[u8] = b"gitvane-agent-environment-v6\0";
const AGENT_HOST_APPROVAL_DOMAIN: &[u8] = b"gitvane-agent-host-approval-v2\0";
const SETUP_APPROVAL_DOMAIN: &[u8] = b"gitvane-agent-setup-approval-v1\0";
const STAGED_DIRECTORY_MODE: u32 = 0o755;
const STAGED_FILE_MODE: u32 = 0o644;
const SETUP_INPUT_NAMES: &[&str] = &[
    "Cargo.lock",
    "Cargo.toml",
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    ".yarnrc.yml",
    ".npmrc",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "requirements.txt",
    "pyproject.toml",
    "poetry.lock",
    "uv.lock",
    "Pipfile",
    "Pipfile.lock",
    "go.mod",
    "go.sum",
    "Gemfile",
    "Gemfile.lock",
    "composer.json",
    "composer.lock",
    "pubspec.yaml",
    "pubspec.lock",
    "mix.exs",
    "mix.lock",
    "build.gradle",
    "build.gradle.kts",
    "gradle.lockfile",
    "flake.nix",
    "flake.lock",
    ".tool-versions",
    "rust-toolchain",
    "rust-toolchain.toml",
    ".python-version",
    ".nvmrc",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentEnvironmentConfig {
    pub schema_version: u16,
    #[serde(default)]
    pub setup: AgentSetupConfig,
    #[serde(default)]
    pub inputs: Vec<String>,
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
pub struct AgentSetupConfig {
    #[serde(default)]
    pub commands: Vec<AgentSetupCommand>,
    #[serde(default)]
    pub network: AgentSetupNetwork,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSetupNetwork {
    #[serde(default)]
    pub allow: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentNetworkPolicy {
    #[serde(default)]
    pub agent: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentEnvironmentPlan {
    pub config: AgentEnvironmentConfig,
    pub snapshot_key: String,
    pub setup_inputs: BTreeMap<String, String>,
    pub cli_layers: Vec<(String, String)>,
    pub prepared_key: Option<agents::PreparedEnvironmentKey>,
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
    let config: AgentEnvironmentConfig = serde_saphyr::from_str_with_options(
        yaml,
        bounded_options(YamlLimits::strict(AGENT_CONFIG_BYTES)),
    )
    .map_err(|_| invalid())?;
    config.validate()?;
    Ok(config)
}

impl AgentEnvironmentConfig {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != AGENT_SCHEMA_VERSION {
            return Err(version());
        }
        if self.setup.commands.len() > MAX_SETUP_COMMANDS
            || self.setup.network.allow.len() > MAX_SETUP_HOSTS
            || self.inputs.len() > MAX_DECLARED_INPUTS
            || self.toolchain_layers.len() > MAX_LAYERS
        {
            return Err(invalid());
        }
        let mut inputs = BTreeSet::new();
        for input in &self.inputs {
            if !valid_input_pattern(input) || !inputs.insert(input) {
                return Err(invalid());
            }
        }
        for command in &self.setup.commands {
            if !valid_executable(&command.executable)
                || command.args.len() > MAX_COMMAND_ARGUMENTS
                || command.args.iter().any(|argument| {
                    argument.len() > MAX_COMMAND_VALUE_BYTES
                        || argument.chars().any(char::is_control)
                        || unsafe_setup_argument_path(argument)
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
        if self.network.agent.len() > MAX_AGENT_HOSTS {
            return Err(invalid());
        }
        let mut hosts = BTreeSet::new();
        for host in &self.network.agent {
            if !valid_egress_host_pattern(host) || !hosts.insert(host) {
                return Err(invalid());
            }
        }
        let mut setup_hosts = BTreeSet::new();
        for host in &self.setup.network.allow {
            if !valid_egress_host_pattern(host) || !setup_hosts.insert(host) {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

fn valid_input_pattern(input: &str) -> bool {
    !input.is_empty()
        && input.len() <= MAX_SETUP_INPUT_PATH_BYTES
        && !Path::new(input).is_absolute()
        && !(input.as_bytes().get(1) == Some(&b':')
            && input.as_bytes().first().is_some_and(u8::is_ascii_alphabetic))
        && !input.contains('\\')
        && !input.chars().any(char::is_control)
        && input.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && Pattern::new(input).is_ok()
}

fn unsafe_setup_argument_path(argument: &str) -> bool {
    argument
        .split(|character: char| {
            character.is_whitespace()
                || matches!(character, '\'' | '"' | ';' | '|' | '&' | '(' | ')' | '<' | '>')
        })
        .filter(|token| !token.is_empty())
        .any(unsafe_setup_argument_token)
}

fn unsafe_setup_argument_token(argument: &str) -> bool {
    let candidate = argument.split_once('=').map_or(argument, |(_, value)| value);
    let normalized = candidate.replace('\\', "/");
    let compact = normalized.trim_start_matches('-');
    let option_bytes = compact.bytes().take_while(u8::is_ascii_alphabetic).count();
    let option_path = if argument.starts_with('-') && !argument.contains('=') {
        &compact[option_bytes..]
    } else {
        ""
    };
    normalized.to_ascii_lowercase().contains("file:")
        || unsafe_path(&normalized)
        || (option_bytes > 0 && !option_path.is_empty() && unsafe_path(option_path))
}

fn unsafe_path(candidate: &str) -> bool {
    let windows_absolute = candidate.as_bytes().get(1) == Some(&b':')
        && candidate.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
    Path::new(candidate).is_absolute()
        || windows_absolute
        || candidate.split('/').any(|part| part == "..")
}

fn valid_executable(executable: &str) -> bool {
    if executable.is_empty()
        || executable.len() > MAX_COMMAND_VALUE_BYTES
        || executable.chars().any(char::is_control)
    {
        return false;
    }
    if Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| FORBIDDEN_SETUP_EXECUTABLES.contains(&name))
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

pub fn agent_host_set_digest(setup_hosts: &[String], agent_hosts: &[String]) -> Result<String> {
    if setup_hosts.len() > MAX_SETUP_HOSTS || agent_hosts.len() > MAX_AGENT_HOSTS {
        return Err(invalid());
    }
    let mut digest = Sha256::new();
    digest.update(AGENT_HOST_APPROVAL_DOMAIN);
    for hosts in [setup_hosts, agent_hosts] {
        let mut sorted = BTreeSet::new();
        for host in hosts {
            if !valid_egress_host_pattern(host) || !sorted.insert(host.as_str()) {
                return Err(invalid());
            }
        }
        digest.update((sorted.len() as u64).to_be_bytes());
        for host in sorted {
            digest.update((host.len() as u64).to_be_bytes());
            digest.update(host.as_bytes());
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHostApprovalStatus {
    pub configured: bool,
    pub setup_commands: Vec<String>,
    pub setup_hosts: Vec<String>,
    pub hosts: Vec<String>,
    pub approval_digest: Option<String>,
    pub approved: bool,
}

fn setup_approval_digest(plan: &AgentEnvironmentPlan) -> Result<String> {
    let content = plan.setup_inputs.get(AGENT_CONFIG_PATH).ok_or_else(invalid)?;
    let mut digest = Sha256::new();
    digest.update(SETUP_APPROVAL_DOMAIN);
    digest.update(content.as_bytes());
    Ok(format!("{:x}", digest.finalize()))
}

pub fn require_setup_approval(
    approval_store: &store::SqlStore,
    repository_id: &str,
    plan: &AgentEnvironmentPlan,
) -> Result<()> {
    if plan.config.setup.commands.is_empty()
        || store::agent_egress_hosts_approved(
            approval_store,
            repository_id,
            &setup_approval_digest(plan)?,
        )?
    {
        return Ok(());
    }
    Err(Error::AgentRun { reason: AgentRunError::EnvironmentApprovalRequired })
}

fn command_line(command: &AgentSetupCommand) -> String {
    std::iter::once(&command.executable)
        .chain(&command.args)
        .map(|word| {
            if word.is_empty() || word.contains(|c: char| c.is_whitespace() || c == '"') {
                format!("{word:?}")
            } else {
                word.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn agent_host_approval_status(
    repository_path: &str,
    revision: &str,
    repository_id: &str,
    _data_dir: &Path,
    approval_store: &store::SqlStore,
) -> Result<AgentHostApprovalStatus> {
    let plan = agent_environment_at_revision(repository_path, revision, repository_id)?;
    let Some(plan) = plan else {
        return Ok(AgentHostApprovalStatus {
            configured: false,
            setup_commands: Vec::new(),
            setup_hosts: Vec::new(),
            hosts: Vec::new(),
            approval_digest: None,
            approved: true,
        });
    };
    let setup_commands: Vec<String> = plan.config.setup.commands.iter().map(command_line).collect();
    let setup_hosts = &plan.config.setup.network.allow;
    let hosts = &plan.config.network.agent;
    let requested = !setup_commands.is_empty() || !setup_hosts.is_empty() || !hosts.is_empty();
    let approval_digest = requested.then(|| setup_approval_digest(&plan)).transpose()?;
    let approved = match approval_digest.as_deref() {
        Some(digest) => store::agent_egress_hosts_approved(approval_store, repository_id, digest)?,
        None => true,
    };
    Ok(AgentHostApprovalStatus {
        configured: true,
        setup_commands,
        setup_hosts: plan.config.setup.network.allow,
        hosts: plan.config.network.agent,
        approval_digest,
        approved,
    })
}

pub fn approve_agent_host_set(
    repository_path: &str,
    revision: &str,
    repository_id: &str,
    data_dir: &Path,
    approval_store: &store::SqlStore,
    expected_digest: &str,
) -> Result<AgentHostApprovalStatus> {
    let proposal = agent_host_approval_status(
        repository_path,
        revision,
        repository_id,
        data_dir,
        approval_store,
    )?;
    if proposal.approval_digest.as_deref() != Some(expected_digest) {
        return Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkApprovalMismatch });
    }
    if !proposal.setup_hosts.is_empty() || !proposal.hosts.is_empty() {
        let hosts = agent_host_set_digest(&proposal.setup_hosts, &proposal.hosts)?;
        store::approve_agent_egress_hosts(approval_store, repository_id, &hosts)?;
    }
    store::approve_agent_egress_hosts(approval_store, repository_id, expected_digest)?;
    Ok(AgentHostApprovalStatus { approved: true, ..proposal })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentTarget {
    pub path: String,
    pub revision: String,
    pub repository_id: String,
}

pub fn environment_target(repository: &Path, head: Option<String>) -> Result<EnvironmentTarget> {
    let path = repository.to_str().ok_or_else(unavailable)?;
    let revision = head.ok_or_else(unavailable)?;
    let canonical = repository.canonicalize().map_err(|_| unavailable())?;
    let metadata = git_engine::repository_metadata(canonical.to_str().ok_or_else(unavailable)?)?;
    let repository_id = metadata.common().to_str().ok_or_else(unavailable)?;
    Ok(EnvironmentTarget {
        path: path.to_owned(),
        revision,
        repository_id: repository_id.to_owned(),
    })
}

fn cached_environment_key(target: &EnvironmentTarget, data_dir: &Path) -> Result<Option<String>> {
    let plan =
        runtime_environment_plan(&target.path, &target.revision, &target.repository_id, data_dir)?;
    let Some(plan) = plan else {
        return Ok(None);
    };
    let capacity = crate::agent_run_microvm::configured_resource_limits()?.scratch_bytes();
    Ok(Some(agents::AgentEnvironmentRun::scratch_snapshot_key(&plan.snapshot_key, capacity)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEnvironmentStatus {
    pub configured: bool,
    pub snapshot_key: Option<String>,
    pub cached: bool,
    pub cache: store::AgentEnvironmentCacheStatus,
}

pub fn environment_status(
    target: &EnvironmentTarget,
    data_dir: &Path,
) -> Result<AgentEnvironmentStatus> {
    let key = cached_environment_key(target, data_dir)?;
    let cache = store::AgentEnvironmentCache::open(data_dir)?;
    let cached = match key.as_deref() {
        Some(key) => cache.contains(key)?,
        None => false,
    };
    Ok(AgentEnvironmentStatus {
        configured: key.is_some(),
        snapshot_key: key,
        cached,
        cache: cache.status()?,
    })
}

pub fn rebuild_environment(target: &EnvironmentTarget, data_dir: &Path) -> Result<String> {
    let key = cached_environment_key(target, data_dir)?
        .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid })?;
    store::AgentEnvironmentCache::open(data_dir)?.rebuild(&key)?;
    Ok(key)
}

pub fn prune_environment(data_dir: &Path) -> Result<usize> {
    store::AgentEnvironmentCache::open(data_dir)?.prune()
}

pub fn environment_host_approval(
    target: &EnvironmentTarget,
    data_dir: &Path,
    approvals: &store::SqlStore,
    approve: Option<&str>,
) -> Result<AgentHostApprovalStatus> {
    store::AgentEnvironmentCache::open(data_dir)?;
    let (path, revision, id) = (&target.path, &target.revision, &target.repository_id);
    match approve {
        Some(digest) => approve_agent_host_set(path, revision, id, data_dir, approvals, digest),
        None => agent_host_approval_status(path, revision, id, data_dir, approvals),
    }
}

pub fn enabled_pool_concurrency(
    registry: &shared_types::account_registry::AccountRegistry,
) -> Result<usize> {
    registry
        .accounts()
        .iter()
        .filter(|profile| profile.enabled)
        .try_fold(0usize, |total, profile| total.checked_add(profile.concurrency_cap))
        .ok_or(Error::AgentRun { reason: AgentRunError::Persistence })
}

pub fn snapshot_key(
    repository_id: &str,
    config: &AgentEnvironmentConfig,
    setup_inputs: &BTreeMap<String, String>,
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
    for (path, hash) in setup_inputs {
        if path.is_empty()
            || path.len() > MAX_SETUP_INPUT_PATH_BYTES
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
    let patterns = config
        .inputs
        .iter()
        .map(|input| Pattern::new(input).map_err(|_| invalid()))
        .collect::<Result<Vec<_>>>()?;
    let options = MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let listing = reader.list_agent_setup_input_paths().map_err(|_| invalid())?;
    if listing.truncation != RevisionTreeListingTruncation::Complete {
        return Err(invalid());
    }
    let available_paths = listing.paths.into_iter().collect::<BTreeSet<_>>();
    let mut matched = vec![false; patterns.len()];
    let mut input_paths = BTreeSet::new();
    for path in available_paths {
        let builtin = path.rsplit('/').next().is_some_and(|name| SETUP_INPUT_NAMES.contains(&name));
        let mut declared = false;
        for (index, pattern) in patterns.iter().enumerate() {
            if pattern.matches_with(&path, options) {
                matched[index] = true;
                declared = true;
            }
        }
        if builtin || declared {
            input_paths.insert(path);
        }
    }
    if matched.iter().any(|found| !found) || input_paths.len() > MAX_MATCHED_INPUTS {
        return Err(invalid());
    }
    let config_digest =
        reader.agent_setup_input_sha256(AGENT_CONFIG_PATH).map_err(|_| invalid())?;
    let Some(config_digest) = config_digest else {
        return Err(invalid());
    };
    let mut setup_inputs = BTreeMap::from([(AGENT_CONFIG_PATH.to_owned(), config_digest)]);
    for path in input_paths {
        let digest = reader.agent_setup_input_sha256(&path).map_err(|_| invalid())?;
        let Some(digest) = digest else {
            return Err(invalid());
        };
        setup_inputs.insert(path, digest);
    }
    let snapshot_key = snapshot_key(repository_id, &config, &setup_inputs)?;
    Ok(Some(AgentEnvironmentPlan {
        config,
        snapshot_key,
        setup_inputs,
        cli_layers: Vec::new(),
        prepared_key: None,
    }))
}

pub fn stage_agent_environment(
    repository_path: &str,
    revision: &str,
    plan: &AgentEnvironmentPlan,
) -> Result<tempfile::TempDir> {
    let source = RevisionBlobSource::open(repository_path).map_err(|_| unavailable())?;
    let reader = source.revision(revision).map_err(|_| unavailable())?;
    let staged = tempfile::Builder::new()
        .prefix(".gitvane-setup-")
        .tempdir_in(repository_path)
        .map_err(|_| unavailable())?;
    std::fs::set_permissions(staged.path(), std::fs::Permissions::from_mode(STAGED_DIRECTORY_MODE))
        .map_err(|_| unavailable())?;
    for (relative, digest) in &plan.setup_inputs {
        if !Path::new(relative).components().all(|part| matches!(part, Component::Normal(_))) {
            return Err(invalid());
        }
        let current = reader.agent_setup_input_sha256(relative).map_err(|_| invalid())?;
        if current.as_deref() != Some(digest) {
            return Err(invalid());
        }
        let bytes =
            reader.agent_setup_input_bytes(relative).map_err(|_| invalid())?.ok_or_else(invalid)?;
        let path = staged.path().join(relative);
        let parent = path.parent().ok_or_else(invalid)?;
        std::fs::create_dir_all(parent).map_err(|_| unavailable())?;
        let mut ancestor = parent;
        while ancestor != staged.path() {
            std::fs::set_permissions(
                ancestor,
                std::fs::Permissions::from_mode(STAGED_DIRECTORY_MODE),
            )
            .map_err(|_| unavailable())?;
            ancestor = ancestor.parent().ok_or_else(invalid)?;
        }
        std::fs::write(&path, bytes).map_err(|_| unavailable())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(STAGED_FILE_MODE))
            .map_err(|_| unavailable())?;
    }
    Ok(staged)
}

pub fn runtime_environment_plan(
    repository_path: &str,
    revision: &str,
    repository_id: &str,
    data_dir: &Path,
) -> Result<Option<AgentEnvironmentPlan>> {
    let architecture = crate::guest_layers::host_architecture()?;
    let pin = crate::guest_layers::pinned_artifact(architecture, "base")?;
    runtime_environment_plan_against_pin(
        repository_path,
        revision,
        repository_id,
        data_dir,
        architecture,
        &pin,
    )
}

pub fn runtime_environment_plan_against_pin(
    repository_path: &str,
    revision: &str,
    repository_id: &str,
    data_dir: &Path,
    architecture: shared_types::microvm::GuestArchitecture,
    pin: &shared_types::guest_artifact::GuestArtifactPin,
) -> Result<Option<AgentEnvironmentPlan>> {
    let Some(mut plan) = agent_environment_at_revision(repository_path, revision, repository_id)?
    else {
        return Ok(None);
    };
    let layer_cache = store::guest_layer_cache::GuestLayerCache::new(data_dir)?;
    let (manifest, _) = crate::guest_layers::current_base_view(&layer_cache, architecture, pin)?;
    let manifest =
        manifest.ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })?;
    let mut requested_names = BTreeSet::new();
    for digest in &plan.config.toolchain_layers {
        let hash = digest.strip_prefix(SHA256_PREFIX).ok_or_else(invalid)?;
        let layer = manifest
            .layers()
            .iter()
            .find(|layer| layer.sha256() == hash)
            .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })?;
        requested_names.insert(layer.name());
    }
    let mut cli_layers = Vec::new();
    for name in RUNTIME_CLI_LAYERS {
        let layer = manifest
            .layers()
            .iter()
            .find(|layer| layer.name() == name)
            .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })?;
        requested_names.insert(layer.name());
        cli_layers.push((name.to_owned(), format!("{SHA256_PREFIX}{}", layer.sha256())));
    }
    let mut mounted = Vec::new();
    for layer in manifest.layers() {
        if requested_names.contains(layer.name()) {
            mounted.push((layer.name().to_owned(), layer.sha256_bytes().map_err(|_| invalid())?));
        }
    }
    let cache = Arc::new(store::AgentEnvironmentCache::open(data_dir)?);
    let environment = agents::AgentEnvironmentRun {
        snapshot_key: plan.snapshot_key,
        setup: Vec::new(),
        setup_network: Vec::new(),
        agent_network: Vec::new(),
        toolchain_layers: plan.config.toolchain_layers.clone(),
        cli_layers: cli_layers.clone(),
        prepared_key: None,
        cache,
        staged_inputs: None,
    };
    let base_image_digest = manifest.rootfs_digest();
    plan.snapshot_key =
        environment.with_guest_artifacts(architecture, base_image_digest, &mounted)?.snapshot_key;
    plan.cli_layers = cli_layers;
    plan.prepared_key = Some(agents::PreparedEnvironmentKey {
        architecture,
        base_image_digest,
        mounted_layers: mounted,
    });
    Ok(Some(plan))
}

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::RepositoryConfigurationRejection as Rejection;
use std::io::{Read, Seek};
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::path::Path;

pub const REPOSITORY_CONFIGURATION_SCHEMA_VERSION: u16 = 2;
pub const MAX_IDENTIFIER_BYTES: usize = 128;
pub const MAX_BRANCH_PATTERN_BYTES: usize = 256;
pub const MAX_BRANCH_PATTERN_WILDCARDS: usize = 4;
pub const MAX_BRANCH_NAME_BYTES: usize = 256;
pub const MAX_RULE_VALUE_BYTES: usize = 4096;
pub const MAX_REVISION_BYTES: usize = 64;
pub const MAX_RULES: usize = 128;
pub const MAX_SKILLS: usize = 128;
pub const MAX_MCP_ENTRIES: usize = 256;
pub const MAX_MCP_SERVERS: usize = 64;
pub const MAX_MCP_ARGUMENTS: usize = 64;
pub const MAX_MCP_ENV_REFS: usize = 64;
pub const MAX_MCP_ARGUMENT_BYTES: usize = 4096;
pub const MAX_MCP_PATH_BYTES: usize = 1024;
pub const MAX_MCP_EXECUTABLE_FILE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CONFIGURATION_LAYERS: usize = 64;
pub const SCOPE_KEY_SEPARATOR: char = '\u{1f}';

const IDENTIFIER_EXTRA_BYTES: &[u8] = b"._-";
const BRANCH_PATTERN_FORBIDDEN_BYTES: &[u8] = b"~^:?[\\";
const WILDCARD_BYTE: u8 = b'*';
const BRANCH_PATTERN_SEPARATOR: u8 = b'/';
const BRANCH_PATTERN_DOT: u8 = b'.';
const BRANCH_PATTERN_LEADING_DASH: u8 = b'-';
const SCOPE_TAG_REPOSITORY: &str = "repository";
const SCOPE_TAG_BRANCH_PATTERN: &str = "branch_pattern";
const SCOPE_TAG_WORKTREE: &str = "worktree";
const FIELD_RULE_ID: &str = "rules.id";
const FIELD_RULE_VALUE: &str = "rules.value";
const FIELD_SKILL_ID: &str = "skills.id";
const FIELD_SKILL_REVISION: &str = "skills.revision";
const FIELD_MCP_SERVER: &str = "mcpPolicy.entries.server";
const FIELD_MCP_TOOL: &str = "mcpPolicy.entries.tool";
const FIELD_WORKTREE_IDENTITY: &str = "scope.worktreeIdentity";
const FIELD_RULES: &str = "rules";
const FIELD_SKILLS: &str = "skills";
const FIELD_MCP_ENTRIES: &str = "mcpPolicy.entries";
const FIELD_MCP_SERVERS: &str = "mcpServers";
const FIELD_MCP_SERVER_ID: &str = "mcpServers.id";
const FIELD_MCP_EXECUTABLE: &str = "mcpServers.executable";
const FIELD_MCP_ARGS: &str = "mcpServers.args";
const FIELD_MCP_ENV_REFS: &str = "mcpServers.envRefs";
const FIELD_MCP_WORKDIR: &str = "mcpServers.workdir";
const KEYCHAIN_REF_PREFIX: &str = "keychain:";
const HTTP_PROXY_PREFIX: &str = "http://127.0.0.1:";
const IPV6_HTTP_PROXY_PREFIX: &str = "http://[::1]:";
const LEGACY_REPOSITORY_CONFIGURATION_SCHEMA_VERSION: u16 = 1;
const DIGEST_READ_CHUNK_BYTES: usize = 8192;
const FIELD_LAYERS: &str = "layers";
const FIELD_BRANCH_NAME: &str = "branchName";

const SPECIFICITY_REPOSITORY: u8 = 0;
const SPECIFICITY_BRANCH_PATTERN: u8 = 1;
const SPECIFICITY_WORKTREE: u8 = 2;

type Result<T> = std::result::Result<T, Rejection>;

fn valid_identifier(value: &str, field: &'static str) -> Result<()> {
    let bytes = value.as_bytes();
    let head_is_alphanumeric = bytes.first().is_some_and(u8::is_ascii_alphanumeric);
    let body_is_allowed = bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || IDENTIFIER_EXTRA_BYTES.contains(byte));
    if bytes.len() > MAX_IDENTIFIER_BYTES || !head_is_alphanumeric || !body_is_allowed {
        return Err(Rejection::InvalidIdentifier { field });
    }
    Ok(())
}

fn valid_bounded_text(value: &str, field: &'static str, max_bytes: usize) -> Result<()> {
    if value.len() > max_bytes || value.chars().any(char::is_control) {
        return Err(Rejection::ValueTooLarge { field });
    }
    Ok(())
}

pub fn valid_branch_pattern(pattern: &str) -> Result<()> {
    let bytes = pattern.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_BRANCH_PATTERN_BYTES {
        return Err(Rejection::InvalidBranchPattern);
    }
    let wildcards = bytes.iter().filter(|byte| **byte == WILDCARD_BYTE).count();
    if wildcards > MAX_BRANCH_PATTERN_WILDCARDS {
        return Err(Rejection::InvalidBranchPattern);
    }
    let allowed = bytes
        .iter()
        .all(|byte| byte.is_ascii_graphic() && !BRANCH_PATTERN_FORBIDDEN_BYTES.contains(byte));
    let edges_rejected = bytes.first() == Some(&BRANCH_PATTERN_SEPARATOR)
        || bytes.last() == Some(&BRANCH_PATTERN_SEPARATOR)
        || bytes.first() == Some(&BRANCH_PATTERN_LEADING_DASH);
    let repeats = bytes.windows(2).any(|pair| {
        pair == [BRANCH_PATTERN_DOT, BRANCH_PATTERN_DOT]
            || pair == [BRANCH_PATTERN_SEPARATOR, BRANCH_PATTERN_SEPARATOR]
    });
    if !allowed || edges_rejected || repeats {
        return Err(Rejection::InvalidBranchPattern);
    }
    Ok(())
}

fn valid_branch_name(branch: &str) -> Result<()> {
    if branch.is_empty()
        || branch.len() > MAX_BRANCH_NAME_BYTES
        || branch.bytes().any(|byte| !byte.is_ascii_graphic())
    {
        return Err(Rejection::ValueTooLarge { field: FIELD_BRANCH_NAME });
    }
    Ok(())
}

pub fn branch_pattern_matches(pattern: &str, branch: &str) -> bool {
    let pattern = pattern.as_bytes();
    let branch = branch.as_bytes();
    let mut pattern_index = 0;
    let mut branch_index = 0;
    let mut wildcard_pattern: Option<usize> = None;
    let mut wildcard_branch = 0;
    while branch_index < branch.len() {
        let matched =
            pattern_index < pattern.len() && pattern[pattern_index] == branch[branch_index];
        if matched {
            pattern_index += 1;
            branch_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == WILDCARD_BYTE {
            wildcard_pattern = Some(pattern_index);
            wildcard_branch = branch_index;
            pattern_index += 1;
        } else if let Some(resume) = wildcard_pattern {
            pattern_index = resume + 1;
            wildcard_branch += 1;
            branch_index = wildcard_branch;
        } else {
            return false;
        }
    }
    pattern[pattern_index..].iter().all(|byte| *byte == WILDCARD_BYTE)
}

fn literal_prefix_length(pattern: &str) -> usize {
    pattern.as_bytes().iter().take_while(|byte| **byte != WILDCARD_BYTE).count()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConfigurationScope {
    Repository,
    BranchPattern {
        pattern: String,
    },
    Worktree {
        #[serde(rename = "worktree_identity")]
        worktree_identity: String,
    },
}

impl ConfigurationScope {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Repository => Ok(()),
            Self::BranchPattern { pattern } => valid_branch_pattern(pattern),
            Self::Worktree { worktree_identity } => {
                if worktree_identity.is_empty()
                    || worktree_identity.len() > MAX_IDENTIFIER_BYTES
                    || worktree_identity.bytes().any(|byte| !byte.is_ascii_graphic())
                {
                    return Err(Rejection::InvalidIdentifier { field: FIELD_WORKTREE_IDENTITY });
                }
                Ok(())
            }
        }
    }

    pub fn scope_key(&self) -> String {
        let separator = SCOPE_KEY_SEPARATOR;
        match self {
            Self::Repository => SCOPE_TAG_REPOSITORY.to_owned(),
            Self::BranchPattern { pattern } => {
                format!("{SCOPE_TAG_BRANCH_PATTERN}{separator}{pattern}")
            }
            Self::Worktree { worktree_identity } => {
                format!("{SCOPE_TAG_WORKTREE}{separator}{worktree_identity}")
            }
        }
    }

    fn ordering_key(&self) -> (u8, usize, String) {
        match self {
            Self::Repository => (SPECIFICITY_REPOSITORY, 0, String::new()),
            Self::BranchPattern { pattern } => {
                (SPECIFICITY_BRANCH_PATTERN, literal_prefix_length(pattern), pattern.clone())
            }
            Self::Worktree { worktree_identity } => {
                (SPECIFICITY_WORKTREE, worktree_identity.len(), worktree_identity.clone())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigurationRule {
    pub id: String,
    pub enabled: bool,
    pub value: String,
}

impl ConfigurationRule {
    pub fn validate(&self) -> Result<()> {
        valid_identifier(&self.id, FIELD_RULE_ID)?;
        valid_bounded_text(&self.value, FIELD_RULE_VALUE, MAX_RULE_VALUE_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillReference {
    pub id: String,
    pub enabled: bool,
    pub revision: Option<String>,
}

impl SkillReference {
    pub fn validate(&self) -> Result<()> {
        valid_identifier(&self.id, FIELD_SKILL_ID)?;
        match &self.revision {
            Some(revision) => {
                valid_identifier(revision, FIELD_SKILL_REVISION)?;
                valid_bounded_text(revision, FIELD_SKILL_REVISION, MAX_REVISION_BYTES)
            }
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum McpDecision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpPolicyEntry {
    pub server: String,
    pub tool: String,
    pub decision: McpDecision,
}

impl McpPolicyEntry {
    pub fn validate(&self) -> Result<()> {
        if self.server.as_bytes().contains(&WILDCARD_BYTE)
            || self.tool.as_bytes().contains(&WILDCARD_BYTE)
        {
            return Err(Rejection::McpWildcardRejected);
        }
        valid_identifier(&self.server, FIELD_MCP_SERVER)?;
        valid_identifier(&self.tool, FIELD_MCP_TOOL)
    }

    fn selector(&self) -> (String, String) {
        (self.server.clone(), self.tool.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpPolicy {
    pub default_decision: McpDecision,
    pub entries: Vec<McpPolicyEntry>,
}

impl Default for McpPolicy {
    fn default() -> Self {
        Self { default_decision: McpDecision::Deny, entries: Vec::new() }
    }
}

impl McpPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.default_decision != McpDecision::Deny {
            return Err(Rejection::McpDefaultMustDeny);
        }
        if self.entries.len() > MAX_MCP_ENTRIES {
            return Err(Rejection::TooManyEntries {
                field: FIELD_MCP_ENTRIES,
                count: self.entries.len(),
                max: MAX_MCP_ENTRIES,
            });
        }
        for (index, entry) in self.entries.iter().enumerate() {
            entry.validate()?;
            if self.entries[..index].iter().any(|earlier| earlier.selector() == entry.selector()) {
                return Err(Rejection::DuplicateEntry { field: FIELD_MCP_ENTRIES });
            }
        }
        Ok(())
    }

    pub fn permits(&self, server: &str, tool: &str) -> bool {
        self.entries.iter().any(|entry| {
            entry.decision == McpDecision::Allow && entry.server == server && entry.tool == tool
        }) && !self.entries.iter().any(|entry| {
            entry.decision == McpDecision::Deny && entry.server == server && entry.tool == tool
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum McpServerTransport {
    GuestStdio,
    GuestStreamableHttp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(into = "String")]
pub struct McpSecretReference(String);

impl McpSecretReference {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for McpSecretReference {
    type Error = Rejection;

    fn try_from(value: String) -> Result<Self> {
        let handle = value
            .strip_prefix(KEYCHAIN_REF_PREFIX)
            .ok_or(Rejection::InvalidIdentifier { field: FIELD_MCP_ENV_REFS })?;
        valid_identifier(handle, FIELD_MCP_ENV_REFS)?;
        Ok(Self(value))
    }
}

impl From<McpSecretReference> for String {
    fn from(value: McpSecretReference) -> Self {
        value.0
    }
}

impl<'de> Deserialize<'de> for McpSecretReference {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::try_from(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerDefinition {
    pub id: String,
    pub transport: McpServerTransport,
    pub executable: String,
    pub args: Vec<String>,
    pub env_refs: Vec<McpSecretReference>,
    pub workdir: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireMcpServerDefinition {
    id: String,
    transport: McpServerTransport,
    executable: String,
    args: Vec<String>,
    env_refs: Vec<McpSecretReference>,
    workdir: Option<String>,
}

impl TryFrom<WireMcpServerDefinition> for McpServerDefinition {
    type Error = Rejection;

    fn try_from(wire: WireMcpServerDefinition) -> Result<Self> {
        let definition = Self {
            id: wire.id,
            transport: wire.transport,
            executable: wire.executable,
            args: wire.args,
            env_refs: wire.env_refs,
            workdir: wire.workdir,
        };
        definition.validate()?;
        Ok(definition)
    }
}

impl<'de> Deserialize<'de> for McpServerDefinition {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = WireMcpServerDefinition::deserialize(deserializer)?;
        Self::try_from(wire).map_err(serde::de::Error::custom)
    }
}

fn valid_relative_path(value: &str, field: &'static str) -> Result<()> {
    if value.is_empty()
        || value.len() > MAX_MCP_PATH_BYTES
        || value.starts_with('/')
        || value.ends_with('/')
        || value.contains('\\')
        || value.split('/').any(|part| {
            part.is_empty() || part == "." || part == ".." || valid_identifier(part, field).is_err()
        })
    {
        return Err(Rejection::InvalidIdentifier { field });
    }
    Ok(())
}

fn valid_proxy_url(value: &str) -> Result<()> {
    let remainder = value
        .strip_prefix(HTTP_PROXY_PREFIX)
        .or_else(|| value.strip_prefix(IPV6_HTTP_PROXY_PREFIX))
        .ok_or(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
    let (port, route) = remainder
        .split_once('/')
        .ok_or(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
    let valid_port = port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|value| value != 0);
    if !valid_port || route.bytes().any(|byte| b"?#%@".contains(&byte)) {
        return Err(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE });
    }
    valid_relative_path(route, FIELD_MCP_EXECUTABLE)
}

fn contains_raw_secret(value: &str) -> bool {
    crate::agent_tooling::contains_credential_assignment(value)
        || value.contains('@') && value.contains("://")
}

fn repository_executable_path(value: &str) -> Option<&str> {
    if let Some(relative) = value.strip_prefix("./") {
        Some(relative)
    } else if value.contains('/') {
        Some(value)
    } else {
        None
    }
}

#[cfg(unix)]
fn open_repository_root(root: &Path, field: &'static str) -> Result<OwnedFd> {
    use rustix::fs::{Mode, OFlags, open};

    open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Rejection::InvalidIdentifier { field })
}

#[cfg(unix)]
fn walk_repository_directory(
    root: &OwnedFd,
    relative: &str,
    field: &'static str,
) -> Result<OwnedFd> {
    use rustix::fs::{Mode, OFlags, openat};

    valid_relative_path(relative, field)?;
    let mut components = relative.split('/');
    let first = components.next().ok_or(Rejection::InvalidIdentifier { field })?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = openat(root, first, flags, Mode::empty())
        .map_err(|_| Rejection::InvalidIdentifier { field })?;
    for component in components {
        directory = openat(&directory, component, flags, Mode::empty())
            .map_err(|_| Rejection::InvalidIdentifier { field })?;
    }
    Ok(directory)
}

#[cfg(unix)]
pub fn open_repository_directory(root: &Path, relative: &str) -> Result<OwnedFd> {
    let root = open_repository_root(root, FIELD_MCP_WORKDIR)?;
    walk_repository_directory(&root, relative, FIELD_MCP_WORKDIR)
}

#[cfg(unix)]
fn open_repository_file(root: &OwnedFd, value: &str) -> Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, openat};

    valid_relative_path(value, FIELD_MCP_EXECUTABLE)?;
    let (directory, filename) = match value.rsplit_once('/') {
        Some((parent, filename)) => {
            (Some(walk_repository_directory(root, parent, FIELD_MCP_EXECUTABLE)?), filename)
        }
        None => (None, value),
    };
    let parent = match &directory {
        Some(directory) => directory,
        None => root,
    };
    let opened = openat(
        parent,
        filename,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
    let stat = rustix::fs::fstat(&opened)
        .map_err(|_| Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
    if !rustix::fs::FileType::from_raw_mode(stat.st_mode).is_file()
        || !Mode::from_raw_mode(stat.st_mode).contains(Mode::XUSR)
    {
        return Err(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE });
    }
    Ok(std::fs::File::from(opened))
}

fn digest_part(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value.as_bytes());
}

fn digest_executable_file(hasher: &mut Sha256, file: &mut std::fs::File) -> Result<()> {
    let mut buffer = [0u8; DIGEST_READ_CHUNK_BYTES];
    let mut count = 0usize;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
        if read == 0 {
            break;
        }
        count += read;
        if count > MAX_MCP_EXECUTABLE_FILE_BYTES {
            return Err(Rejection::ValueTooLarge { field: FIELD_MCP_EXECUTABLE });
        }
        hasher.update(&buffer[..read]);
    }
    hasher.update((count as u64).to_be_bytes());
    file.rewind().map_err(|_| Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
    Ok(())
}

#[cfg(unix)]
pub struct RepositoryResources {
    pub executable: Option<std::fs::File>,
    pub workdir: Option<OwnedFd>,
}

impl McpServerDefinition {
    pub fn validate(&self) -> Result<()> {
        if self.id.contains('*') {
            return Err(Rejection::McpWildcardRejected);
        }
        valid_identifier(&self.id, FIELD_MCP_SERVER_ID)?;
        match self.transport {
            McpServerTransport::GuestStdio => {
                if let Some(relative) = repository_executable_path(&self.executable) {
                    valid_relative_path(relative, FIELD_MCP_EXECUTABLE)?;
                } else {
                    valid_identifier(&self.executable, FIELD_MCP_EXECUTABLE)?;
                }
            }
            McpServerTransport::GuestStreamableHttp => {
                valid_proxy_url(&self.executable)?;
                if !self.args.is_empty() || !self.env_refs.is_empty() || self.workdir.is_some() {
                    return Err(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE });
                }
            }
        }
        if self.args.len() > MAX_MCP_ARGUMENTS {
            return Err(Rejection::TooManyEntries {
                field: FIELD_MCP_ARGS,
                count: self.args.len(),
                max: MAX_MCP_ARGUMENTS,
            });
        }
        for (index, arg) in self.args.iter().enumerate() {
            valid_bounded_text(arg, FIELD_MCP_ARGS, MAX_MCP_ARGUMENT_BYTES)?;
            if contains_raw_secret(arg)
                || index + 1 < self.args.len() && crate::agent_tooling::is_credential_flag(arg)
            {
                return Err(Rejection::InvalidIdentifier { field: FIELD_MCP_ARGS });
            }
        }
        if self.env_refs.len() > MAX_MCP_ENV_REFS {
            return Err(Rejection::TooManyEntries {
                field: FIELD_MCP_ENV_REFS,
                count: self.env_refs.len(),
                max: MAX_MCP_ENV_REFS,
            });
        }
        for (index, env_ref) in self.env_refs.iter().enumerate() {
            if self.env_refs[..index].contains(env_ref) {
                return Err(Rejection::DuplicateEntry { field: FIELD_MCP_ENV_REFS });
            }
        }
        if let Some(workdir) = &self.workdir {
            valid_relative_path(workdir, FIELD_MCP_WORKDIR)?;
        }
        Ok(())
    }

    pub fn definition_digest_with_executable_bytes(&self, bytes: &[u8]) -> Result<String> {
        if bytes.len() > MAX_MCP_EXECUTABLE_FILE_BYTES {
            return Err(Rejection::ValueTooLarge { field: FIELD_MCP_EXECUTABLE });
        }
        self.digest_with_content(Some(bytes), None)
    }

    fn digest_with_content(
        &self,
        bytes: Option<&[u8]>,
        file: Option<&mut std::fs::File>,
    ) -> Result<String> {
        let mut hasher = Sha256::new();
        digest_part(&mut hasher, &self.id);
        digest_part(
            &mut hasher,
            match self.transport {
                McpServerTransport::GuestStdio => "guest_stdio",
                McpServerTransport::GuestStreamableHttp => "guest_streamable_http",
            },
        );
        digest_part(&mut hasher, &self.executable);
        hasher.update((self.args.len() as u64).to_be_bytes());
        for arg in &self.args {
            digest_part(&mut hasher, arg);
        }
        hasher.update((self.env_refs.len() as u64).to_be_bytes());
        for env_ref in &self.env_refs {
            digest_part(&mut hasher, env_ref.as_str());
        }
        match &self.workdir {
            Some(workdir) => {
                hasher.update([1u8]);
                digest_part(&mut hasher, workdir);
            }
            None => hasher.update([0u8]),
        }
        match (bytes, file) {
            (Some(bytes), None) => {
                hasher.update([1u8]);
                hasher.update(bytes);
                hasher.update((bytes.len() as u64).to_be_bytes());
            }
            (None, Some(file)) => {
                hasher.update([1u8]);
                digest_executable_file(&mut hasher, file)?;
            }
            (None, None) => hasher.update([0u8]),
            (Some(_), Some(_)) => {
                return Err(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE });
            }
        }
        Ok(format!("{:x}", hasher.finalize()))
    }
}

#[cfg(unix)]
impl McpServerDefinition {
    pub fn validate_in_repository(&self, root: &Path) -> Result<RepositoryResources> {
        self.open_repository_resources(root)
    }

    fn open_repository_resources(&self, root: &Path) -> Result<RepositoryResources> {
        self.validate()?;
        let executable_path = match self.transport {
            McpServerTransport::GuestStdio => repository_executable_path(&self.executable),
            McpServerTransport::GuestStreamableHttp => None,
        };
        let root = if executable_path.is_some() {
            Some(open_repository_root(root, FIELD_MCP_EXECUTABLE)?)
        } else if self.workdir.is_some() {
            Some(open_repository_root(root, FIELD_MCP_WORKDIR)?)
        } else {
            None
        };
        let executable = match executable_path {
            Some(relative) => {
                let root = root
                    .as_ref()
                    .ok_or(Rejection::InvalidIdentifier { field: FIELD_MCP_EXECUTABLE })?;
                Some(open_repository_file(root, relative)?)
            }
            None => None,
        };
        let workdir = match self.workdir.as_deref() {
            Some(relative) => {
                let root = root
                    .as_ref()
                    .ok_or(Rejection::InvalidIdentifier { field: FIELD_MCP_WORKDIR })?;
                Some(walk_repository_directory(root, relative, FIELD_MCP_WORKDIR)?)
            }
            None => None,
        };
        Ok(RepositoryResources { executable, workdir })
    }

    pub fn definition_digest(&self, root: &Path) -> Result<String> {
        let mut resources = self.open_repository_resources(root)?;
        self.digest_with_resources(&mut resources)
    }

    fn digest_with_resources(&self, resources: &mut RepositoryResources) -> Result<String> {
        self.digest_with_content(None, resources.executable.as_mut())
    }

    pub fn activated_resources(
        &self,
        activation: &crate::agent_tooling::McpServerActivation,
        repository_identity: &str,
        root: &Path,
    ) -> Result<Option<RepositoryResources>> {
        if self.transport == McpServerTransport::GuestStreamableHttp
            || repository_executable_path(&self.executable).is_none()
        {
            return Ok(None);
        }
        if !activation.active()
            || activation.repository_identity() != repository_identity
            || activation.server_id() != self.id
        {
            return Ok(None);
        }
        let mut resources = self.open_repository_resources(root)?;
        let digest = self.digest_with_resources(&mut resources)?;
        if activation.definition_digest() != digest {
            return Ok(None);
        }
        Ok(Some(resources))
    }
}

fn validate_mcp_servers(servers: &[McpServerDefinition]) -> Result<()> {
    if servers.len() > MAX_MCP_SERVERS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_MCP_SERVERS,
            count: servers.len(),
            max: MAX_MCP_SERVERS,
        });
    }
    for (index, server) in servers.iter().enumerate() {
        server.validate()?;
        if servers[..index].iter().any(|earlier| earlier.id == server.id) {
            return Err(Rejection::DuplicateEntry { field: FIELD_MCP_SERVERS });
        }
    }
    Ok(())
}

fn validate_rules(rules: &[ConfigurationRule]) -> Result<()> {
    if rules.len() > MAX_RULES {
        return Err(Rejection::TooManyEntries {
            field: FIELD_RULES,
            count: rules.len(),
            max: MAX_RULES,
        });
    }
    for (index, rule) in rules.iter().enumerate() {
        rule.validate()?;
        if rules[..index].iter().any(|earlier| earlier.id == rule.id) {
            return Err(Rejection::DuplicateEntry { field: FIELD_RULES });
        }
    }
    Ok(())
}

fn validate_skills(skills: &[SkillReference]) -> Result<()> {
    if skills.len() > MAX_SKILLS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_SKILLS,
            count: skills.len(),
            max: MAX_SKILLS,
        });
    }
    for (index, skill) in skills.iter().enumerate() {
        skill.validate()?;
        if skills[..index].iter().any(|earlier| earlier.id == skill.id) {
            return Err(Rejection::DuplicateEntry { field: FIELD_SKILLS });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireRepositoryConfiguration")]
pub struct RepositoryConfiguration {
    schema_version: u16,
    scope: ConfigurationScope,
    rules: Vec<ConfigurationRule>,
    skills: Vec<SkillReference>,
    mcp_policy: McpPolicy,
    mcp_servers: Vec<McpServerDefinition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireRepositoryConfiguration {
    schema_version: u16,
    scope: ConfigurationScope,
    rules: Vec<ConfigurationRule>,
    skills: Vec<SkillReference>,
    mcp_policy: McpPolicy,
    #[serde(default, deserialize_with = "deserialize_mcp_servers")]
    mcp_servers: Option<Vec<McpServerDefinition>>,
}

fn deserialize_mcp_servers<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Vec<McpServerDefinition>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::deserialize(deserializer).map(Some)
}

impl TryFrom<WireRepositoryConfiguration> for RepositoryConfiguration {
    type Error = Rejection;
    fn try_from(wire: WireRepositoryConfiguration) -> Result<Self> {
        if wire.schema_version != REPOSITORY_CONFIGURATION_SCHEMA_VERSION
            && wire.schema_version != LEGACY_REPOSITORY_CONFIGURATION_SCHEMA_VERSION
        {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: wire.schema_version,
                expected: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            });
        }
        wire.scope.validate()?;
        validate_rules(&wire.rules)?;
        validate_skills(&wire.skills)?;
        wire.mcp_policy.validate()?;
        let mcp_servers = if wire.schema_version == LEGACY_REPOSITORY_CONFIGURATION_SCHEMA_VERSION {
            if wire.mcp_servers.is_some() {
                return Err(Rejection::InvalidIdentifier { field: FIELD_MCP_SERVERS });
            }
            Vec::new()
        } else {
            wire.mcp_servers.ok_or(Rejection::InvalidIdentifier { field: FIELD_MCP_SERVERS })?
        };
        validate_mcp_servers(&mcp_servers)?;
        Ok(Self {
            schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            scope: wire.scope,
            rules: wire.rules,
            skills: wire.skills,
            mcp_policy: wire.mcp_policy,
            mcp_servers,
        })
    }
}

impl RepositoryConfiguration {
    pub fn new(
        scope: ConfigurationScope,
        rules: Vec<ConfigurationRule>,
        skills: Vec<SkillReference>,
        mcp_policy: McpPolicy,
    ) -> Result<Self> {
        Self::new_with_servers(scope, rules, skills, mcp_policy, Vec::new())
    }

    pub fn new_with_servers(
        scope: ConfigurationScope,
        rules: Vec<ConfigurationRule>,
        skills: Vec<SkillReference>,
        mcp_policy: McpPolicy,
        mcp_servers: Vec<McpServerDefinition>,
    ) -> Result<Self> {
        Self::try_from(WireRepositoryConfiguration {
            schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            scope,
            rules,
            skills,
            mcp_policy,
            mcp_servers: Some(mcp_servers),
        })
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema_version != REPOSITORY_CONFIGURATION_SCHEMA_VERSION {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            });
        }
        self.scope.validate()?;
        validate_rules(&self.rules)?;
        validate_skills(&self.skills)?;
        self.mcp_policy.validate()?;
        validate_mcp_servers(&self.mcp_servers)
    }

    pub fn schema_version(&self) -> u16 {
        self.schema_version
    }

    pub fn scope(&self) -> &ConfigurationScope {
        &self.scope
    }

    pub fn scope_key(&self) -> String {
        self.scope.scope_key()
    }

    pub fn rules(&self) -> &[ConfigurationRule] {
        &self.rules
    }

    pub fn skills(&self) -> &[SkillReference] {
        &self.skills
    }

    pub fn mcp_policy(&self) -> &McpPolicy {
        &self.mcp_policy
    }

    pub fn mcp_servers(&self) -> &[McpServerDefinition] {
        &self.mcp_servers
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolutionContext {
    pub branch_name: Option<String>,
    pub worktree_identity: Option<String>,
}

impl ResolutionContext {
    pub fn validate(&self) -> Result<()> {
        if let Some(branch) = &self.branch_name {
            valid_branch_name(branch)?;
        }
        if let Some(identity) = &self.worktree_identity {
            valid_bounded_text(identity, FIELD_WORKTREE_IDENTITY, MAX_IDENTIFIER_BYTES)?;
        }
        Ok(())
    }

    fn selects(&self, scope: &ConfigurationScope) -> bool {
        match scope {
            ConfigurationScope::Repository => true,
            ConfigurationScope::BranchPattern { pattern } => self
                .branch_name
                .as_deref()
                .is_some_and(|branch| branch_pattern_matches(pattern, branch)),
            ConfigurationScope::Worktree { worktree_identity } => {
                self.worktree_identity.as_deref() == Some(worktree_identity.as_str())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveConfiguration {
    pub schema_version: u16,
    pub applied_scopes: Vec<ConfigurationScope>,
    pub rules: Vec<ConfigurationRule>,
    pub skills: Vec<SkillReference>,
    pub mcp_policy: McpPolicy,
    pub mcp_servers: Vec<McpServerDefinition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireEffectiveConfiguration {
    schema_version: u16,
    applied_scopes: Vec<ConfigurationScope>,
    rules: Vec<ConfigurationRule>,
    skills: Vec<SkillReference>,
    mcp_policy: McpPolicy,
    mcp_servers: Vec<McpServerDefinition>,
}

impl TryFrom<WireEffectiveConfiguration> for EffectiveConfiguration {
    type Error = Rejection;

    fn try_from(wire: WireEffectiveConfiguration) -> Result<Self> {
        if wire.schema_version != REPOSITORY_CONFIGURATION_SCHEMA_VERSION {
            return Err(Rejection::UnsupportedSchemaVersion {
                found: wire.schema_version,
                expected: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
            });
        }
        if wire.applied_scopes.len() > MAX_CONFIGURATION_LAYERS {
            return Err(Rejection::TooManyEntries {
                field: FIELD_LAYERS,
                count: wire.applied_scopes.len(),
                max: MAX_CONFIGURATION_LAYERS,
            });
        }
        validate_rules(&wire.rules)?;
        validate_skills(&wire.skills)?;
        wire.mcp_policy.validate()?;
        validate_mcp_servers(&wire.mcp_servers)?;
        for scope in &wire.applied_scopes {
            scope.validate()?;
        }
        Ok(Self {
            schema_version: wire.schema_version,
            applied_scopes: wire.applied_scopes,
            rules: wire.rules,
            skills: wire.skills,
            mcp_policy: wire.mcp_policy,
            mcp_servers: wire.mcp_servers,
        })
    }
}

impl<'de> Deserialize<'de> for EffectiveConfiguration {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = WireEffectiveConfiguration::deserialize(deserializer)?;
        Self::try_from(wire).map_err(serde::de::Error::custom)
    }
}

impl EffectiveConfiguration {
    pub fn permits(&self, server: &str, tool: &str) -> bool {
        self.mcp_policy.permits(server, tool)
    }
}

fn merge_rules(target: &mut Vec<ConfigurationRule>, incoming: &[ConfigurationRule]) {
    for rule in incoming {
        match target.iter_mut().find(|existing| existing.id == rule.id) {
            Some(existing) => *existing = rule.clone(),
            None => target.push(rule.clone()),
        }
    }
}

fn merge_skills(target: &mut Vec<SkillReference>, incoming: &[SkillReference]) {
    for skill in incoming {
        match target.iter_mut().find(|existing| existing.id == skill.id) {
            Some(existing) => *existing = skill.clone(),
            None => target.push(skill.clone()),
        }
    }
}

fn merge_mcp_entries(target: &mut Vec<McpPolicyEntry>, incoming: &[McpPolicyEntry]) {
    for entry in incoming {
        match target.iter_mut().find(|existing| existing.selector() == entry.selector()) {
            Some(existing) => {
                if existing.decision == McpDecision::Allow {
                    existing.decision = entry.decision;
                }
            }
            None => target.push(entry.clone()),
        }
    }
}

fn merge_mcp_servers(target: &mut Vec<McpServerDefinition>, incoming: &[McpServerDefinition]) {
    for server in incoming {
        match target.iter_mut().find(|existing| existing.id == server.id) {
            Some(existing) => *existing = server.clone(),
            None => target.push(server.clone()),
        }
    }
}

pub fn resolve_configuration(
    layers: &[RepositoryConfiguration],
    context: &ResolutionContext,
) -> Result<EffectiveConfiguration> {
    if layers.len() > MAX_CONFIGURATION_LAYERS {
        return Err(Rejection::TooManyEntries {
            field: FIELD_LAYERS,
            count: layers.len(),
            max: MAX_CONFIGURATION_LAYERS,
        });
    }
    context.validate()?;
    for (index, layer) in layers.iter().enumerate() {
        layer.validate()?;
        if layers[..index].iter().any(|earlier| earlier.scope_key() == layer.scope_key()) {
            return Err(Rejection::DuplicateScope);
        }
    }

    let mut applicable: Vec<&RepositoryConfiguration> =
        layers.iter().filter(|layer| context.selects(layer.scope())).collect();
    applicable.sort_by_key(|layer| layer.scope().ordering_key());

    let mut effective = EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy::default(),
        mcp_servers: Vec::new(),
    };
    for layer in applicable {
        effective.applied_scopes.push(layer.scope().clone());
        merge_rules(&mut effective.rules, layer.rules());
        merge_skills(&mut effective.skills, layer.skills());
        merge_mcp_entries(&mut effective.mcp_policy.entries, layer.mcp_policy().entries.as_slice());
        merge_mcp_servers(&mut effective.mcp_servers, layer.mcp_servers());
    }
    effective.rules.sort_by(|left, right| left.id.cmp(&right.id));
    effective.skills.sort_by(|left, right| left.id.cmp(&right.id));
    effective.mcp_policy.entries.sort_by_key(|left| left.selector());
    effective.mcp_servers.sort_by(|left, right| left.id.cmp(&right.id));
    effective.mcp_policy.validate()?;
    validate_mcp_servers(&effective.mcp_servers)?;
    Ok(effective)
}

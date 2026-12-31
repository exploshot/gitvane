use crate::preview_backend::PreviewBackend;
use crate::preview_recipe::PreviewRecipe;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::microvm::valid_egress_host_pattern;
use crate::repository_configuration::{
    ConfigurationScope, MAX_CONFIGURATION_LAYERS, McpSecretReference, ResolutionContext,
    branch_pattern_matches,
};

pub const PREVIEW_SCHEMA_VERSION: u16 = 1;
pub const MAX_PREVIEW_ADAPTER_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_PREVIEW_ADAPTER_INSTANCES: usize = 256;
pub const PREVIEW_OID_BYTES: usize = 40;
pub const MAX_PREVIEW_ID_BYTES: usize = 256;
pub const MAX_PREVIEW_PATH_BYTES: usize = 1024;
pub const MAX_PREVIEW_SOURCE_PATH_BYTES: usize = 4096;
pub const MAX_PREVIEW_COMMAND_BYTES: usize = 4096;
pub const MAX_PREVIEW_CONFIG_BYTES: usize = 64 * 1024;
pub const MAX_PREVIEW_ARGUMENTS: usize = 64;
pub const MAX_PREVIEW_REQUIREMENTS: usize = 32;
pub const MAX_PREVIEW_EGRESS_HOSTS: usize = 16;
pub const PREVIEW_TOOLCHAIN_REGISTRIES: [(&str, &[&str]); 3] = [
    ("node", &["registry.npmjs.org", "registry.yarnpkg.com"]),
    ("python", &["files.pythonhosted.org", "pypi.org"]),
    ("rust", &["index.crates.io", "static.crates.io"]),
];
pub const MAX_PREVIEW_ROUTE_BYTES: usize = 512;
pub const PREVIEW_DEFAULT_VCPUS: u8 = 2;
pub const PREVIEW_DEFAULT_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
pub const PREVIEW_DEFAULT_DISK_BYTES: u64 = 1024 * 1024 * 1024;
pub const PREVIEW_DEFAULT_MAX_PROCESSES: u32 = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuestLiveness {
    Unknown,
    ProcessIdentity(String),
    ConfirmedStopped(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewGuestLimits {
    pub vcpus: u8,
    pub memory_bytes: u64,
    pub disk_bytes: u64,
    pub max_processes: u32,
}

impl Default for PreviewGuestLimits {
    fn default() -> Self {
        Self {
            vcpus: PREVIEW_DEFAULT_VCPUS,
            memory_bytes: PREVIEW_DEFAULT_MEMORY_BYTES,
            disk_bytes: PREVIEW_DEFAULT_DISK_BYTES,
            max_processes: PREVIEW_DEFAULT_MAX_PROCESSES,
        }
    }
}
const MAX_PREVIEW_IMAGE_BYTES: usize = 256;
pub const PREVIEW_SHA256_HEX_BYTES: usize = 64;
const SPECIFICITY_REPOSITORY: u8 = 0;
const SPECIFICITY_BRANCH: u8 = 1;
const SPECIFICITY_WORKTREE: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewRejection {
    UnsupportedVersion,
    InvalidIdentity,
    InvalidRevision,
    InvalidPath,
    InvalidImage,
    MissingImage,
    InvalidCommand,
    InvalidPort,
    InvalidRoute,
    InvalidRequirement,
    InvalidEgressHost,
    Unauthorized,
    StaleRevision,
    InvalidTransition,
    InvalidConfiguration,
    ConfigurationTooLarge,
    NoProjectDetected,
    ProjectRootUnavailable,
    ExportExists,
    UnknownStartCommand,
    InvalidBackendAddress,
    InvalidBackendVariable,
}

const UNSUPPORTED_VERSION_TEXT: &str = "proposal schema version is unsupported";
const INVALID_IDENTITY_TEXT: &str = "preview identity is invalid";
const INVALID_REVISION_TEXT: &str = "preview revision is invalid";
const INVALID_PATH_TEXT: &str = "preview path is invalid";
const INVALID_IMAGE_TEXT: &str = "preview image is invalid";
const MISSING_IMAGE_TEXT: &str = "no preview image is configured";
const INVALID_COMMAND_TEXT: &str = "preview command is invalid";
const INVALID_PORT_TEXT: &str = "preview port is invalid";
const INVALID_ROUTE_TEXT: &str = "preview route is invalid";
const INVALID_REQUIREMENT_TEXT: &str = "preview requirement is invalid";
const INVALID_EGRESS_HOST_TEXT: &str = "preview egress host is invalid";
const UNAUTHORIZED_TEXT: &str = "preview proposal is not authorized";
const STALE_REVISION_TEXT: &str = "preview revision is stale";
const INVALID_TRANSITION_TEXT: &str = "preview session transition is invalid";
const INVALID_CONFIGURATION_TEXT: &str = "preview configuration is invalid";
const CONFIGURATION_TOO_LARGE_TEXT: &str = "preview configuration is too large";
const NO_PROJECT_DETECTED_TEXT: &str = "no project was detected at the preview path";
const PROJECT_ROOT_UNAVAILABLE_TEXT: &str = "preview project root is unavailable";
const EXPORT_EXISTS_TEXT: &str = "preview export already exists";
const UNKNOWN_START_COMMAND_TEXT: &str = "preview start command is unknown";
const INVALID_BACKEND_ADDRESS_TEXT: &str =
    "test backend address must be https, or http on localhost, without credentials";
const INVALID_BACKEND_VARIABLE_TEXT: &str = "test backend variable name is not allowed";

impl std::fmt::Display for PreviewRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedVersion => UNSUPPORTED_VERSION_TEXT,
            Self::InvalidIdentity => INVALID_IDENTITY_TEXT,
            Self::InvalidRevision => INVALID_REVISION_TEXT,
            Self::InvalidPath => INVALID_PATH_TEXT,
            Self::InvalidImage => INVALID_IMAGE_TEXT,
            Self::MissingImage => MISSING_IMAGE_TEXT,
            Self::InvalidCommand => INVALID_COMMAND_TEXT,
            Self::InvalidPort => INVALID_PORT_TEXT,
            Self::InvalidRoute => INVALID_ROUTE_TEXT,
            Self::InvalidRequirement => INVALID_REQUIREMENT_TEXT,
            Self::InvalidEgressHost => INVALID_EGRESS_HOST_TEXT,
            Self::Unauthorized => UNAUTHORIZED_TEXT,
            Self::StaleRevision => STALE_REVISION_TEXT,
            Self::InvalidTransition => INVALID_TRANSITION_TEXT,
            Self::InvalidConfiguration => INVALID_CONFIGURATION_TEXT,
            Self::ConfigurationTooLarge => CONFIGURATION_TOO_LARGE_TEXT,
            Self::NoProjectDetected => NO_PROJECT_DETECTED_TEXT,
            Self::ProjectRootUnavailable => PROJECT_ROOT_UNAVAILABLE_TEXT,
            Self::ExportExists => EXPORT_EXISTS_TEXT,
            Self::UnknownStartCommand => UNKNOWN_START_COMMAND_TEXT,
            Self::InvalidBackendAddress => INVALID_BACKEND_ADDRESS_TEXT,
            Self::InvalidBackendVariable => INVALID_BACKEND_VARIABLE_TEXT,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeployedPreview {
    pub address: String,
    pub host: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewAdapterCapability {
    SourceMapping,
    Focus,
    Routes,
    MultipleRoots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewAdapterBuildMode {
    DevelopmentClient,
    DevelopmentSsrHydrated,
    ProductionNoMetadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewMappingEvidence {
    RuntimeComponent,
    CompilerSourceMap,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewSourceLocation {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub evidence: PreviewMappingEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRenderedInstance {
    pub instance_id: String,
    pub source: PreviewSourceLocation,
    pub root_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRouteCandidate {
    pub route: String,
    pub source: Option<PreviewSourceLocation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewAdapterStatus {
    Absent,
    Available,
    Unsupported,
    Error,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewAdapterSnapshot {
    pub status: PreviewAdapterStatus,
    pub adapter_name: Option<String>,
    pub adapter_version: Option<String>,
    pub build_mode: Option<PreviewAdapterBuildMode>,
    pub capabilities: Vec<PreviewAdapterCapability>,
    pub instances: Vec<PreviewRenderedInstance>,
    pub route_candidates: Vec<PreviewRouteCandidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFileMappingStatus {
    Mapped,
    Unmapped,
    Unsupported,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewFileMapping {
    pub path: String,
    pub status: PreviewFileMappingStatus,
    pub rendered_instances: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewMappingSession {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub result: PreviewMappingSessionResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewMappingSessionResult {
    Available {
        #[serde(rename = "adapterStatus")]
        adapter_status: PreviewAdapterStatus,
        files: Vec<PreviewFileMapping>,
    },
    Unavailable(PreviewMappingUnavailable),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewMappingUnavailable {
    Repository,
    Initialization,
    Worktree,
    StoppedPreview,
    Session,
    RemoteSession,
    RemoteAuthorization,
    Storage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewMappingOutcome {
    Available(Vec<PreviewMappingSession>),
    Unavailable(PreviewMappingUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewIdentity {
    pub repository_identity: String,
    pub provider_repository_id: String,
    pub pull_request_id: String,
    pub revision: String,
}

impl PreviewIdentity {
    pub fn validate(&self) -> Result<(), PreviewRejection> {
        for value in
            [&self.repository_identity, &self.provider_repository_id, &self.pull_request_id]
        {
            if value.is_empty()
                || value.len() > MAX_PREVIEW_ID_BYTES
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
            {
                return Err(PreviewRejection::InvalidIdentity);
            }
        }
        if self.revision.len() != PREVIEW_OID_BYTES
            || !self
                .revision
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(PreviewRejection::InvalidRevision);
        }
        Ok(())
    }
}

pub fn preview_revision_is_current(revision: &str, head: &str, base: Option<&str>) -> bool {
    revision == head || base == Some(revision)
}

pub fn validate_preview_path(value: &str) -> Result<(), PreviewRejection> {
    if value == "." {
        return Ok(());
    }
    if value.is_empty()
        || value.len() > MAX_PREVIEW_PATH_BYTES
        || value.contains('\\')
        || value.starts_with('/')
        || value.split('/').any(|component| {
            component.is_empty()
                || component == "."
                || component == ".."
                || !component
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    {
        return Err(PreviewRejection::InvalidPath);
    }
    Ok(())
}

pub fn validate_preview_route(route: &str) -> Result<(), PreviewRejection> {
    if !route.starts_with('/')
        || route.len() > MAX_PREVIEW_ROUTE_BYTES
        || route.contains("..")
        || route.starts_with("//")
        || route.bytes().any(|byte| byte.is_ascii_control() || b"\\?#%@".contains(&byte))
    {
        return Err(PreviewRejection::InvalidRoute);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewCommand {
    pub executable: String,
    pub args: Vec<String>,
}

fn command_word(word: &str) -> String {
    let escaped = word.replace('\\', "\\\\").replace('"', "\\\"");
    let quoted = |character: char| character.is_whitespace() || character == '\'';
    if word.is_empty() || word.contains(quoted) { format!("\"{escaped}\"") } else { escaped }
}

pub fn command_words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some(open), character) if open == character => quote = None,
            (None, '"' | '\'') => {
                quote = Some(character);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => {
                let escaped = characters.next()?;
                word.get_or_insert_default().push(escaped);
            }
            (None, space) if space.is_whitespace() => words.extend(word.take()),
            (_, character) => word.get_or_insert_default().push(character),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

impl PreviewCommand {
    pub fn parse_line(line: &str) -> Result<Self, PreviewRejection> {
        let mut words = command_words(line).ok_or(PreviewRejection::InvalidCommand)?.into_iter();
        let executable = words.next().ok_or(PreviewRejection::InvalidCommand)?;
        let command = Self { executable, args: words.collect() };
        command.validate()?;
        Ok(command)
    }

    pub fn line(&self) -> String {
        std::iter::once(&self.executable)
            .chain(&self.args)
            .map(|word| command_word(word))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn validate(&self) -> Result<(), PreviewRejection> {
        if self.executable.is_empty()
            || self.executable.len() > MAX_PREVIEW_COMMAND_BYTES
            || self.executable.chars().any(char::is_control)
            || self.args.len() > MAX_PREVIEW_ARGUMENTS
            || self.args.iter().enumerate().any(|(index, argument)| {
                argument.len() > MAX_PREVIEW_COMMAND_BYTES
                    || argument.chars().any(char::is_control)
                    || crate::agent_tooling::contains_credential_assignment(argument)
                    || argument.contains("://") && argument.contains('@')
                    || index + 1 < self.args.len()
                        && crate::agent_tooling::is_credential_flag(argument)
            })
        {
            return Err(PreviewRejection::InvalidCommand);
        }
        if self.executable.contains('/') {
            let relative = if self.executable.starts_with("./") {
                &self.executable["./".len()..]
            } else {
                &self.executable
            };
            validate_preview_path(relative).map_err(|_| PreviewRejection::InvalidCommand)?;
        } else if !self
            .executable
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err(PreviewRejection::InvalidCommand);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewReadiness {
    pub port: u16,
    pub route: String,
}

impl PreviewReadiness {
    pub fn validate(&self) -> Result<(), PreviewRejection> {
        if self.port == 0 {
            return Err(PreviewRejection::InvalidPort);
        }
        validate_preview_route(&self.route)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewCapabilities {
    pub browser: bool,
    pub screenshots: bool,
    pub interaction: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRequirement {
    pub name: String,
    pub seed_data: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewProposal {
    pub schema_version: u16,
    pub project_root: String,
    pub image: String,
    pub toolchain: String,
    pub install: PreviewCommand,
    pub start: PreviewCommand,
    pub readiness: PreviewReadiness,
    pub capabilities: PreviewCapabilities,
    pub requirements: Vec<PreviewRequirement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub egress_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<PreviewBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<PreviewRecipe>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewConfigurationEdit {
    pub install: Option<PreviewCommand>,
    pub start: Option<PreviewCommand>,
    pub port: Option<u16>,
    pub environment: Option<Vec<String>>,
    pub backend: Option<Option<PreviewBackend>>,
}

impl PreviewConfigurationEdit {
    pub fn changes_file(&self) -> bool {
        self.install.is_some()
            || self.start.is_some()
            || self.port.is_some()
            || self.environment.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewProposalLayer {
    pub scope: ConfigurationScope,
    pub proposal: PreviewProposal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewConfigurationSource {
    File,
    Detected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewConfigurationDraft {
    pub source: PreviewConfigurationSource,
    pub context: ResolutionContext,
    pub layers: Vec<PreviewProposalLayer>,
    pub proposal: PreviewProposal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewConfigurationOutcome {
    Draft(Box<PreviewConfigurationDraft>),
    Rejected(PreviewRejection),
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewExportOutcome {
    Exported,
    Rejected(PreviewRejection),
    Unavailable(PreviewUnavailable),
}

pub fn resolve_preview_proposal(
    layers: &[PreviewProposalLayer],
    context: &ResolutionContext,
) -> Result<Option<PreviewProposal>, PreviewRejection> {
    Ok(applicable_preview_layer(layers, context)?.map(|index| layers[index].proposal.clone()))
}

pub fn applicable_preview_layer(
    layers: &[PreviewProposalLayer],
    context: &ResolutionContext,
) -> Result<Option<usize>, PreviewRejection> {
    if layers.len() > MAX_CONFIGURATION_LAYERS || context.validate().is_err() {
        return Err(PreviewRejection::InvalidRequirement);
    }
    for (index, layer) in layers.iter().enumerate() {
        layer.scope.validate().map_err(|_| PreviewRejection::InvalidRequirement)?;
        layer.proposal.validate()?;
        if layers[..index].iter().any(|prior| prior.scope.scope_key() == layer.scope.scope_key()) {
            return Err(PreviewRejection::InvalidRequirement);
        }
    }
    let applicable = layers.iter().enumerate().filter(|(_, layer)| match &layer.scope {
        ConfigurationScope::Repository => true,
        ConfigurationScope::BranchPattern { pattern } => context
            .branch_name
            .as_deref()
            .is_some_and(|branch| branch_pattern_matches(pattern, branch)),
        ConfigurationScope::Worktree { worktree_identity } => {
            context.worktree_identity.as_deref() == Some(worktree_identity.as_str())
        }
    });
    let most_specific = applicable.max_by_key(|(_, layer)| match &layer.scope {
        ConfigurationScope::Repository => (SPECIFICITY_REPOSITORY, 0, String::new()),
        ConfigurationScope::BranchPattern { pattern } => (
            SPECIFICITY_BRANCH,
            pattern.bytes().take_while(|byte| *byte != b'*').count(),
            pattern.clone(),
        ),
        ConfigurationScope::Worktree { worktree_identity } => {
            (SPECIFICITY_WORKTREE, worktree_identity.len(), worktree_identity.clone())
        }
    });
    Ok(most_specific.map(|(index, _)| index))
}

impl PreviewProposal {
    pub fn unlisted_hosts(&self) -> Vec<String> {
        self.egress_hosts
            .iter()
            .filter(|host| {
                !PREVIEW_TOOLCHAIN_REGISTRIES
                    .iter()
                    .any(|(_, registries)| registries.contains(&host.as_str()))
            })
            .cloned()
            .collect()
    }

    pub fn digest(&self) -> Result<String, PreviewRejection> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| PreviewRejection::InvalidCommand)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn validate(&self) -> Result<(), PreviewRejection> {
        if self.schema_version != PREVIEW_SCHEMA_VERSION {
            return Err(PreviewRejection::UnsupportedVersion);
        }
        validate_preview_path(&self.project_root)?;
        if self.image.len() > MAX_PREVIEW_IMAGE_BYTES
            || !self.image.starts_with("sha256:")
            || self.image.len() != "sha256:".len() + PREVIEW_SHA256_HEX_BYTES
            || !self.image["sha256:".len()..]
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(PreviewRejection::InvalidImage);
        }
        if self.toolchain.is_empty()
            || self.toolchain.len() > MAX_PREVIEW_ID_BYTES
            || !self
                .toolchain
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err(PreviewRejection::InvalidImage);
        }
        self.install.validate()?;
        self.start.validate()?;
        self.readiness.validate()?;
        if let Some(backend) = &self.backend {
            backend.validate()?;
        }
        if self.recipe.as_ref().is_some_and(|recipe| !recipe.is_valid()) {
            return Err(PreviewRejection::InvalidConfiguration);
        }
        if self.egress_hosts.len() > MAX_PREVIEW_EGRESS_HOSTS
            || !self.egress_hosts.iter().all(|host| valid_egress_host_pattern(host))
            || !self.egress_hosts.is_sorted_by(|left, right| left < right)
        {
            return Err(PreviewRejection::InvalidEgressHost);
        }
        if self.requirements.len() > MAX_PREVIEW_REQUIREMENTS {
            return Err(PreviewRejection::InvalidRequirement);
        }
        for (index, requirement) in self.requirements.iter().enumerate() {
            if requirement.name.is_empty()
                || requirement.name.len() > MAX_PREVIEW_ID_BYTES
                || !requirement
                    .name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                || self.requirements[..index].iter().any(|prior| prior.name == requirement.name)
            {
                return Err(PreviewRejection::InvalidRequirement);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewLocalAuthorization {
    pub proposal_sha256: String,
    pub secret_refs: Vec<McpSecretReference>,
    pub allowed_requirements: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewApproval {
    Configuration,
    Hosts,
}

impl PreviewLocalAuthorization {
    pub fn allows_hosts(&self, proposal: &PreviewProposal) -> bool {
        self.allowed_hosts == proposal.unlisted_hosts()
    }

    pub fn validate(&self, proposal: &PreviewProposal) -> Result<(), PreviewRejection> {
        if self.proposal_sha256.len() != PREVIEW_SHA256_HEX_BYTES
            || !self
                .proposal_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || self.secret_refs.len() > MAX_PREVIEW_REQUIREMENTS
            || self.allowed_requirements.len() > MAX_PREVIEW_REQUIREMENTS
            || self.allowed_requirements.iter().any(|name| {
                !proposal.requirements.iter().any(|requirement| &requirement.name == name)
            })
            || self
                .allowed_requirements
                .iter()
                .enumerate()
                .any(|(index, name)| self.allowed_requirements[..index].contains(name))
            || self
                .secret_refs
                .iter()
                .enumerate()
                .any(|(index, reference)| self.secret_refs[..index].contains(reference))
            || !self.allowed_hosts.is_empty() && !self.allows_hosts(proposal)
            || self.proposal_sha256 != proposal.digest()?
        {
            return Err(PreviewRejection::Unauthorized);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewSettings {
    pub identity: PreviewIdentity,
    pub proposal: PreviewProposal,
    pub proposal_sha256: String,
    pub local_authorization: Option<PreviewLocalAuthorization>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartPreviewRequest {
    pub repository_path: String,
    pub identity: PreviewIdentity,
}

impl StartPreviewRequest {
    pub fn validate(&self) -> Result<(), PreviewRejection> {
        self.identity.validate()?;
        if !std::path::Path::new(&self.repository_path).is_absolute()
            || self.repository_path.len() > MAX_PREVIEW_SOURCE_PATH_BYTES
            || self.repository_path.chars().any(char::is_control)
            || self
                .repository_path
                .split('/')
                .skip(1)
                .any(|component| component.is_empty() || component == "." || component == "..")
        {
            return Err(PreviewRejection::InvalidPath);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewUnavailable {
    Repository,
    ProjectRoot,
    PullRequest,
    Revision,
    Configuration,
    Authorization,
    Capacity,
    Session,
    Workspace,
    #[serde(rename = "guest")]
    GuestRuntime,
    GuestCommand,
    Storage,
    Kvm,
    UserNamespaces,
    AppArmor,
    Entitlement,
    ScratchDisk,
    GuestImage,
    GuestImageInvalid,
    Sidecars,
    Isolation,
    Hypervisor,
    Running,
    StartCommand,
    ServiceImages,
    ServiceGuestImage,
    ServiceScriptImage,
    ServiceMemory,
    ServicesRunning,
}

impl PreviewUnavailable {
    pub fn is_image(self) -> bool {
        matches!(self, Self::GuestImage | Self::GuestImageInvalid)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewRouteAvailability {
    Available,
    NotFoundByProbe,
    Unknown,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRouteSession {
    pub session_id: String,
    pub availability: PreviewRouteAvailability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewRouteReport {
    pub path: String,
    pub sessions: Vec<PreviewRouteSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewStartOutcome {
    Session(PreviewSession),
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewSettingsOutcome {
    Settings(Box<PreviewSettings>),
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewIdentityOutcome {
    Identity(PreviewIdentity),
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewComparisonIdentities {
    pub before: PreviewIdentityOutcome,
    pub after: PreviewIdentityOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewComparisonIdentityOutcome {
    Comparison(Box<PreviewComparisonIdentities>),
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewComparisonSide {
    pub identity: PreviewIdentityOutcome,
    pub settings: Option<PreviewSettingsOutcome>,
    pub configuration_sha256: Option<String>,
    pub session: Option<PreviewStartOutcome>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewComparison {
    pub before: PreviewComparisonSide,
    pub after: PreviewComparisonSide,
    pub on_demand: bool,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewComparisonOutcome {
    Comparison(Box<PreviewComparison>),
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum PreviewSessionOutcome {
    Session(PreviewSession),
    Absent,
    Unavailable(PreviewUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewTeardownSession {
    pub session_id: String,
    pub outcome: PreviewSessionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewTeardownReport {
    pub sessions: Vec<PreviewTeardownSession>,
}

impl PreviewSettings {
    pub fn pending_approval(&self) -> Option<PreviewApproval> {
        match self
            .local_authorization
            .as_ref()
            .filter(|authorization| authorization.proposal_sha256 == self.proposal_sha256)
        {
            None => Some(PreviewApproval::Configuration),
            Some(authorization) if authorization.allows_hosts(&self.proposal) => None,
            Some(_) => Some(PreviewApproval::Hosts),
        }
    }

    pub fn validate(&self) -> Result<(), PreviewRejection> {
        self.identity.validate()?;
        self.proposal.validate()?;
        if let Some(authorization) = &self.local_authorization {
            authorization.validate(&self.proposal)?;
        }
        if self.proposal_sha256 != self.proposal.digest()? {
            return Err(PreviewRejection::InvalidConfiguration);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewPhase {
    Preparing,
    BuildingServices,
    Installing,
    Starting,
    Running,
    Ready,
    Failed,
    Stopping,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewStopReason {
    Cancelled,
    Superseded,
    Disconnected,
    Restarted,
    Completed,
    CleanupFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewConnection {
    Connected,
    Reconnecting,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFailure {
    Workspace,
    Install,
    Start,
    Readiness,
    Guest,
    Cleanup,
    Unknown,
    TimeLimit,
    Service,
    Port,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewSession {
    pub identity: PreviewIdentity,
    pub generation: u64,
    pub phase: PreviewPhase,
    pub connection: PreviewConnection,
    pub failure: Option<PreviewFailure>,
    pub stop_reason: Option<PreviewStopReason>,
    pub cleanup_error: bool,
    pub endpoint: Option<String>,
    pub logs: Vec<u8>,
    pub dropped_log_bytes: u64,
    pub guest_running: Option<bool>,
    pub snapshot_residue: Option<bool>,
}

impl PreviewSession {
    pub fn transition(&mut self, next: PreviewPhase) -> Result<(), PreviewRejection> {
        use PreviewPhase::*;
        if !matches!(
            (self.phase, next),
            (Preparing, BuildingServices | Installing | Starting | Failed | Stopping)
                | (BuildingServices, Starting | Failed | Stopping)
                | (Installing, Starting | Failed | Stopping)
                | (Starting, Running | Ready | Failed | Stopping)
                | (Running, Failed | Stopping)
                | (Ready, Failed | Stopping)
                | (Failed, Stopping)
                | (Stopping, Stopped | Failed)
        ) {
            return Err(PreviewRejection::InvalidTransition);
        }
        self.phase = next;
        if matches!(next, PreviewPhase::Running | PreviewPhase::Ready) {
            self.connection = PreviewConnection::Connected;
        } else {
            self.connection = PreviewConnection::Disconnected;
            self.endpoint = None;
        }
        if next == PreviewPhase::Failed && self.failure.is_none() {
            self.failure = Some(PreviewFailure::Unknown);
        }
        Ok(())
    }
}

pub struct PreviewStartAuthorization {
    identity: PreviewIdentity,
}

impl PreviewStartAuthorization {
    pub fn reviewer_action(identity: PreviewIdentity) -> Result<Self, PreviewRejection> {
        identity.validate()?;
        Ok(Self { identity })
    }

    pub fn identity(&self) -> &PreviewIdentity {
        &self.identity
    }
}

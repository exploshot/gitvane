use crate::daemon_artifact::{
    DaemonArtifactManifest, DaemonArtifactTarget, valid_sha256_hex, valid_version,
};
use crate::remote_connect::{USER_BYTES, ssh_label, valid_ssh_host};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::RemoteConnectError as Error;

pub const REMOTE_CONSENT_SCHEMA_VERSION: u16 = 1;
pub const MAX_REMOTE_CONSENT_ARTIFACTS: usize = 3;
pub const REMOTE_CONSENT_RESOURCE_PATHS: [&str; 6] = [
    "guest-image/kernel",
    "guest-image/rootfs.squashfs",
    "guest-image/manifest.json",
    "sidecars/cloud-hypervisor",
    "sidecars/virtiofsd",
    "sidecars/manifest.json",
];
pub const MAX_REMOTE_CONSENT_RESOURCES: usize = REMOTE_CONSENT_RESOURCE_PATHS.len();
pub const MAX_REMOTE_CONSENT_KEY_BYTES: usize = 512;
pub const MAX_REMOTE_CONSENT_HOST_KEYS: usize = 4;
const HOST_KEY_DIGEST_PREFIX: &str = "SHA256:";
const HOST_KEY_DIGEST_CHARS: usize = 43;
pub const REMOTE_CONSENT_STAGING_PATH: &str = "~/.gitvane-stage-<32 hex characters>";
pub const REMOTE_CONSENT_EXECUTABLE_NAME: &str = "gitvane-daemon";
pub const LINUX_RUNTIME_ROOT: &str = "/tmp";
pub const MACOS_RUNTIME_ROOT: &str = "/private/tmp";
const CONSENT_KEY_SCHEME: &str = "ssh";
const CONSENT_KEY_SEPARATOR: char = '|';
const PROXY_COMMAND_BYTES: usize = 2048;
const RUNS_AS_INVOKING_SSH_USER: bool = true;
const STAGING_REMOVED_AFTER_LAUNCH: bool = true;
const STAGING_MAY_REMAIN_AFTER_INTERRUPTED_UPLOAD: bool = true;

type Result<T> = std::result::Result<T, Error>;

fn invalid(field: &'static str) -> Error {
    Error::InvalidIntent { field }
}

fn consent_key(
    host: &str,
    user: Option<&str>,
    port: u16,
    proxy_command: Option<&str>,
    proxy_jump: Option<&str>,
) -> String {
    let scheme = CONSENT_KEY_SCHEME;
    let separator = CONSENT_KEY_SEPARATOR;
    let base = match user {
        Some(user) => format!("{scheme}{separator}{host}{separator}{user}{separator}{port}"),
        None => format!("{scheme}{separator}{host}{separator}{separator}{port}"),
    };
    match (proxy_command, proxy_jump) {
        (None, None) => base,
        (command, jump) => {
            let mut hash = Sha256::new();
            if let Some(command) = command {
                hash.update(command.as_bytes());
            }
            hash.update([0]);
            if let Some(jump) = jump {
                hash.update(jump.as_bytes());
            }
            let digest = hash.finalize();
            format!("{base}{separator}{digest:x}")
        }
    }
}

fn valid_destination(
    host: &str,
    user: Option<&str>,
    port: u16,
    proxy_command: Option<&str>,
    proxy_jump: Option<&str>,
) -> Result<()> {
    if !valid_ssh_host(host) {
        return Err(invalid("host"));
    }
    if user.is_some_and(|user| !ssh_label(user, USER_BYTES)) {
        return Err(invalid("user"));
    }
    if proxy_command.is_some_and(|command| {
        command.len() > PROXY_COMMAND_BYTES || command.chars().any(char::is_control)
    }) {
        return Err(invalid("proxyCommand"));
    }
    if proxy_jump
        .is_some_and(|jump| jump.len() > PROXY_COMMAND_BYTES || jump.chars().any(char::is_control))
    {
        return Err(invalid("proxyJump"));
    }
    if consent_key(host, user, port, proxy_command, proxy_jump).len() > MAX_REMOTE_CONSENT_KEY_BYTES
    {
        return Err(invalid("host"));
    }
    Ok(())
}

pub fn valid_host_key_fingerprint(fingerprint: &str) -> bool {
    fingerprint.strip_prefix(HOST_KEY_DIGEST_PREFIX).is_some_and(|digest| {
        digest.len() == HOST_KEY_DIGEST_CHARS
            && digest.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+/".contains(&byte))
    })
}

fn validate_host_keys(host_keys: &[String]) -> Result<()> {
    if host_keys.len() > MAX_REMOTE_CONSENT_HOST_KEYS
        || !host_keys.iter().all(|key| valid_host_key_fingerprint(key))
    {
        return Err(invalid("hostKeys"));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "WireDeploymentTarget")]
pub struct RemoteDeploymentTarget {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy_jump: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireDeploymentTarget {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    #[serde(default)]
    proxy_command: Option<String>,
    #[serde(default)]
    proxy_jump: Option<String>,
}
impl TryFrom<WireDeploymentTarget> for RemoteDeploymentTarget {
    type Error = Error;
    fn try_from(wire: WireDeploymentTarget) -> Result<Self> {
        if wire.schema_version != REMOTE_CONSENT_SCHEMA_VERSION {
            return Err(invalid("schemaVersion"));
        }
        valid_destination(
            &wire.host,
            wire.user.as_deref(),
            wire.port,
            wire.proxy_command.as_deref(),
            wire.proxy_jump.as_deref(),
        )?;
        Ok(Self {
            schema_version: wire.schema_version,
            host: wire.host,
            user: wire.user,
            port: wire.port,
            proxy_command: wire.proxy_command,
            proxy_jump: wire.proxy_jump,
        })
    }
}
impl RemoteDeploymentTarget {
    pub fn new(host: String, user: Option<String>, port: u16) -> Result<Self> {
        Self::try_from(WireDeploymentTarget {
            schema_version: REMOTE_CONSENT_SCHEMA_VERSION,
            host,
            user,
            port,
            proxy_command: None,
            proxy_jump: None,
        })
    }
    pub fn with_proxy_command(mut self, command: Option<String>) -> Result<Self> {
        valid_destination(
            &self.host,
            self.user.as_deref(),
            self.port,
            command.as_deref(),
            self.proxy_jump.as_deref(),
        )?;
        self.proxy_command = command;
        Ok(self)
    }
    pub fn proxy_command(&self) -> Option<&str> {
        self.proxy_command.as_deref()
    }
    pub fn with_proxy_jump(mut self, jump: Option<String>) -> Result<Self> {
        valid_destination(
            &self.host,
            self.user.as_deref(),
            self.port,
            self.proxy_command.as_deref(),
            jump.as_deref(),
        )?;
        self.proxy_jump = jump;
        Ok(self)
    }
    pub fn proxy_jump(&self) -> Option<&str> {
        self.proxy_jump.as_deref()
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn consent_key(&self) -> String {
        consent_key(
            &self.host,
            self.user.as_deref(),
            self.port,
            self.proxy_command.as_deref(),
            self.proxy_jump.as_deref(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteConsentArtifact {
    pub target: DaemonArtifactTarget,
    pub binary_version: String,
    pub protocol_version: u16,
    pub sha256: String,
    pub byte_length: u64,
}
impl RemoteConsentArtifact {
    pub fn from_manifest(manifest: &DaemonArtifactManifest) -> Result<Self> {
        let artifact = Self {
            target: manifest.target(),
            binary_version: manifest.binary_version().to_owned(),
            protocol_version: manifest.protocol_version(),
            sha256: manifest.sha256().to_owned(),
            byte_length: manifest.byte_length(),
        };
        artifact.validate()?;
        Ok(artifact)
    }
    pub fn validate(&self) -> Result<()> {
        if !valid_version(&self.binary_version) {
            return Err(invalid("artifact.binaryVersion"));
        }
        if !valid_sha256_hex(&self.sha256) {
            return Err(invalid("artifact.sha256"));
        }
        if self.byte_length == 0 {
            return Err(invalid("artifact.byteLength"));
        }
        Ok(())
    }
}

fn validate_artifacts(artifacts: &[RemoteConsentArtifact]) -> Result<()> {
    if artifacts.is_empty() || artifacts.len() > MAX_REMOTE_CONSENT_ARTIFACTS {
        return Err(invalid("artifacts"));
    }
    for (index, artifact) in artifacts.iter().enumerate() {
        artifact.validate()?;
        if artifacts[..index].iter().any(|earlier| earlier.target == artifact.target) {
            return Err(invalid("artifacts"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteConsentResource {
    pub path: String,
    pub sha256: String,
    pub byte_length: u64,
}

impl RemoteConsentResource {
    pub fn validate(&self) -> Result<()> {
        if !REMOTE_CONSENT_RESOURCE_PATHS.contains(&self.path.as_str()) {
            return Err(invalid("resources.path"));
        }
        if !valid_sha256_hex(&self.sha256) || self.byte_length == 0 {
            return Err(invalid("resources.digest"));
        }
        Ok(())
    }
}

fn validate_resources(resources: &[RemoteConsentResource]) -> Result<()> {
    if resources.len() > MAX_REMOTE_CONSENT_RESOURCES {
        return Err(invalid("resources"));
    }
    for (index, resource) in resources.iter().enumerate() {
        resource.validate()?;
        if resources[..index].iter().any(|earlier| earlier.path == resource.path) {
            return Err(invalid("resources"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceBundleStatus {
    #[default]
    Unknown,
    Missing,
    FailedVerification,
    Available,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteDeploymentConsentRequest {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    proxy_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proxy_jump: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    host_keys: Vec<String>,
    remote_staging_path: String,
    remote_executable_name: String,
    remote_runtime_path: Option<String>,
    artifacts: Vec<RemoteConsentArtifact>,
    resources: Vec<RemoteConsentResource>,
    #[serde(default)]
    resource_bundle_status: ResourceBundleStatus,
    runs_as_invoking_ssh_user: bool,
    staging_removed_after_launch: bool,
    staging_may_remain_after_interrupted_upload: bool,
}
impl RemoteDeploymentConsentRequest {
    pub fn for_discovered_host(
        mut self,
        host_target: DaemonArtifactTarget,
        uid: u32,
        runtime_base: &str,
    ) -> Result<Self> {
        if !self.artifacts.iter().any(|artifact| artifact.target == host_target) {
            return Err(invalid("artifacts"));
        }
        self.artifacts.retain(|artifact| artifact.target == host_target);
        let root = match host_target {
            DaemonArtifactTarget::Aarch64UnknownLinuxMusl
            | DaemonArtifactTarget::X86_64UnknownLinuxMusl => LINUX_RUNTIME_ROOT,
            DaemonArtifactTarget::Aarch64AppleDarwin => MACOS_RUNTIME_ROOT,
        };
        let expected = format!("{root}/gv-{uid}");
        if runtime_base != expected {
            return Err(invalid("remoteRuntimePath"));
        }
        self.remote_runtime_path = Some(expected);
        Ok(self)
    }

    pub fn new(
        target: RemoteDeploymentTarget,
        artifacts: Vec<RemoteConsentArtifact>,
    ) -> Result<Self> {
        validate_artifacts(&artifacts)?;
        Ok(Self {
            schema_version: REMOTE_CONSENT_SCHEMA_VERSION,
            host: target.host,
            user: target.user,
            port: target.port,
            proxy_command: target.proxy_command,
            proxy_jump: target.proxy_jump,
            host_keys: Vec::new(),
            remote_staging_path: REMOTE_CONSENT_STAGING_PATH.to_owned(),
            remote_executable_name: REMOTE_CONSENT_EXECUTABLE_NAME.to_owned(),
            remote_runtime_path: None,
            artifacts,
            resources: Vec::new(),
            resource_bundle_status: ResourceBundleStatus::Unknown,
            runs_as_invoking_ssh_user: RUNS_AS_INVOKING_SSH_USER,
            staging_removed_after_launch: STAGING_REMOVED_AFTER_LAUNCH,
            staging_may_remain_after_interrupted_upload:
                STAGING_MAY_REMAIN_AFTER_INTERRUPTED_UPLOAD,
        })
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn proxy_command(&self) -> Option<&str> {
        self.proxy_command.as_deref()
    }
    pub fn proxy_jump(&self) -> Option<&str> {
        self.proxy_jump.as_deref()
    }
    pub fn host_keys(&self) -> &[String] {
        &self.host_keys
    }
    pub fn with_host_keys(mut self, host_keys: Vec<String>) -> Result<Self> {
        validate_host_keys(&host_keys)?;
        self.host_keys = host_keys;
        Ok(self)
    }
    pub fn artifacts(&self) -> &[RemoteConsentArtifact] {
        &self.artifacts
    }
    pub fn resources(&self) -> &[RemoteConsentResource] {
        &self.resources
    }
    pub fn resource_bundle_status(&self) -> ResourceBundleStatus {
        self.resource_bundle_status
    }
    pub fn with_resource_bundle_status(mut self, status: ResourceBundleStatus) -> Self {
        self.resource_bundle_status = status;
        self
    }
    pub fn with_resources(mut self, resources: Vec<RemoteConsentResource>) -> Result<Self> {
        validate_resources(&resources)?;
        self.resources = resources;
        Ok(self)
    }
    pub fn staging_removed_after_launch(&self) -> bool {
        self.staging_removed_after_launch
    }
    pub fn staging_may_remain_after_interrupted_upload(&self) -> bool {
        self.staging_may_remain_after_interrupted_upload
    }
    pub fn remote_staging_path(&self) -> &str {
        &self.remote_staging_path
    }
    pub fn consent_key(&self) -> String {
        consent_key(
            &self.host,
            self.user.as_deref(),
            self.port,
            self.proxy_command.as_deref(),
            self.proxy_jump.as_deref(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteDeploymentConsentGrant {
    pub schema_version: u16,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_keys: Vec<String>,
    pub artifacts: Vec<RemoteConsentArtifact>,
    #[serde(default)]
    pub resources: Vec<RemoteConsentResource>,
    pub granted_at_unix_seconds: i64,
}
impl RemoteDeploymentConsentGrant {
    pub fn approve(
        request: &RemoteDeploymentConsentRequest,
        granted_at_unix_seconds: i64,
    ) -> Result<Self> {
        let grant = Self {
            schema_version: REMOTE_CONSENT_SCHEMA_VERSION,
            host: request.host.clone(),
            user: request.user.clone(),
            port: request.port,
            proxy_command: request.proxy_command.clone(),
            proxy_jump: request.proxy_jump.clone(),
            host_keys: request.host_keys.clone(),
            artifacts: request.artifacts.clone(),
            resources: request.resources.clone(),
            granted_at_unix_seconds,
        };
        grant.validate()?;
        Ok(grant)
    }
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != REMOTE_CONSENT_SCHEMA_VERSION {
            return Err(invalid("schemaVersion"));
        }
        valid_destination(
            &self.host,
            self.user.as_deref(),
            self.port,
            self.proxy_command.as_deref(),
            self.proxy_jump.as_deref(),
        )?;
        validate_host_keys(&self.host_keys)?;
        validate_artifacts(&self.artifacts)?;
        validate_resources(&self.resources)?;
        if self.granted_at_unix_seconds <= 0 {
            return Err(invalid("grantedAtUnixSeconds"));
        }
        Ok(())
    }
    pub fn consent_key(&self) -> String {
        consent_key(
            &self.host,
            self.user.as_deref(),
            self.port,
            self.proxy_command.as_deref(),
            self.proxy_jump.as_deref(),
        )
    }
    pub fn authorizes(&self, request: &RemoteDeploymentConsentRequest) -> bool {
        if self.validate().is_err()
            || validate_artifacts(&request.artifacts).is_err()
            || validate_resources(&request.resources).is_err()
        {
            return false;
        }
        if self.host != request.host
            || self.user != request.user
            || self.port != request.port
            || self.proxy_command != request.proxy_command
            || self.proxy_jump != request.proxy_jump
            || self.host_keys != request.host_keys
        {
            return false;
        }
        request
            .artifacts
            .iter()
            .all(|offered| self.artifacts.iter().any(|approved| approved == offered))
            && request
                .resources
                .iter()
                .all(|offered| self.resources.iter().any(|approved| approved == offered))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeploymentConsentList {
    pub schema_version: u16,
    pub grants: Vec<RemoteDeploymentConsentGrant>,
    pub unreadable_count: usize,
}
impl RemoteDeploymentConsentList {
    pub fn new(grants: Vec<RemoteDeploymentConsentGrant>, unreadable_count: usize) -> Self {
        Self { schema_version: REMOTE_CONSENT_SCHEMA_VERSION, grants, unreadable_count }
    }
}

use crate::daemon_artifact::{decode_daemon_artifact_manifest, DaemonArtifactManifest};
use crate::remote_protocol::ProtocolText;
use serde::{Deserialize, Serialize};
use shared_errors::DaemonBootstrapError;
use std::collections::BTreeSet;

pub const DAEMON_BOOTSTRAP_SCHEMA_VERSION: u16 = 1;
pub const MAX_BOOTSTRAP_REQUEST_BYTES: usize = 32 * 1024;
pub const MAX_BOOTSTRAP_RECEIPT_BYTES: usize = 4096;
pub const BOOTSTRAP_TOKEN_BYTES: usize = 32;
pub const MAX_BOOTSTRAP_FRAME_BYTES: usize =
    4 + MAX_BOOTSTRAP_REQUEST_BYTES + BOOTSTRAP_TOKEN_BYTES;
const MAX_REPOSITORIES: usize = 64;
const MAX_PATH_BYTES: usize = 4096;
const MAX_CONFIG_BYTES: usize = 32 * 1024;
const MAX_SOCKET_BYTES: usize = 103;
const SESSION_HEX_BYTES: usize = 32;
const CONFIG_VERSION: u16 = 1;
const SOCKET_NAME: &str = "gitvane.sock";
const PREPARED: &str = "prepared";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapRepository {
    label: ProtocolText,
    path: String,
}

impl BootstrapRepository {
    pub fn label(&self) -> &ProtocolText {
        &self.label
    }
    pub fn path(&self) -> &str {
        &self.path
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestWire {
    schema_version: u16,
    managed_home: String,
    runtime_base: String,
    session_id: String,
    artifact_manifest_json: String,
    repositories: Vec<BootstrapRepository>,
}

#[derive(Debug)]
pub struct DaemonBootstrapRequest {
    wire: RequestWire,
    artifact: DaemonArtifactManifest,
    config: Vec<u8>,
}

impl DaemonBootstrapRequest {
    pub fn managed_home(&self) -> &str {
        &self.wire.managed_home
    }
    pub fn runtime_base(&self) -> &str {
        &self.wire.runtime_base
    }
    pub fn session_id(&self) -> &str {
        &self.wire.session_id
    }
    pub fn artifact(&self) -> &DaemonArtifactManifest {
        &self.artifact
    }
    pub fn repositories(&self) -> &[BootstrapRepository] {
        &self.wire.repositories
    }
    pub fn runtime_config_json(&self) -> &[u8] {
        &self.config
    }
    pub fn executable_path(&self) -> String {
        format!("{}/.gitvane/bin/{}/gitvane-daemon", self.managed_home(), self.artifact.sha256())
    }
    pub fn runtime_directory(&self) -> String {
        format!("{}/gv-{}", self.runtime_base(), self.session_id())
    }
    pub fn socket_path(&self) -> String {
        format!("{}/{SOCKET_NAME}", self.runtime_directory())
    }
}

pub struct BootstrapToken([u8; BOOTSTRAP_TOKEN_BYTES]);
impl BootstrapToken {
    pub fn from_bytes(bytes: [u8; BOOTSTRAP_TOKEN_BYTES]) -> Self {
        Self(bytes)
    }
    pub fn as_bytes(&self) -> &[u8; BOOTSTRAP_TOKEN_BYTES] {
        &self.0
    }
}

pub struct DaemonBootstrapEnvelope {
    request: DaemonBootstrapRequest,
    token: BootstrapToken,
}
impl DaemonBootstrapEnvelope {
    pub fn into_parts(self) -> (DaemonBootstrapRequest, BootstrapToken) {
        (self.request, self.token)
    }
}

pub struct DaemonBootstrapFrame(Vec<u8>);
impl DaemonBootstrapFrame {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub fn decode_bootstrap_request(
    bytes: &[u8],
    expected_version: &str,
) -> Result<DaemonBootstrapRequest, DaemonBootstrapError> {
    if bytes.len() > MAX_BOOTSTRAP_REQUEST_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    let wire: RequestWire =
        serde_json::from_slice(bytes).map_err(|_| DaemonBootstrapError::InvalidMessage)?;
    if wire.schema_version != DAEMON_BOOTSTRAP_SCHEMA_VERSION {
        return Err(DaemonBootstrapError::UnsupportedSchema);
    }
    if !safe_path(&wire.managed_home)
        || !safe_path(&wire.runtime_base)
        || wire.session_id.len() != SESSION_HEX_BYTES
        || !lower_hex(&wire.session_id)
    {
        return Err(DaemonBootstrapError::InvalidPath);
    }
    if wire.repositories.is_empty() || wire.repositories.len() > MAX_REPOSITORIES {
        return Err(DaemonBootstrapError::InvalidRepositories);
    }
    let mut unique = BTreeSet::new();
    for repository in &wire.repositories {
        if !safe_path(&repository.path) || !unique.insert(repository.path.as_str()) {
            return Err(DaemonBootstrapError::InvalidRepositories);
        }
    }
    let artifact =
        decode_daemon_artifact_manifest(wire.artifact_manifest_json.as_bytes(), expected_version)?;
    let config = serde_json::to_vec(
        &serde_json::json!({"version": CONFIG_VERSION, "repositories": wire.repositories}),
    )
    .map_err(|_| DaemonBootstrapError::InvalidMessage)?;
    if config.len() > MAX_CONFIG_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    let request = DaemonBootstrapRequest { wire, artifact, config };
    if request.socket_path().len() > MAX_SOCKET_BYTES {
        return Err(DaemonBootstrapError::SocketPathTooLong);
    }
    if request.executable_path().len() > MAX_PATH_BYTES {
        return Err(DaemonBootstrapError::InvalidPath);
    }
    encode_bootstrap_receipt(&DaemonBootstrapReceipt::prepared(
        &request,
        BootstrapInstallDisposition::Installed,
    ))?;
    Ok(request)
}

pub fn encode_bootstrap_frame(
    request: &DaemonBootstrapRequest,
    token: &BootstrapToken,
) -> Result<DaemonBootstrapFrame, DaemonBootstrapError> {
    let json =
        serde_json::to_vec(&request.wire).map_err(|_| DaemonBootstrapError::InvalidMessage)?;
    if json.len() > MAX_BOOTSTRAP_REQUEST_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    let length = u32::try_from(json.len()).map_err(|_| DaemonBootstrapError::InputTooLarge)?;
    let mut frame = Vec::with_capacity(4 + json.len() + BOOTSTRAP_TOKEN_BYTES);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&json);
    frame.extend_from_slice(token.as_bytes());
    Ok(DaemonBootstrapFrame(frame))
}

pub fn decode_bootstrap_frame(
    bytes: &[u8],
    expected_version: &str,
) -> Result<DaemonBootstrapEnvelope, DaemonBootstrapError> {
    if bytes.len() > MAX_BOOTSTRAP_FRAME_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    let header: [u8; 4] = bytes
        .get(..4)
        .ok_or(DaemonBootstrapError::InvalidFrame)?
        .try_into()
        .map_err(|_| DaemonBootstrapError::InvalidFrame)?;
    let length = usize::try_from(u32::from_be_bytes(header))
        .map_err(|_| DaemonBootstrapError::InputTooLarge)?;
    if length > MAX_BOOTSTRAP_REQUEST_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    let end = 4 + length;
    if bytes.len() != end + BOOTSTRAP_TOKEN_BYTES {
        return Err(DaemonBootstrapError::InvalidFrame);
    }
    let request = decode_bootstrap_request(&bytes[4..end], expected_version)?;
    let token: [u8; BOOTSTRAP_TOKEN_BYTES] =
        bytes[end..].try_into().map_err(|_| DaemonBootstrapError::InvalidFrame)?;
    Ok(DaemonBootstrapEnvelope { request, token: BootstrapToken(token) })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BootstrapInstallDisposition {
    Installed,
    Reused,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReceiptWire {
    schema_version: u16,
    state: String,
    session_id: String,
    artifact_sha256: String,
    install: BootstrapInstallDisposition,
    executable_path: String,
    runtime_directory: String,
    socket_path: String,
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct DaemonBootstrapReceipt(ReceiptWire);

impl DaemonBootstrapReceipt {
    pub fn prepared(
        request: &DaemonBootstrapRequest,
        install: BootstrapInstallDisposition,
    ) -> Self {
        Self(ReceiptWire {
            schema_version: DAEMON_BOOTSTRAP_SCHEMA_VERSION,
            state: PREPARED.to_owned(),
            session_id: request.session_id().to_owned(),
            artifact_sha256: request.artifact.sha256().to_owned(),
            install,
            executable_path: request.executable_path(),
            runtime_directory: request.runtime_directory(),
            socket_path: request.socket_path(),
        })
    }
    pub fn install(&self) -> BootstrapInstallDisposition {
        self.0.install
    }
    pub fn executable_path(&self) -> &str {
        &self.0.executable_path
    }
    pub fn runtime_directory(&self) -> &str {
        &self.0.runtime_directory
    }
    pub fn socket_path(&self) -> &str {
        &self.0.socket_path
    }
}

pub fn encode_bootstrap_receipt(
    receipt: &DaemonBootstrapReceipt,
) -> Result<Vec<u8>, DaemonBootstrapError> {
    let bytes = serde_json::to_vec(receipt).map_err(|_| DaemonBootstrapError::InvalidMessage)?;
    if bytes.len() > MAX_BOOTSTRAP_RECEIPT_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    Ok(bytes)
}

pub fn decode_bootstrap_receipt(
    bytes: &[u8],
    request: &DaemonBootstrapRequest,
) -> Result<DaemonBootstrapReceipt, DaemonBootstrapError> {
    if bytes.len() > MAX_BOOTSTRAP_RECEIPT_BYTES {
        return Err(DaemonBootstrapError::InputTooLarge);
    }
    let wire: ReceiptWire =
        serde_json::from_slice(bytes).map_err(|_| DaemonBootstrapError::InvalidMessage)?;
    if wire.schema_version != DAEMON_BOOTSTRAP_SCHEMA_VERSION {
        return Err(DaemonBootstrapError::UnsupportedSchema);
    }
    if wire.state != PREPARED
        || wire.session_id != request.session_id()
        || wire.artifact_sha256 != request.artifact.sha256()
        || wire.executable_path != request.executable_path()
        || wire.runtime_directory != request.runtime_directory()
        || wire.socket_path != request.socket_path()
    {
        return Err(DaemonBootstrapError::InvalidMessage);
    }
    Ok(DaemonBootstrapReceipt(wire))
}

fn safe_path(value: &str) -> bool {
    value.starts_with('/')
        && value.len() > 1
        && value.len() <= MAX_PATH_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
        && value[1..].split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}
fn lower_hex(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

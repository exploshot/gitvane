use crate::daemon_probe::DAEMON_PROBE_PRODUCT;
use crate::remote_protocol::REMOTE_PROTOCOL_VERSION;
use shared_errors::{DaemonArtifactError, DaemonArtifactProtocolMismatch};

pub const DAEMON_ARTIFACT_FILENAME: &str = "gitvane-daemon";
pub const DAEMON_ARTIFACT_SCHEMA_VERSION: u16 = 1;
pub const MAX_DAEMON_ARTIFACT_MANIFEST_BYTES: usize = 4096;
pub const MAX_DAEMON_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_VERSION_BYTES: usize = 128;
pub(crate) const SHA256_HEX_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DaemonArtifactTarget {
    #[serde(rename = "aarch64-unknown-linux-musl")]
    Aarch64UnknownLinuxMusl,
    #[serde(rename = "x86_64-unknown-linux-musl")]
    X86_64UnknownLinuxMusl,
    #[serde(rename = "aarch64-apple-darwin")]
    Aarch64AppleDarwin,
}

impl DaemonArtifactTarget {
    pub fn parse(value: &str) -> Result<Self, DaemonArtifactError> {
        match value {
            "aarch64-unknown-linux-musl" => Ok(Self::Aarch64UnknownLinuxMusl),
            "x86_64-unknown-linux-musl" => Ok(Self::X86_64UnknownLinuxMusl),
            "aarch64-apple-darwin" => Ok(Self::Aarch64AppleDarwin),
            _ => Err(DaemonArtifactError::InvalidManifest),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Aarch64UnknownLinuxMusl => "aarch64-unknown-linux-musl",
            Self::X86_64UnknownLinuxMusl => "x86_64-unknown-linux-musl",
            Self::Aarch64AppleDarwin => "aarch64-apple-darwin",
        }
    }

    pub fn os(self) -> &'static str {
        match self {
            Self::Aarch64UnknownLinuxMusl | Self::X86_64UnknownLinuxMusl => "linux",
            Self::Aarch64AppleDarwin => "macos",
        }
    }

    pub fn arch(self) -> &'static str {
        match self {
            Self::Aarch64UnknownLinuxMusl | Self::Aarch64AppleDarwin => "aarch64",
            Self::X86_64UnknownLinuxMusl => "x86_64",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireManifest {
    schema_version: u16,
    product: String,
    binary_version: String,
    protocol_version: u16,
    target: DaemonArtifactTarget,
    byte_length: u64,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct DaemonArtifactManifest(WireManifest);

impl DaemonArtifactManifest {
    pub fn schema_version(&self) -> u16 {
        self.0.schema_version
    }

    pub fn product(&self) -> &str {
        &self.0.product
    }

    pub fn binary_version(&self) -> &str {
        &self.0.binary_version
    }

    pub fn protocol_version(&self) -> u16 {
        self.0.protocol_version
    }

    pub fn target(&self) -> DaemonArtifactTarget {
        self.0.target
    }

    pub fn byte_length(&self) -> u64 {
        self.0.byte_length
    }

    pub fn sha256(&self) -> &str {
        &self.0.sha256
    }
}

pub fn decode_daemon_artifact_manifest(
    bytes: &[u8],
    expected_version: &str,
) -> Result<DaemonArtifactManifest, DaemonArtifactError> {
    if bytes.len() > MAX_DAEMON_ARTIFACT_MANIFEST_BYTES {
        return Err(DaemonArtifactError::ManifestTooLarge);
    }
    if !valid_version(expected_version) {
        return Err(DaemonArtifactError::InvalidExpectedVersion);
    }
    let manifest: WireManifest =
        serde_json::from_slice(bytes).map_err(|_| DaemonArtifactError::InvalidManifest)?;
    if manifest.schema_version != DAEMON_ARTIFACT_SCHEMA_VERSION {
        return Err(DaemonArtifactError::UnsupportedSchema);
    }
    if manifest.product != DAEMON_PROBE_PRODUCT {
        return Err(DaemonArtifactError::UnexpectedProduct);
    }
    if manifest.protocol_version != REMOTE_PROTOCOL_VERSION {
        return Err(DaemonArtifactError::UnsupportedProtocol(DaemonArtifactProtocolMismatch {
            found: manifest.protocol_version,
            expected: REMOTE_PROTOCOL_VERSION,
        }));
    }
    if !valid_version(&manifest.binary_version) {
        return Err(DaemonArtifactError::InvalidManifest);
    }
    if manifest.binary_version != expected_version {
        return Err(DaemonArtifactError::VersionMismatch);
    }
    if manifest.byte_length == 0 || manifest.byte_length > MAX_DAEMON_ARTIFACT_BYTES {
        return Err(DaemonArtifactError::InvalidLength);
    }
    if !valid_sha256_hex(&manifest.sha256) {
        return Err(DaemonArtifactError::InvalidDigest);
    }
    Ok(DaemonArtifactManifest(manifest))
}

pub(crate) fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_VERSION_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-+".contains(&byte))
}

pub(crate) fn valid_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

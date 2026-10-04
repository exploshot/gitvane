use shared_errors::SidecarManifestError;

use crate::daemon_artifact::{valid_sha256_hex, valid_version};

pub const SIDECAR_MANIFEST_SCHEMA_VERSION: u16 = 1;
pub const MAX_SIDECAR_MANIFEST_BYTES: usize = 4096;
pub const MAX_SIDECAR_BINARY_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SidecarArchitecture {
    #[serde(rename = "aarch64-linux")]
    Aarch64Linux,
    #[serde(rename = "x86_64-linux")]
    X86_64Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SidecarName {
    #[serde(rename = "cloud-hypervisor")]
    CloudHypervisor,
    #[serde(rename = "virtiofsd")]
    Virtiofsd,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SidecarBinary {
    name: SidecarName,
    version: String,
    byte_length: u64,
    sha256: String,
}

impl SidecarBinary {
    pub fn name(&self) -> SidecarName {
        self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn byte_length(&self) -> u64 {
        self.byte_length
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireManifest {
    schema_version: u16,
    arch: SidecarArchitecture,
    binaries: [SidecarBinary; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct SidecarManifest(WireManifest);

impl SidecarManifest {
    pub fn arch(&self) -> SidecarArchitecture {
        self.0.arch
    }

    pub fn binaries(&self) -> &[SidecarBinary; 2] {
        &self.0.binaries
    }
}

pub fn decode_sidecar_manifest(
    bytes: &[u8],
    expected_arch: SidecarArchitecture,
) -> Result<SidecarManifest, SidecarManifestError> {
    if bytes.len() > MAX_SIDECAR_MANIFEST_BYTES {
        return Err(SidecarManifestError::TooLarge);
    }
    let manifest: WireManifest =
        serde_json::from_slice(bytes).map_err(|_| SidecarManifestError::Invalid)?;
    if manifest.schema_version != SIDECAR_MANIFEST_SCHEMA_VERSION {
        return Err(SidecarManifestError::UnsupportedSchema);
    }
    if manifest.arch != expected_arch {
        return Err(SidecarManifestError::ArchitectureMismatch);
    }
    if manifest.binaries[0].name != SidecarName::CloudHypervisor
        || manifest.binaries[1].name != SidecarName::Virtiofsd
    {
        return Err(SidecarManifestError::InvalidInventory);
    }
    for binary in &manifest.binaries {
        if !valid_version(&binary.version) {
            return Err(SidecarManifestError::InvalidVersion);
        }
        if binary.byte_length == 0 || binary.byte_length > MAX_SIDECAR_BINARY_BYTES {
            return Err(SidecarManifestError::InvalidLength);
        }
        if !valid_sha256_hex(&binary.sha256) {
            return Err(SidecarManifestError::InvalidDigest);
        }
    }
    Ok(SidecarManifest(manifest))
}

use serde::{Deserialize, Serialize};
use sha2::Digest;
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_artifact::{GuestArtifactPin, GuestLayerFetch};
use shared_types::guest_manifest::{
    GuestLayer, GuestManifest, MAX_GUEST_MANIFEST_BYTES, decode_guest_manifest,
};
use shared_types::microvm::GuestArchitecture;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use store::guest_layer_cache::{
    BaseViewInstall, GuestLayerCache, GuestLayerStaging, InstalledGuestLayer,
};

const PINS: &str = include_str!("guest_image_pins.txt");
const ARCHITECTURES: [&str; 2] = ["x86_64-linux", "aarch64-linux"];
const ARTIFACTS: [&str; 4] = ["base", "codex", "claude-code", "rust-toolchain"];
const MANIFEST_FILE: &str = "manifest.json";
const LAYER_DISK_FILE: &str = "layer.squashfs";
const MAX_KERNEL_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GuestLayerStatus {
    pub name: String,
    pub installed: bool,
    pub corrupt: bool,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
}

pub fn host_architecture() -> Result<GuestArchitecture> {
    #[cfg(target_arch = "aarch64")]
    {
        Ok(GuestArchitecture::Aarch64)
    }
    #[cfg(target_arch = "x86_64")]
    {
        Ok(GuestArchitecture::X86_64)
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        Err(refused(MicroVmRefusal::WrongArchitecture))
    }
}

fn architecture_name(architecture: GuestArchitecture) -> &'static str {
    match architecture {
        GuestArchitecture::Aarch64 => ARCHITECTURES[1],
        GuestArchitecture::X86_64 => ARCHITECTURES[0],
    }
}

pub fn pinned_artifact(
    architecture: GuestArchitecture,
    artifact: &str,
) -> Result<GuestArtifactPin> {
    if !ARTIFACTS.contains(&artifact) {
        return Err(refused(MicroVmRefusal::GuestLayerUnavailable));
    }
    let mut pins = HashMap::new();
    let mut seen = HashSet::new();
    for line in PINS.lines() {
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        let (arch, name) = key.split_once('/').ok_or_else(invalid)?;
        if !ARCHITECTURES.contains(&arch) || !ARTIFACTS.contains(&name) || !seen.insert(key) {
            return Err(invalid());
        }
        let mut fields = value.split(' ');
        let reference = fields.next().ok_or_else(invalid)?;
        let manifest_digest = fields.next().ok_or_else(invalid)?;
        let manifest_bytes = fields.next().ok_or_else(invalid)?.parse().map_err(|_| invalid())?;
        if fields.next().is_some() {
            return Err(invalid());
        }
        pins.insert(
            key.to_owned(),
            GuestArtifactPin::new(reference, manifest_digest, manifest_bytes)?,
        );
    }
    if seen.len() != ARCHITECTURES.len() * ARTIFACTS.len() {
        return Err(invalid());
    }
    let key = format!("{}/{}", architecture_name(architecture), artifact);
    pins.remove(&key).ok_or_else(invalid)
}

pub fn status(data_dir: &Path) -> Result<Vec<GuestLayerStatus>> {
    let architecture = host_architecture()?;
    let pin = pinned_artifact(architecture, "base")?;
    status_against_pin(data_dir, architecture, &pin)
}

pub fn status_against_pin(
    data_dir: &Path,
    architecture: GuestArchitecture,
    pin: &GuestArtifactPin,
) -> Result<Vec<GuestLayerStatus>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let installed = cache.installed()?;
    let (base, base_corrupt) = current_base_view(&cache, architecture, pin)?;
    let mut statuses = Vec::new();
    for name in ARTIFACTS {
        let found = installed.iter().find(|entry| entry.name == name);
        let expected = match (&base, name) {
            (Some(manifest), "base") => {
                Some((manifest.rootfs_sha256(), manifest.rootfs_shipped_bytes()))
            }
            (Some(manifest), _) => manifest
                .layers()
                .iter()
                .find(|layer| layer.name() == name)
                .map(|layer| (layer.sha256(), layer.shipped_bytes())),
            (None, _) => None,
        };
        let verified = match (found, expected) {
            (Some(entry), Some((digest, bytes)))
                if entry.sha256 == digest && entry.bytes == bytes =>
            {
                cache.verified_layer(name, digest, bytes)?.is_some()
            }
            _ => false,
        };
        let object_corrupt = match found {
            Some(entry) => match cache.object_exists(&entry.sha256) {
                Ok(true) => cache.verified_layer(name, &entry.sha256, entry.bytes)?.is_none(),
                Ok(false) => false,
                Err(Error::MicroVmRefused {
                    reason: MicroVmRefusal::InvalidGuestDigest, ..
                }) => true,
                Err(error) => return Err(error),
            },
            None => false,
        };
        let corrupt = object_corrupt || (name == "base" && base_corrupt);
        statuses.push(GuestLayerStatus {
            name: name.to_owned(),
            installed: verified,
            corrupt,
            sha256: found.map(|entry| entry.sha256.clone()),
            bytes: found.map(|entry| entry.bytes),
        });
    }
    Ok(statuses)
}

pub fn current_base_view(
    cache: &GuestLayerCache,
    architecture: GuestArchitecture,
    pin: &GuestArtifactPin,
) -> Result<(Option<GuestManifest>, bool)> {
    let bytes = match cache.base_view_manifest(MAX_GUEST_MANIFEST_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok((None, false)),
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::InvalidGuestDigest | MicroVmRefusal::GuestLayerUnavailable,
            ..
        }) => return Ok((None, true)),
        Err(error) => return Err(error),
    };
    if bytes.len() as u64 != pin.manifest_bytes()
        || format!("{:x}", sha2::Sha256::digest(&bytes)) != pin.manifest_sha256()
    {
        return Ok((None, false));
    }
    let manifest = match decode_guest_manifest(&bytes) {
        Ok(manifest) if manifest.arch() == architecture_name(architecture) => manifest,
        Ok(_) | Err(_) => return Ok((None, true)),
    };
    match cache.verify_base_view(
        manifest.kernel_sha256(),
        manifest.kernel_bytes(),
        manifest.rootfs_sha256(),
        manifest.rootfs_shipped_bytes(),
    ) {
        Ok(()) => Ok((Some(manifest), false)),
        Err(Error::MicroVmRefused {
            reason: MicroVmRefusal::InvalidGuestDigest | MicroVmRefusal::GuestLayerUnavailable,
            ..
        }) => Ok((None, true)),
        Err(error) => Err(error),
    }
}

pub fn layer_name_for_digest(data_dir: &Path, digest: &str) -> Result<String> {
    let architecture = host_architecture()?;
    let pin = pinned_artifact(architecture, "base")?;
    layer_name_for_digest_against_pin(data_dir, architecture, &pin, digest)
}

pub fn layer_name_for_digest_against_pin(
    data_dir: &Path,
    architecture: GuestArchitecture,
    pin: &GuestArtifactPin,
    digest: &str,
) -> Result<String> {
    let unavailable = || Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable };
    let hash = digest.strip_prefix("sha256:").ok_or_else(unavailable)?;
    let cache = GuestLayerCache::new(data_dir)?;
    let (manifest, _) = current_base_view(&cache, architecture, pin)?;
    let manifest = manifest.ok_or_else(unavailable)?;
    manifest
        .layers()
        .iter()
        .find(|layer| layer.sha256() == hash)
        .map(|layer| layer.name().to_owned())
        .ok_or_else(unavailable)
}

pub async fn fetch(
    data_dir: &Path,
    name: &str,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
) -> Result<GuestLayerStatus> {
    if !ARTIFACTS.contains(&name) {
        return Err(refused(MicroVmRefusal::GuestLayerUnavailable));
    }
    let architecture = host_architecture()?;
    let cache = GuestLayerCache::new(data_dir)?;
    let base = if name == "base" {
        fetch_base(data_dir, architecture, &cache, fetcher).await?
    } else {
        let base = fetch_base(data_dir, architecture, &cache, fetcher).await?;
        let layer = base.layers().iter().find(|layer| layer.name() == name).ok_or_else(invalid)?;
        if cache.verified_layer(name, layer.sha256(), layer.shipped_bytes())?.is_none() {
            let pin = pinned_artifact(architecture, name)?;
            let staging = cache.staging(pin.oci_digest())?;
            let manifest_bytes = fetcher.fetch(&pin, name, &staging).await?;
            validate_layer_manifest(
                layer,
                &cache.read_staged_file(
                    staging.path(),
                    MANIFEST_FILE,
                    manifest_read_limit(manifest_bytes)?,
                )?,
            )?;
            cache.install(
                InstalledGuestLayer {
                    name: name.to_owned(),
                    sha256: layer.sha256().to_owned(),
                    bytes: layer.shipped_bytes(),
                },
                &staging.path().join(LAYER_DISK_FILE),
            )?;
            cache.clear_staging(pin.oci_digest())?;
        }
        base
    };
    let record = if name == "base" {
        cache.installed()?.into_iter().find(|entry| entry.name == "base").ok_or_else(unavailable)?
    } else {
        let layer = base.layers().iter().find(|layer| layer.name() == name).ok_or_else(invalid)?;
        InstalledGuestLayer {
            name: name.to_owned(),
            sha256: layer.sha256().to_owned(),
            bytes: layer.shipped_bytes(),
        }
    };
    Ok(GuestLayerStatus {
        name: record.name,
        installed: true,
        corrupt: false,
        sha256: Some(record.sha256),
        bytes: Some(record.bytes),
    })
}

pub async fn fetch_all(
    data_dir: &Path,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
) -> Result<Vec<GuestLayerStatus>> {
    let mut result = Vec::new();
    for name in ARTIFACTS {
        result.push(fetch(data_dir, name, fetcher).await?);
    }
    Ok(result)
}

pub fn verified_layer_disk(
    data_dir: &Path,
    name: &str,
) -> Result<agents::microvm::backend::GuestLayerDisk> {
    let manifest = load_base(data_dir, host_architecture()?)?;
    let layer = manifest.layers().iter().find(|entry| entry.name() == name).ok_or_else(invalid)?;
    let cache = GuestLayerCache::new(data_dir)?;
    let lease = cache.lease_object(layer.sha256())?;
    let path = cache
        .verified_layer(name, layer.sha256(), layer.shipped_bytes())?
        .ok_or_else(unavailable)?;
    Ok(agents::microvm::backend::GuestLayerDisk::new(
        name.to_owned(),
        path,
        layer.sha256_bytes().map_err(refused)?,
        layer.shipped_bytes(),
    )
    .with_lease(std::sync::Arc::new(lease)))
}

pub fn prune(data_dir: &Path) -> Result<usize> {
    GuestLayerCache::new(data_dir)?.prune()
}

fn load_base(data_dir: &Path, architecture: GuestArchitecture) -> Result<GuestManifest> {
    let pin = pinned_artifact(architecture, "base")?;
    let cache = GuestLayerCache::new(data_dir)?;
    current_base_view(&cache, architecture, &pin)?.0.ok_or_else(unavailable)
}

async fn fetch_base(
    data_dir: &Path,
    architecture: GuestArchitecture,
    cache: &GuestLayerCache,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
) -> Result<GuestManifest> {
    let pin = pinned_artifact(architecture, "base")?;
    if let (Some(manifest), _) = current_base_view(cache, architecture, &pin)? {
        cache.install_base_from_view(manifest.rootfs_sha256(), manifest.rootfs_shipped_bytes())?;
        return Ok(manifest);
    }
    let staging = cache.staging(pin.oci_digest())?;
    let manifest_bytes = fetcher.fetch(&pin, "base", &staging).await?;
    let manifest = decode_guest_manifest(&cache.read_staged_file(
        staging.path(),
        MANIFEST_FILE,
        manifest_read_limit(manifest_bytes)?,
    )?)
    .map_err(refused)?;
    if manifest.arch() != architecture_name(architecture) {
        return Err(refused(MicroVmRefusal::WrongArchitecture));
    }
    if manifest.kernel_bytes() > MAX_KERNEL_BYTES {
        return Err(invalid());
    }
    cache.install_base_view(BaseViewInstall {
        data_dir,
        staged: staging.path(),
        manifest_digest: pin.manifest_sha256(),
        manifest_bytes,
        kernel_digest: manifest.kernel_sha256(),
        kernel_bytes: manifest.kernel_bytes(),
        disk_digest: manifest.rootfs_sha256(),
        disk_bytes: manifest.rootfs_shipped_bytes(),
    })?;
    cache.clear_staging(pin.oci_digest())?;
    Ok(manifest)
}

fn validate_layer_manifest(layer: &GuestLayer, bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_GUEST_MANIFEST_BYTES {
        return Err(invalid());
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let fields = [
        ("name", layer.name()),
        ("version", layer.version()),
        ("sha256", layer.sha256()),
        ("device", layer.device()),
        ("mountPoint", layer.mount_point()),
        ("format", layer.format()),
    ];
    if fields.iter().any(|(key, expected)| {
        value.get(key).and_then(serde_json::Value::as_str) != Some(*expected)
    }) || value.get("shippedBytes").and_then(serde_json::Value::as_u64)
        != Some(layer.shipped_bytes())
        || value.get("uncompressedBytes").and_then(serde_json::Value::as_u64)
            != Some(layer.uncompressed_bytes())
    {
        return Err(invalid());
    }
    Ok(())
}

fn invalid() -> Error {
    refused(MicroVmRefusal::InvalidGuestDigest)
}
fn unavailable() -> Error {
    refused(MicroVmRefusal::GuestLayerUnavailable)
}
fn refused(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

fn manifest_read_limit(fetched_bytes: u64) -> Result<usize> {
    let limit = usize::try_from(fetched_bytes).map_err(|_| invalid())?;
    if limit > MAX_GUEST_MANIFEST_BYTES {
        return Err(invalid());
    }
    Ok(limit)
}

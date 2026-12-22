use crate::guest_pin_records;
use crate::jobs::{GitOperationKind, GitScheduler, JobContext};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::JobId;
use shared_types::guest_artifact::{GuestArtifactPin, GuestLayerFetch};
use shared_types::guest_manifest::{
    GuestLayer, GuestManifest, MAX_GUEST_MANIFEST_BYTES, decode_guest_manifest,
};
use shared_types::microvm::GuestArchitecture;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use store::guest_layer_cache::{
    BaseViewInstall, GuestLayerCache, GuestLayerOperation, GuestLayerStaging, InstalledGuestLayer,
};

#[cfg(debug_assertions)]
const PINS: &str = include_str!(concat!(env!("OUT_DIR"), "/guest_image_pins.txt"));
#[cfg(not(debug_assertions))]
const PINS: &str = include_str!("guest_image_pins.txt");
const ARCHITECTURES: [&str; 2] = guest_pin_records::ARCHITECTURES;
const ARTIFACTS: [&str; 5] = guest_pin_records::ARTIFACTS;
pub const BASE_LAYER_NAME: &str = guest_pin_records::BASE_LAYER_NAME;
pub const NIX_BUILDER_LAYER_NAME: &str = guest_pin_records::NIX_BUILDER_LAYER_NAME;
pub const CODEX_LAYER_NAME: &str = guest_pin_records::CODEX_LAYER_NAME;
pub const CLAUDE_CODE_LAYER_NAME: &str = guest_pin_records::CLAUDE_CODE_LAYER_NAME;
pub const RUST_TOOLCHAIN_LAYER_NAME: &str = guest_pin_records::RUST_TOOLCHAIN_LAYER_NAME;
const MANIFEST_FILE: &str = "manifest.json";
const LAYER_DISK_FILE: &str = "layer.squashfs";
const MAX_KERNEL_BYTES: u64 = 1024 * 1024 * 1024;
const BASE_FETCH_UNITS: u32 = 1;
const OPTIONAL_FETCH_UNITS: u32 = 2;
const BLOCKING_WORKER_FAILED: &str = "guest layer blocking worker failed";
const FETCH_SCOPE: &str = "guest-layer-fetch";
const REMOVE_SCOPE: &str = "guest-layer-remove";
const PRUNE_SCOPE: &str = "guest-layer-prune";
const ALL_LAYERS: &str = "all";

pub type VerificationProbe = Arc<dyn Fn() + Send + Sync>;
pub type InstallationProbe = Arc<dyn Fn() + Send + Sync>;

pub async fn schedule_fetch(
    scheduler: &GitScheduler,
    data_dir: PathBuf,
    name: String,
    job: JobId,
    fetcher: Arc<dyn GuestLayerFetch<GuestLayerStaging>>,
) -> Result<GuestLayerStatus> {
    if !ARTIFACTS.contains(&name.as_str()) {
        return Err(refused(MicroVmRefusal::GuestLayerUnavailable));
    }
    let scope = data_dir.join(format!("{FETCH_SCOPE}:{name}"));
    scheduler
        .run(
            GitOperationKind::BackgroundTransportMutation,
            Some(scope),
            Some(job),
            move |context| {
                tokio::runtime::Handle::current().block_on(fetch_with_progress(
                    &data_dir,
                    &name,
                    fetcher.as_ref(),
                    Some(&context),
                ))
            },
        )
        .await
}

pub async fn schedule_remove(
    scheduler: &GitScheduler,
    data_dir: PathBuf,
    name: Option<String>,
    job: JobId,
) -> Result<usize> {
    if name.as_deref().is_some_and(|name| !ARTIFACTS.contains(&name)) {
        return Err(refused(MicroVmRefusal::GuestLayerUnavailable));
    }
    let target = match name.as_deref() {
        Some(name) => name,
        None => ALL_LAYERS,
    };
    let scope = data_dir.join(format!("{REMOVE_SCOPE}:{target}"));
    scheduler
        .run(
            GitOperationKind::BackgroundTransportMutation,
            Some(scope),
            Some(job),
            move |context| {
                tokio::runtime::Handle::current().block_on(remove(&data_dir, name, Some(context)))
            },
        )
        .await
}

pub async fn schedule_prune(
    scheduler: &GitScheduler,
    data_dir: PathBuf,
    job: JobId,
) -> Result<usize> {
    let scope = data_dir.join(PRUNE_SCOPE);
    scheduler
        .run(
            GitOperationKind::BackgroundTransportMutation,
            Some(scope),
            Some(job),
            move |context| {
                tokio::runtime::Handle::current().block_on(prune(&data_dir, Some(context)))
            },
        )
        .await
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestLayerStatus {
    pub name: String,
    pub installed: bool,
    pub corrupt: bool,
    pub fetching: bool,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
    pub version: Option<String>,
    pub shipped_bytes: Option<u64>,
    pub installed_bytes: Option<u64>,
    pub pinned_digest: String,
}

pub fn host_architecture() -> Result<GuestArchitecture> {
    shared_types::microvm::host_guest_architecture()
        .ok_or_else(|| refused(MicroVmRefusal::WrongArchitecture))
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
    let expected_repository = if cfg!(debug_assertions) {
        option_env!("GITVANE_DEV_GUEST_REPOSITORY").or(Some(guest_pin_records::RELEASE_REPOSITORY))
    } else {
        Some(guest_pin_records::RELEASE_REPOSITORY)
    };
    let pins = guest_pin_records::parse(PINS, None).map_err(|_| invalid())?;
    if expected_repository != Some(pins.repository) {
        return Err(invalid());
    }
    let record = pins
        .records
        .iter()
        .find(|record| {
            record.architecture == architecture_name(architecture) && record.artifact == artifact
        })
        .ok_or_else(unavailable)?;
    #[cfg(debug_assertions)]
    if let Some(repository) = option_env!("GITVANE_DEV_GUEST_REPOSITORY") {
        return GuestArtifactPin::new_dev(
            record.reference,
            record.manifest_digest,
            record.manifest_bytes,
            repository,
        );
    }
    GuestArtifactPin::new(record.reference, record.manifest_digest, record.manifest_bytes)
}

pub fn embedded_guest_pins() -> &'static str {
    PINS
}

pub async fn status(data_dir: &Path) -> Result<Vec<GuestLayerStatus>> {
    status_with_probe(data_dir, None).await
}

pub async fn status_with_probe(
    data_dir: &Path,
    probe: Option<VerificationProbe>,
) -> Result<Vec<GuestLayerStatus>> {
    let root = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || status_blocking(&root, probe.as_ref()))
        .await
        .map_err(|_| worker_failed())?
}

fn status_blocking(
    data_dir: &Path,
    probe: Option<&VerificationProbe>,
) -> Result<Vec<GuestLayerStatus>> {
    let architecture = host_architecture()?;
    let pin = pinned_artifact(architecture, "base")?;
    status_against_pin_with_probe(data_dir, architecture, &pin, probe)
}

pub async fn status_with_progress(
    data_dir: &Path,
    context: JobContext,
) -> Result<Vec<GuestLayerStatus>> {
    let statuses = status(data_dir).await?;
    let units = u32::try_from(statuses.len()).map_err(|_| invalid())?;
    context.report(units, Some(units))?;
    Ok(statuses)
}

pub fn status_against_pin(
    data_dir: &Path,
    architecture: GuestArchitecture,
    pin: &GuestArtifactPin,
) -> Result<Vec<GuestLayerStatus>> {
    status_against_pin_with_probe(data_dir, architecture, pin, None)
}

pub fn status_against_pin_with_probe(
    data_dir: &Path,
    architecture: GuestArchitecture,
    pin: &GuestArtifactPin,
    probe: Option<&VerificationProbe>,
) -> Result<Vec<GuestLayerStatus>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let _base_view = cache.lease_base_view()?;
    let _snapshot = cache.snapshot_lease()?;
    let installed = cache.installed()?;
    let (base, base_corrupt) = current_base_view(&cache, architecture, pin)?;
    let mut statuses = Vec::new();
    for name in ARTIFACTS {
        let artifact_pin = if name == "base" {
            pin.clone()
        } else {
            match pinned_artifact(architecture, name) {
                Ok(pin) => pin,
                Err(Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestLayerUnavailable,
                    ..
                }) if name == NIX_BUILDER_LAYER_NAME => {
                    statuses.push(GuestLayerStatus {
                        name: name.to_owned(),
                        installed: false,
                        corrupt: false,
                        fetching: false,
                        sha256: None,
                        bytes: None,
                        version: None,
                        shipped_bytes: None,
                        installed_bytes: None,
                        pinned_digest: String::new(),
                    });
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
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
                if let Some(probe) = probe {
                    probe();
                }
                cache.verified_layer(name, digest, bytes)?.is_some()
            }
            _ => false,
        };
        let object_corrupt = match found {
            Some(entry) => match cache.object_exists(&entry.sha256) {
                Ok(true) => {
                    if let Some(probe) = probe {
                        probe();
                    }
                    cache.verified_layer(name, &entry.sha256, entry.bytes)?.is_none()
                }
                Ok(false) => false,
                Err(Error::MicroVmRefused {
                    reason: MicroVmRefusal::InvalidGuestDigest, ..
                }) => true,
                Err(error) => return Err(error),
            },
            None => false,
        };
        let corrupt =
            object_corrupt || (name == "base" && base_corrupt) || (found.is_some() && !verified);
        let version = if name == "base" {
            Some(format!("sha256:{digest}", digest = artifact_pin.oci_digest()))
        } else {
            base.as_ref()
                .and_then(|manifest| manifest.layers().iter().find(|layer| layer.name() == name))
                .map(|layer| layer.version().to_owned())
        };
        let shipped_bytes = if name == "base" {
            base.as_ref()
                .map(|manifest| {
                    manifest
                        .rootfs_shipped_bytes()
                        .checked_add(manifest.kernel_bytes())
                        .ok_or_else(invalid)
                })
                .transpose()?
        } else {
            expected.map(|(_, bytes)| bytes)
        };
        let installed_bytes = match (name, found, base.as_ref()) {
            ("base", Some(entry), Some(manifest)) => {
                Some(entry.bytes.checked_add(manifest.kernel_bytes()).ok_or_else(invalid)?)
            }
            ("base", _, _) => None,
            (_, Some(entry), _) => Some(entry.bytes),
            _ => None,
        };
        statuses.push(GuestLayerStatus {
            name: name.to_owned(),
            installed: verified,
            corrupt,
            fetching: cache.is_fetching(artifact_pin.oci_digest())?,
            sha256: found.map(|entry| entry.sha256.clone()),
            bytes: found.map(|entry| entry.bytes),
            version,
            shipped_bytes,
            installed_bytes,
            pinned_digest: artifact_pin.oci_digest().to_owned(),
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
    fetch_with_progress(data_dir, name, fetcher, None).await
}

pub async fn fetch_with_progress(
    data_dir: &Path,
    name: &str,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
    context: Option<&JobContext>,
) -> Result<GuestLayerStatus> {
    let pin = pinned_artifact(host_architecture()?, "base")?;
    fetch_with_pin_and_probe(data_dir, name, fetcher, context, &pin, None).await
}

pub async fn fetch_with_pin_and_probe(
    data_dir: &Path,
    name: &str,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
    context: Option<&JobContext>,
    base_pin: &GuestArtifactPin,
    install_probe: Option<InstallationProbe>,
) -> Result<GuestLayerStatus> {
    if !ARTIFACTS.contains(&name) {
        return Err(refused(MicroVmRefusal::GuestLayerUnavailable));
    }
    let architecture = host_architecture()?;
    let cache = GuestLayerCache::new(data_dir)?;
    let root = data_dir.to_path_buf();
    let name_owned = name.to_owned();
    let fetch_pin = base_pin.clone();
    let (operation, _fetching) = tokio::task::spawn_blocking(move || {
        let cache = GuestLayerCache::new(&root)?;
        let operation = cache.fetch_operation()?;
        let mut markers = vec![cache.mark_fetching(fetch_pin.oci_digest())?];
        if name_owned != "base" {
            markers.push(
                cache.mark_fetching(pinned_artifact(architecture, &name_owned)?.oci_digest())?,
            );
        }
        Ok::<_, Error>((operation, markers))
    })
    .await
    .map_err(|_| worker_failed())??;
    let operation = Arc::new(operation);
    let total = if name == "base" { BASE_FETCH_UNITS } else { OPTIONAL_FETCH_UNITS };
    if let Some(context) = context {
        context.report(0, Some(total))?;
    }
    let base = if name == "base" {
        fetch_base(
            data_dir,
            architecture,
            &cache,
            fetcher,
            base_pin,
            Arc::clone(&operation),
            install_probe.clone(),
        )
        .await?
    } else {
        let base = fetch_base(
            data_dir,
            architecture,
            &cache,
            fetcher,
            base_pin,
            Arc::clone(&operation),
            None,
        )
        .await?;
        if let Some(context) = context {
            context.report(BASE_FETCH_UNITS, Some(total))?;
        }
        let layer =
            base.layers().iter().find(|layer| layer.name() == name).ok_or_else(unavailable)?;
        if verified_layer_off_runtime(data_dir, name, layer.sha256(), layer.shipped_bytes())
            .await?
            .is_none()
        {
            let pin = pinned_artifact(architecture, name)?;
            let staging = staging_off_runtime(data_dir, pin.oci_digest()).await?;
            let result: Result<()> = async {
                let manifest_bytes = fetcher.fetch(&pin, name, &staging).await?;
                validate_layer_manifest(
                    layer,
                    &cache.read_staged_file(
                        staging.path(),
                        MANIFEST_FILE,
                        manifest_read_limit(manifest_bytes)?,
                    )?,
                )?;
                install_layer_off_runtime(
                    data_dir,
                    InstalledGuestLayer {
                        name: name.to_owned(),
                        sha256: layer.sha256().to_owned(),
                        bytes: layer.shipped_bytes(),
                        nixpkgs_revision: None,
                    },
                    staging.path().join(LAYER_DISK_FILE),
                    Arc::clone(&operation),
                )
                .await?;
                Ok(())
            }
            .await;
            cache.clear_staging(pin.oci_digest())?;
            result?;
        }
        base
    };
    let record = if name == "base" {
        cache.installed()?.into_iter().find(|entry| entry.name == "base").ok_or_else(unavailable)?
    } else {
        let layer =
            base.layers().iter().find(|layer| layer.name() == name).ok_or_else(unavailable)?;
        InstalledGuestLayer {
            name: name.to_owned(),
            sha256: layer.sha256().to_owned(),
            bytes: layer.shipped_bytes(),
            nixpkgs_revision: None,
        }
    };
    let display_bytes = if name == "base" {
        record.bytes.checked_add(base.kernel_bytes()).ok_or_else(invalid)?
    } else {
        record.bytes
    };
    if let Some(context) = context {
        context.report(total, Some(total))?;
    }
    Ok(GuestLayerStatus {
        name: record.name,
        installed: true,
        corrupt: false,
        fetching: false,
        sha256: Some(record.sha256),
        bytes: Some(record.bytes),
        version: if name == "base" {
            Some(format!("sha256:{digest}", digest = base_pin.oci_digest()))
        } else {
            Some(
                base.layers()
                    .iter()
                    .find(|layer| layer.name() == name)
                    .ok_or_else(invalid)?
                    .version()
                    .to_owned(),
            )
        },
        shipped_bytes: Some(display_bytes),
        installed_bytes: Some(display_bytes),
        pinned_digest: if name == "base" {
            base_pin.oci_digest().to_owned()
        } else {
            pinned_artifact(architecture, name)?.oci_digest().to_owned()
        },
    })
}

pub fn fetchable_names() -> impl Iterator<Item = &'static str> {
    ARTIFACTS.into_iter().filter(|name| *name != NIX_BUILDER_LAYER_NAME)
}

pub async fn fetch_all(
    data_dir: &Path,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
) -> Result<Vec<GuestLayerStatus>> {
    let mut result = Vec::new();
    for name in fetchable_names() {
        result.push(fetch(data_dir, name, fetcher).await?);
    }
    Ok(result)
}

pub async fn verified_layer_disk(
    data_dir: &Path,
    name: &str,
) -> Result<agents::microvm::backend::GuestLayerDisk> {
    let root = data_dir.to_path_buf();
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || verified_layer_disk_blocking(&root, &name))
        .await
        .map_err(|_| worker_failed())?
}

fn verified_layer_disk_blocking(
    data_dir: &Path,
    name: &str,
) -> Result<agents::microvm::backend::GuestLayerDisk> {
    let manifest = load_base(data_dir, host_architecture()?)?;
    let layer =
        manifest.layers().iter().find(|entry| entry.name() == name).ok_or_else(unavailable)?;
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

pub async fn prune(data_dir: &Path, context: Option<JobContext>) -> Result<usize> {
    prune_with_lock_probe(data_dir, context, None).await
}

pub async fn prune_with_lock_probe(
    data_dir: &Path,
    context: Option<JobContext>,
    probe: Option<store::guest_layer_cache::OperationLockProbe>,
) -> Result<usize> {
    let root = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let cache = match probe {
            Some(probe) => GuestLayerCache::with_operation_lock_probe(&root, probe)?,
            None => GuestLayerCache::new(&root)?,
        };
        cache.prune_with_progress(|completed, total| {
            if let Some(context) = &context {
                context.report(completed, Some(total))?;
            }
            Ok(())
        })
    })
    .await
    .map_err(|_| worker_failed())?
}

pub async fn remove(
    data_dir: &Path,
    name: Option<String>,
    context: Option<JobContext>,
) -> Result<usize> {
    remove_with_lock_probe(data_dir, name, context, None).await
}

pub async fn remove_with_lock_probe(
    data_dir: &Path,
    name: Option<String>,
    context: Option<JobContext>,
    probe: Option<store::guest_layer_cache::OperationLockProbe>,
) -> Result<usize> {
    let root = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let cache = match probe {
            Some(probe) => GuestLayerCache::with_operation_lock_probe(&root, probe)?,
            None => GuestLayerCache::new(&root)?,
        };
        let removed = match name {
            Some(name) => cache.remove_and_prune(&name)?,
            None => cache.remove_all()?,
        };
        if let Some(context) = context {
            let units = u32::try_from(removed).map_err(|_| invalid())?;
            context.report(units, Some(units))?;
        }
        Ok(removed)
    })
    .await
    .map_err(|_| worker_failed())?
}

fn load_base(data_dir: &Path, architecture: GuestArchitecture) -> Result<GuestManifest> {
    let pin = pinned_artifact(architecture, "base")?;
    let cache = GuestLayerCache::new(data_dir)?;
    let (manifest, corrupt) = current_base_view(&cache, architecture, &pin)?;
    match manifest {
        Some(manifest) => Ok(manifest),
        None if corrupt || cache.base_view_manifest(MAX_GUEST_MANIFEST_BYTES)?.is_some() => {
            Err(refused(MicroVmRefusal::InvalidGuestDigest))
        }
        None => Err(unavailable()),
    }
}

pub fn base_manifest(data_dir: &Path) -> Result<GuestManifest> {
    load_base(data_dir, host_architecture()?)
}

async fn fetch_base(
    data_dir: &Path,
    architecture: GuestArchitecture,
    cache: &GuestLayerCache,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
    pin: &GuestArtifactPin,
    operation: Arc<GuestLayerOperation>,
    install_probe: Option<InstallationProbe>,
) -> Result<GuestManifest> {
    if let (Some(manifest), _) = current_base_view_off_runtime(data_dir, architecture, pin).await? {
        install_base_from_view_off_runtime(data_dir, &manifest, operation, install_probe).await?;
        return Ok(manifest);
    }
    let staging = staging_off_runtime(data_dir, pin.oci_digest()).await?;
    let result = async {
        let manifest_bytes = fetcher.fetch(pin, "base", &staging).await?;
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
        install_base_view_off_runtime(
            data_dir,
            staging.path(),
            pin,
            manifest_bytes,
            &manifest,
            operation,
            install_probe,
        )
        .await?;
        Ok(manifest)
    }
    .await;
    cache.clear_staging(pin.oci_digest())?;
    result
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
pub(crate) fn worker_failed() -> Error {
    Error::Validation { reason: BLOCKING_WORKER_FAILED.to_owned() }
}

async fn current_base_view_off_runtime(
    data_dir: &Path,
    architecture: GuestArchitecture,
    pin: &GuestArtifactPin,
) -> Result<(Option<GuestManifest>, bool)> {
    let root = data_dir.to_path_buf();
    let pin = pin.clone();
    tokio::task::spawn_blocking(move || {
        current_base_view(&GuestLayerCache::new(&root)?, architecture, &pin)
    })
    .await
    .map_err(|_| worker_failed())?
}

async fn verified_layer_off_runtime(
    data_dir: &Path,
    name: &str,
    digest: &str,
    bytes: u64,
) -> Result<Option<PathBuf>> {
    let root = data_dir.to_path_buf();
    let name = name.to_owned();
    let digest = digest.to_owned();
    tokio::task::spawn_blocking(move || {
        GuestLayerCache::new(&root)?.verified_layer(&name, &digest, bytes)
    })
    .await
    .map_err(|_| worker_failed())?
}

async fn staging_off_runtime(data_dir: &Path, digest: &str) -> Result<GuestLayerStaging> {
    let root = data_dir.to_path_buf();
    let digest = digest.to_owned();
    tokio::task::spawn_blocking(move || GuestLayerCache::new(&root)?.staging(&digest))
        .await
        .map_err(|_| worker_failed())?
}

async fn install_layer_off_runtime(
    data_dir: &Path,
    layer: InstalledGuestLayer,
    source: PathBuf,
    operation: Arc<GuestLayerOperation>,
) -> Result<()> {
    let root = data_dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let cache = GuestLayerCache::new(&root)?;
        let _operation = operation;
        cache.install(layer, &source)?;
        Ok(())
    })
    .await
    .map_err(|_| worker_failed())?
}

async fn install_base_from_view_off_runtime(
    data_dir: &Path,
    manifest: &GuestManifest,
    operation: Arc<GuestLayerOperation>,
    probe: Option<InstallationProbe>,
) -> Result<()> {
    let root = data_dir.to_path_buf();
    let digest = manifest.rootfs_sha256().to_owned();
    let bytes = manifest.rootfs_shipped_bytes();
    tokio::task::spawn_blocking(move || {
        let cache = GuestLayerCache::new(&root)?;
        let _operation = operation;
        if let Some(probe) = probe {
            probe();
        }
        cache.install_base_from_view(&digest, bytes)
    })
    .await
    .map_err(|_| worker_failed())?
}

async fn install_base_view_off_runtime(
    data_dir: &Path,
    staged: &Path,
    pin: &GuestArtifactPin,
    manifest_bytes: u64,
    manifest: &GuestManifest,
    operation: Arc<GuestLayerOperation>,
    probe: Option<InstallationProbe>,
) -> Result<()> {
    let root = data_dir.to_path_buf();
    let staged = staged.to_path_buf();
    let manifest_digest = pin.manifest_sha256().to_owned();
    let kernel_digest = manifest.kernel_sha256().to_owned();
    let kernel_bytes = manifest.kernel_bytes();
    let disk_digest = manifest.rootfs_sha256().to_owned();
    let disk_bytes = manifest.rootfs_shipped_bytes();
    tokio::task::spawn_blocking(move || {
        let cache = GuestLayerCache::new(&root)?;
        let _operation = operation;
        if let Some(probe) = probe {
            probe();
        }
        cache.install_base_view(BaseViewInstall {
            data_dir: &root,
            staged: &staged,
            manifest_digest: &manifest_digest,
            manifest_bytes,
            kernel_digest: &kernel_digest,
            kernel_bytes,
            disk_digest: &disk_digest,
            disk_bytes,
        })
    })
    .await
    .map_err(|_| worker_failed())?
}
pub(crate) fn refused(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

fn manifest_read_limit(fetched_bytes: u64) -> Result<usize> {
    let limit = usize::try_from(fetched_bytes).map_err(|_| invalid())?;
    if limit > MAX_GUEST_MANIFEST_BYTES {
        return Err(invalid());
    }
    Ok(limit)
}

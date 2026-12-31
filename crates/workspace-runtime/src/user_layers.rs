use agents::microvm::backend::GuestLayerDisk;
use agents::microvm::session::SessionGateway;
use rustix::fs::{Mode, OFlags, open};
use serde::Deserialize;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::microvm::read_bounded_sha256;
use shared_types::user_guest_layer::{
    UserLayerAttachment, UserLayerBuildProgress, UserLayerBuildRequest, UserLayerBuildStage,
    UserLayerStatus, valid_name,
};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use store::SqlStore;
use store::guest_layer_cache::{GuestLayerCache, InstalledGuestLayer};

pub use crate::guest_layers::NIX_BUILDER_LAYER_NAME;

const USER_PREFIX: &str = "user:";
const USER_SLOT_NAME: &str = "user";
const SHA256_BYTES: usize = 32;
const HEX_PAIR_BYTES: usize = 2;
const HEX_RADIX: u32 = 16;
const MAX_USER_MANIFEST_BYTES: u64 = 1024 * 1024;
pub(crate) const MAX_USER_DISK_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const USER_DISK_FORMAT: &str = "squashfs";
const USER_DISK_DEVICE: &str = "/dev/vdg";
const USER_MOUNT_POINT: &str = "/run/gitvane/layers/user";
const USER_STORE_PREFIX: &str = "/nix/store/";
const BUILD_PROGRESS_TOTAL: u64 = 5;
const BUILD_INSTALLING_UNITS: u64 = 3;
const BUILD_ACTIVATING_UNITS: u64 = 4;

pub type UserLayerProgressPublisher =
    Arc<dyn Fn(UserLayerBuildProgress) -> Result<()> + Send + Sync>;

pub fn publish_progress(
    publish: &UserLayerProgressPublisher,
    name: &str,
    stage: UserLayerBuildStage,
    completed_units: u64,
) -> Result<()> {
    publish(UserLayerBuildProgress {
        name: name.to_owned(),
        stage,
        completed_units,
        total_units: BUILD_PROGRESS_TOTAL,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BuiltUserManifest {
    name: String,
    nixpkgs_revision: String,
    pub(crate) sha256: String,
    pub(crate) shipped_bytes: u64,
    uncompressed_bytes: u64,
    pub(crate) packages: Vec<String>,
    format: String,
    device: String,
    mount_point: String,
    verified: bool,
}

pub async fn status(data_dir: &Path) -> Result<Vec<UserLayerStatus>> {
    let data_dir = data_dir.to_path_buf();
    blocking(move || status_blocking(&data_dir)).await
}

fn status_blocking(data_dir: &Path) -> Result<Vec<UserLayerStatus>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let revision = current_base_revision(&cache)?;
    let active_layer = cache.active_user_layer()?;
    let active = active_layer
        .as_ref()
        .and_then(|layer| layer.name.strip_prefix(USER_PREFIX))
        .map(str::to_owned);
    let mut installed = cache.installed_user()?;
    if let Some(layer) = active_layer {
        if let Some(slot) = installed.iter_mut().find(|candidate| candidate.name == layer.name) {
            *slot = layer;
        } else {
            installed.push(layer);
        }
    }
    installed
        .into_iter()
        .map(|layer| layer_status(&cache, layer, active.as_deref(), revision.as_deref()))
        .collect()
}

pub async fn activate(data_dir: &Path, name: &str) -> Result<UserLayerStatus> {
    let data_dir = data_dir.to_path_buf();
    let name = name.to_owned();
    blocking(move || activate_blocking(&data_dir, &name)).await
}

fn activate_blocking(data_dir: &Path, name: &str) -> Result<UserLayerStatus> {
    if !valid_name(name) {
        return Err(invalid());
    }
    let cache = GuestLayerCache::new(data_dir)?;
    let _operation = cache.fetch_operation()?;
    let revision = current_base_revision(&cache)?;
    let layer = cache
        .installed_user()?
        .into_iter()
        .find(|layer| layer.name == key(name))
        .ok_or_else(unavailable)?;
    let status = layer_status(&cache, layer, Some(name), revision.as_deref())?;
    if status.incompatible {
        return Err(incompatible());
    }
    if !status.installed {
        return Err(unavailable());
    }
    cache.activate_user(name)?;
    Ok(status)
}

pub async fn remove(data_dir: &Path, name: &str) -> Result<()> {
    let data_dir = data_dir.to_path_buf();
    let name = name.to_owned();
    blocking(move || GuestLayerCache::new(&data_dir)?.remove_user(&name)).await
}

pub fn verified_attachment(
    data_dir: &Path,
    revision: &str,
) -> Result<Option<(GuestLayerDisk, UserLayerAttachment)>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let Some(layer) = cache.active_user_layer()? else { return Ok(None) };
    if layer.nixpkgs_revision.as_deref() != Some(revision) {
        return Err(incompatible());
    }
    let name = layer.name.strip_prefix(USER_PREFIX).ok_or_else(invalid)?.to_owned();
    let lease = cache.lease_object(&layer.sha256)?;
    let path = cache.verified_object(&layer.sha256, layer.bytes)?.ok_or_else(unavailable)?;
    let attachment = UserLayerAttachment { name, sha256: layer.sha256.clone() };
    Ok(Some((
        GuestLayerDisk::new(
            USER_SLOT_NAME.to_owned(),
            path,
            parse_digest(&layer.sha256)?,
            layer.bytes,
        )
        .with_lease(Arc::new(lease)),
        attachment,
    )))
}

pub fn remove_unfinished_builds(data_dir: &Path) -> Result<()> {
    let builds = data_dir.join(crate::agent_run_microvm::LAYER_BUILD_DIRECTORY);
    if !builds.try_exists().map_err(|_| unavailable())? {
        return Ok(());
    }
    let cache = GuestLayerCache::new(data_dir)?;
    let Some(_idle) = cache.idle_operation()? else { return Ok(()) };
    std::fs::remove_dir_all(builds).map_err(|_| unavailable())
}

pub async fn build(
    resource_dir: &Path,
    data_dir: &Path,
    request: UserLayerBuildRequest,
    store: Arc<SqlStore>,
    gateway: Arc<dyn SessionGateway>,
    publish: UserLayerProgressPublisher,
) -> Result<UserLayerStatus> {
    request.validate()?;
    if !resource_dir.is_absolute() || !data_dir.is_absolute() {
        return Err(unavailable());
    }
    let lock_root = data_dir.to_path_buf();
    let _operation = blocking(move || GuestLayerCache::new(&lock_root)?.fetch_operation()).await?;
    let manifest = crate::guest_layers::base_manifest(data_dir)?;
    let revision = manifest.nixpkgs_revision().map_err(|_| invalid())?;
    let builder =
        crate::guest_layers::verified_layer_disk(data_dir, NIX_BUILDER_LAYER_NAME).await?;
    let bundle = crate::agent_run_microvm::MicroVmBundle::locate_for_user_layer_build(
        resource_dir,
        data_dir,
    )?;
    let output = bundle
        .run_user_layer_builder(store, gateway, &request, revision, builder, Arc::clone(&publish))
        .await?;
    let result = (|| {
        publish_progress(
            &publish,
            &request.name,
            UserLayerBuildStage::Installing,
            BUILD_INSTALLING_UNITS,
        )?;
        publish_progress(
            &publish,
            &request.name,
            UserLayerBuildStage::Activating,
            BUILD_ACTIVATING_UNITS,
        )?;
        install_built_layer(data_dir, &request, revision, &output)
    })();
    output.finish(result.is_ok()).await?;
    result
}

fn install_built_layer(
    data_dir: &Path,
    request: &UserLayerBuildRequest,
    revision: &str,
    output: &crate::agent_run_microvm::BuiltUserLayerOutput,
) -> Result<UserLayerStatus> {
    let built = checked_built_disk(output, &request.name, revision, MAX_USER_DISK_BYTES)?;
    if built.packages.iter().any(|path| !valid_store_path(path)) {
        return Err(invalid());
    }
    let cache = GuestLayerCache::new(data_dir)?;
    let layer = InstalledGuestLayer {
        name: key(&request.name),
        sha256: built.sha256,
        bytes: built.shipped_bytes,
        nixpkgs_revision: Some(revision.to_owned()),
    };
    cache.install_and_activate_user(&request.name, layer.clone(), &output.layer)?;
    Ok(UserLayerStatus {
        name: request.name.clone(),
        active: true,
        installed: true,
        corrupt: false,
        incompatible: false,
        nixpkgs_revision: layer.nixpkgs_revision,
        sha256: Some(layer.sha256),
        bytes: Some(layer.bytes),
        unverified: true,
    })
}

pub(crate) fn checked_built_disk(
    output: &crate::agent_run_microvm::BuiltUserLayerOutput,
    name: &str,
    revision: &str,
    max_bytes: u64,
) -> Result<BuiltUserManifest> {
    let built = read_manifest(&output.manifest)?;
    if built.name != name
        || built.nixpkgs_revision != revision
        || built.format != USER_DISK_FORMAT
        || built.device != USER_DISK_DEVICE
        || built.mount_point != USER_MOUNT_POINT
        || built.verified
        || built.shipped_bytes == 0
        || built.shipped_bytes > max_bytes
        || built.uncompressed_bytes < built.shipped_bytes
        || built.packages.is_empty()
    {
        return Err(invalid());
    }
    let mut file = open_output(&output.layer)?;
    let digest =
        read_bounded_sha256(&mut file, built.shipped_bytes, max_bytes).map_err(|_| invalid())?;
    if digest.hex_digest() != built.sha256 {
        return Err(invalid());
    }
    Ok(built)
}

fn read_manifest(path: &Path) -> Result<BuiltUserManifest> {
    let file = open_output(path)?;
    let size = file.metadata().map_err(|_| unavailable())?.len();
    if size == 0 || size > MAX_USER_MANIFEST_BYTES {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_USER_MANIFEST_BYTES + 1).read_to_end(&mut bytes).map_err(|_| unavailable())?;
    if bytes.len() as u64 != size {
        return Err(invalid());
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

fn open_output(path: &Path) -> Result<File> {
    let file = File::from(
        open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| unavailable())?,
    );
    if !file.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

fn valid_store_path(path: &str) -> bool {
    path.starts_with(USER_STORE_PREFIX)
        && path
            .strip_prefix(USER_STORE_PREFIX)
            .is_some_and(|rest| !rest.is_empty() && !rest.contains('/') && !rest.contains(".."))
}

fn layer_status(
    cache: &GuestLayerCache,
    layer: InstalledGuestLayer,
    active: Option<&str>,
    revision: Option<&str>,
) -> Result<UserLayerStatus> {
    let name = layer.name.strip_prefix(USER_PREFIX).ok_or_else(invalid)?.to_owned();
    let verified = if active == Some(name.as_str()) {
        cache.verified_object(&layer.sha256, layer.bytes)?.is_some()
    } else {
        cache.verified_layer(&layer.name, &layer.sha256, layer.bytes)?.is_some()
    };
    Ok(UserLayerStatus {
        active: active == Some(name.as_str()),
        name,
        installed: verified,
        corrupt: !verified,
        incompatible: layer.nixpkgs_revision.is_none()
            || revision.is_some_and(|current| layer.nixpkgs_revision.as_deref() != Some(current)),
        nixpkgs_revision: layer.nixpkgs_revision,
        sha256: Some(layer.sha256),
        bytes: Some(layer.bytes),
        unverified: true,
    })
}

fn current_base_revision(cache: &GuestLayerCache) -> Result<Option<String>> {
    let architecture = crate::guest_layers::host_architecture()?;
    let pin = crate::guest_layers::pinned_artifact(architecture, "base")?;
    crate::guest_layers::current_base_view(cache, architecture, &pin)?
        .0
        .map(|manifest| manifest.nixpkgs_revision().map(str::to_owned).map_err(|_| invalid()))
        .transpose()
}

fn incompatible() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::UserLayerBaseIncompatible,
    }
}

fn key(name: &str) -> String {
    format!("{USER_PREFIX}{name}")
}

fn parse_digest(value: &str) -> Result<[u8; SHA256_BYTES]> {
    if value.len() != SHA256_BYTES * HEX_PAIR_BYTES {
        return Err(invalid());
    }
    let mut result = [0_u8; SHA256_BYTES];
    for (index, output) in result.iter_mut().enumerate() {
        let pair =
            value.get(index * HEX_PAIR_BYTES..(index + 1) * HEX_PAIR_BYTES).ok_or_else(invalid)?;
        *output = u8::from_str_radix(pair, HEX_RADIX).map_err(|_| invalid())?;
    }
    Ok(result)
}

fn invalid() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::InvalidGuestDigest,
    }
}

fn unavailable() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    }
}

async fn blocking<T>(task: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T>
where
    T: Send + 'static,
{
    tokio::task::spawn_blocking(task).await.map_err(|_| unavailable())?
}

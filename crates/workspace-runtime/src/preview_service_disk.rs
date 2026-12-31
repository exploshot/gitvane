use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::microvm::backend::GuestLayerDisk;
use agents::microvm::session::SessionGateway;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, PreviewImageRefusal, Result};
use shared_types::preview_images::{
    MAX_PREVIEW_SERVICE_DISK_BYTES, PreviewImageBlob, PreviewImagePin,
};
use shared_types::preview_services::PREVIEW_SERVICES_VM_MEMORY_BYTES;
use store::SqlStore;
use store::guest_layer_cache::{GuestLayerCache, PreviewServiceDisk};

use crate::agent_run_microvm::{LayerBuild, LayerBuildStopped, MicroVmBundle};
use crate::blocking::run_blocking;
use crate::guest_layers::NIX_BUILDER_LAYER_NAME;

const DISK_OPERATION: &str = "preview-service-disk";
const DISK_SLOT: &str = "user";
const DISK_NAME: &str = "services";
const BUILD_TASK_REF_PREFIX: &str = "preview-services:";
const NAME_FLAG: &str = "--name";
const REVISION_FLAG: &str = "--nixpkgs-revision";
const IMAGES_FLAG: &str = "--images";
const IMAGES_DIRECTORY: &str = "images";
const BLOB_DIRECTORY: &str = "blobs/sha256";
const LAYOUT_FILE: &str = "oci-layout";
const LAYOUT_INDEX_FILE: &str = "index.json";
const MANIFEST_MEDIA_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";
const MAX_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;
const GIBIBYTE: u64 = 1024 * 1024 * 1024;
const DISK_MANIFEST_ROOM_BYTES: u64 = 64 * 1024 * 1024;
const BUILD_SCRATCH_RESERVE_BYTES: u64 = 4 * GIBIBYTE;
const BUILD_SCRATCH_MAX_BYTES: u64 = 16 * GIBIBYTE;
const UNPACKED_PER_STORED_BYTE: u64 = 4;
const HEX_PAIR: usize = 2;
const HEX_RADIX: u32 = 16;
const SHA256_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceImage {
    pub service: String,
    pub pin: PreviewImagePin,
}

pub struct ServiceDiskHost {
    pub resource_dir: PathBuf,
    pub data_dir: PathBuf,
    pub store: Arc<SqlStore>,
    pub gateway: Arc<dyn SessionGateway>,
}

fn refused(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

fn image_refused(image: &PreviewImagePin, refusal: PreviewImageRefusal) -> Error {
    Error::PreviewImage { image: image.image.clone(), refusal }
}

pub fn verified_blob(
    cache: &GuestLayerCache,
    pin: &PreviewImagePin,
    blob: &PreviewImageBlob,
) -> Result<PathBuf> {
    cache
        .verified_object(&blob.digest, blob.bytes)?
        .ok_or_else(|| image_refused(pin, PreviewImageRefusal::DigestMismatch))
}

pub fn image_document(
    cache: &GuestLayerCache,
    pin: &PreviewImagePin,
    blob: &PreviewImageBlob,
) -> Result<Value> {
    if blob.bytes > MAX_DOCUMENT_BYTES {
        return Err(image_refused(pin, PreviewImageRefusal::TooLarge));
    }
    let bytes = std::fs::read(verified_blob(cache, pin, blob)?)
        .map_err(|_| refused(MicroVmRefusal::GuestLayerUnavailable))?;
    serde_json::from_slice(&bytes).map_err(|_| image_refused(pin, PreviewImageRefusal::Malformed))
}

pub fn write_image_layouts(
    cache: &GuestLayerCache,
    root: &Path,
    images: &[ServiceImage],
) -> Result<()> {
    let unwritten = |_: std::io::Error| refused(MicroVmRefusal::GuestLayerUnavailable);
    for ServiceImage { service, pin } in images {
        let layout = root.join(IMAGES_DIRECTORY).join(service);
        let blobs = layout.join(BLOB_DIRECTORY);
        std::fs::create_dir_all(root.join(IMAGES_DIRECTORY)).map_err(unwritten)?;
        std::fs::create_dir(&layout).map_err(unwritten)?;
        std::fs::create_dir_all(&blobs).map_err(unwritten)?;
        for blob in pin.blobs() {
            let target = blobs.join(&blob.digest);
            if !target.try_exists().map_err(unwritten)? {
                std::fs::copy(verified_blob(cache, pin, blob)?, target).map_err(unwritten)?;
            }
        }
        let manifest = image_document(cache, pin, &pin.manifest)?;
        let media_type = match manifest.get("mediaType").and_then(Value::as_str) {
            Some(media_type) => media_type,
            None => MANIFEST_MEDIA_TYPE,
        };
        let index = json!({"schemaVersion": 2, "manifests": [{
            "mediaType": media_type,
            "digest": format!("sha256:{}", pin.manifest.digest),
            "size": pin.manifest.bytes,
        }]});
        std::fs::write(layout.join(LAYOUT_INDEX_FILE), index.to_string()).map_err(unwritten)?;
        std::fs::write(
            layout.join(LAYOUT_FILE),
            json!({"imageLayoutVersion": "1.0.0"}).to_string(),
        )
        .map_err(unwritten)?;
    }
    Ok(())
}

pub fn service_disk_key(images: &[ServiceImage], builder: &str) -> String {
    let named: BTreeMap<_, _> =
        images.iter().map(|image| (&image.service, &image.pin.manifest.digest)).collect();
    let mut hasher = Sha256::new();
    hasher.update(builder);
    for (service, digest) in named {
        hasher.update(format!("\n{service}={digest}"));
    }
    format!("{:x}", hasher.finalize())
}

fn build_scratch_bytes(images: &[ServiceImage]) -> u64 {
    let stored = images.iter().fold(0_u64, |total, image| total.saturating_add(image.pin.bytes()));
    stored
        .saturating_mul(UNPACKED_PER_STORED_BYTE)
        .saturating_add(BUILD_SCRATCH_RESERVE_BYTES)
        .min(BUILD_SCRATCH_MAX_BYTES)
}

fn digest_bytes(value: &str) -> Result<[u8; SHA256_BYTES]> {
    let invalid = || refused(MicroVmRefusal::InvalidGuestDigest);
    if value.len() != SHA256_BYTES * HEX_PAIR {
        return Err(invalid());
    }
    let mut digest = [0_u8; SHA256_BYTES];
    for (index, byte) in digest.iter_mut().enumerate() {
        let pair = value.get(index * HEX_PAIR..(index + 1) * HEX_PAIR).ok_or_else(invalid)?;
        *byte = u8::from_str_radix(pair, HEX_RADIX).map_err(|_| invalid())?;
    }
    Ok(digest)
}

fn cached_disk(data_dir: &Path, key: &str) -> Result<Option<GuestLayerDisk>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let Some(disk) = cache.preview_disk(key)? else { return Ok(None) };
    let Some(path) = cache.verified_object(&disk.sha256, disk.bytes)? else { return Ok(None) };
    let lease = cache.lease_object(&disk.sha256)?;
    let digest = digest_bytes(&disk.sha256)?;
    Ok(Some(
        GuestLayerDisk::new(DISK_SLOT.to_owned(), path, digest, disk.bytes)
            .with_lease(Arc::new(lease)),
    ))
}

impl ServiceDiskHost {
    async fn cached(&self, key: &str) -> Result<Option<GuestLayerDisk>> {
        let data_dir = self.data_dir.clone();
        let key = key.to_owned();
        run_blocking(DISK_OPERATION, move || cached_disk(&data_dir, &key)).await
    }

    pub async fn service_disk(
        &self,
        images: Vec<ServiceImage>,
        stopped: LayerBuildStopped,
    ) -> Result<GuestLayerDisk> {
        let manifest = crate::guest_layers::base_manifest(&self.data_dir)?;
        let revision = manifest
            .nixpkgs_revision()
            .map_err(|_| refused(MicroVmRefusal::InvalidGuestDigest))?
            .to_owned();
        let builder =
            crate::guest_layers::verified_layer_disk(&self.data_dir, NIX_BUILDER_LAYER_NAME)
                .await?;
        let builder_layer = manifest
            .layers()
            .iter()
            .find(|layer| layer.name() == NIX_BUILDER_LAYER_NAME)
            .ok_or_else(|| refused(MicroVmRefusal::GuestLayerUnavailable))?;
        let versions = format!("{}:{}", manifest.rootfs_sha256(), builder_layer.sha256());
        let key = service_disk_key(&images, &versions);
        let data_dir = self.data_dir.clone();
        let _operation = run_blocking(DISK_OPERATION, move || {
            GuestLayerCache::new(&data_dir)?.fetch_operation()
        })
        .await?;
        if let Some(disk) = self.cached(&key).await? {
            return Ok(disk);
        }
        self.build(images, &key, &revision, (builder, stopped)).await?;
        self.cached(&key).await?.ok_or_else(|| refused(MicroVmRefusal::GuestLayerUnavailable))
    }

    async fn build(
        &self,
        images: Vec<ServiceImage>,
        key: &str,
        revision: &str,
        (builder, stopped): (GuestLayerDisk, LayerBuildStopped),
    ) -> Result<()> {
        let names: Vec<_> = images.iter().map(|image| image.service.as_str()).collect();
        let arguments =
            [NAME_FLAG, DISK_NAME, REVISION_FLAG, revision, IMAGES_FLAG, &names.join(",")]
                .into_iter()
                .map(OsString::from)
                .collect();
        let bundle =
            MicroVmBundle::locate_for_user_layer_build(&self.resource_dir, &self.data_dir)?
                .with_capacity(PREVIEW_SERVICES_VM_MEMORY_BYTES, build_scratch_bytes(&images))?;
        let build = LayerBuild {
            task_ref: format!("{BUILD_TASK_REF_PREFIX}{key}"),
            arguments,
            builder,
            progress: Arc::new(|_| Ok(())),
            stopped,
            output_limit: MAX_PREVIEW_SERVICE_DISK_BYTES.saturating_add(DISK_MANIFEST_ROOM_BYTES),
        };
        let data_dir = self.data_dir.clone();
        let output = bundle
            .run_layer_builder(
                Arc::clone(&self.store),
                Arc::clone(&self.gateway),
                build,
                move |worktree| {
                    run_blocking(DISK_OPERATION, move || {
                        write_image_layouts(&GuestLayerCache::new(&data_dir)?, &worktree, &images)
                    })
                },
            )
            .await?;
        let data_dir = self.data_dir.clone();
        let (key, revision) = (key.to_owned(), revision.to_owned());
        let (output, installed) = run_blocking(DISK_OPERATION, move || {
            let installed = crate::user_layers::checked_built_disk(
                &output,
                DISK_NAME,
                &revision,
                MAX_PREVIEW_SERVICE_DISK_BYTES,
            )
            .and_then(|built| {
                let disk =
                    PreviewServiceDisk { key, sha256: built.sha256, bytes: built.shipped_bytes };
                GuestLayerCache::new(&data_dir)?.install_preview_disk(disk, &output.layer)
            });
            Ok((output, installed))
        })
        .await?;
        output.finish(installed.is_ok()).await?;
        installed
    }
}

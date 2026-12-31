use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::microvm::backend::{AccountDisks, BUILD_CACHE_DISK_BYTES, GuestLayerDisk};
use agents::microvm::session::{SessionGateway, build_environment};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, PreviewImageRefusal, Result};
use shared_types::preview::PreviewIdentity;
use shared_types::preview_images::{
    MAX_PREVIEW_SERVICE_DISK_BYTES, PreviewImageBlob, PreviewImagePin,
};
use shared_types::preview_services::{PreviewPlanBuild, preview_services_vm_memory_bytes};
use store::SqlStore;
use store::account_disk::BuildCacheDisk;
use store::guest_layer_cache::{GuestLayerCache, PreviewServiceDisk};

use crate::agent_run_microvm::{LayerBuild, LayerBuildOutput, LayerBuildStopped, MicroVmBundle};
use crate::blocking::run_blocking;
use crate::guest_layers::NIX_BUILDER_LAYER_NAME;
use crate::preview::host_total_memory_bytes;
use crate::preview_build::{ContextBudget, copy_build_context};

const DISK_OPERATION: &str = "preview-service-disk";
const DISK_SLOT: &str = "user";
const DISK_NAME: &str = "services";
const BUILD_TASK_REF_PREFIX: &str = "preview-services:";
const NAME_FLAG: &str = "--name";
const REVISION_FLAG: &str = "--nixpkgs-revision";
const IMAGES_FLAG: &str = "--images";
const IMAGES_DIRECTORY: &str = "images";
const BUILDS_FLAG: &str = "--builds";
const BUILDS_FILE: &str = "builds.json";
const CONFIGS_FILE: &str = "images.json";
const CONTEXTS_DIRECTORY: &str = "contexts";
const BLOB_DIRECTORY: &str = "blobs/sha256";
const LAYOUT_FILE: &str = "oci-layout";
const LAYOUT_INDEX_FILE: &str = "index.json";
const MANIFEST_MEDIA_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";
const BUILD_CACHE_KEY_DOMAIN: &[u8] = b"gitvane-preview-build-cache-1";
const FIRST_BUILD_LINE: &str =
    "gitvane: the first build can take up to an hour. Later ones reuse it.\n";
const CACHE_IN_USE_LINE: &str =
    "gitvane: the kept build data is in use, this build runs without it.\n";
const CACHE_WITHOUT_ROOM_LINE: &str =
    "gitvane: the disk is too full to keep build data, this build runs without it.\n";
const MAX_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;
const GIBIBYTE: u64 = 1024 * 1024 * 1024;
const DISK_MANIFEST_ROOM_BYTES: u64 = 64 * 1024 * 1024;
const BUILD_SCRATCH_RESERVE_BYTES: u64 = 4 * GIBIBYTE;
const BUILD_SCRATCH_MAX_BYTES: u64 = 16 * GIBIBYTE;
const UNPACKED_PER_STORED_BYTE: u64 = 4;
const HEX_PAIR: usize = 2;
const BUILDER_MAX_VCPUS: usize = 4;
const HEX_RADIX: u32 = 16;
const SHA256_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceImage {
    pub service: String,
    pub pin: PreviewImagePin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceBuild {
    pub service: String,
    pub same: Vec<String>,
    pub build: PreviewPlanBuild,
    pub bases: Vec<(String, String)>,
}

impl ServiceBuild {
    fn names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.service).chain(&self.same)
    }
}

pub fn build_once(builds: Vec<ServiceBuild>) -> Vec<ServiceBuild> {
    let mut once: Vec<ServiceBuild> = Vec::new();
    for held in builds {
        match once.iter_mut().find(|first| first.build == held.build && first.bases == held.bases) {
            Some(first) => first.same.extend(held.names().cloned()),
            None => once.push(held),
        }
    }
    once
}

pub struct ServiceDiskSources {
    pub images: Vec<ServiceImage>,
    pub bases: Vec<ServiceImage>,
    pub builds: Vec<ServiceBuild>,
    pub tunnels: Vec<String>,
    pub cache_key: String,
    pub workspace: PathBuf,
    pub output: LayerBuildOutput,
}

pub struct ServiceDisk {
    pub layer: GuestLayerDisk,
    pub identity: String,
    pub configs: BTreeMap<String, Value>,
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

fn definitions(builds: &[ServiceBuild]) -> Value {
    builds
        .iter()
        .map(|held| {
            let args: BTreeMap<_, _> =
                held.build.args.iter().map(|(name, value)| (name, value.expose())).collect();
            let bases: Vec<_> = held
                .bases
                .iter()
                .map(|(reference, layout)| {
                    json!({"reference": reference, "layout": format!("{IMAGES_DIRECTORY}/{layout}")})
                })
                .collect();
            json!({
                "service": held.service,
                "same": held.same,
                "context": format!("{CONTEXTS_DIRECTORY}/{}", held.service),
                "dockerfile": held.build.dockerfile,
                "args": args,
                "target": held.build.target,
                "bases": bases,
            })
        })
        .collect()
}

fn unbuildable(service: &str, reason: &str) -> Error {
    Error::PreviewServiceRefused { service: service.to_owned(), reason: reason.to_owned() }
}

impl ServiceDiskSources {
    fn identity(&self, builder: &str) -> String {
        let fetched: Vec<_> = self.images.iter().chain(&self.bases).cloned().collect();
        let key = service_disk_key(&fetched, builder);
        if self.builds.is_empty() {
            return key;
        }
        let mut hasher = Sha256::new();
        hasher.update(key);
        hasher.update(definitions(&self.builds).to_string());
        format!("{:x}", hasher.finalize())
    }

    pub fn content_key(&self, identity: &str) -> Result<String> {
        if self.builds.is_empty() {
            return Ok(identity.to_owned());
        }
        let mut hasher = Sha256::new();
        hasher.update(identity);
        hasher.update(&self.cache_key);
        let mut budget = ContextBudget::default();
        for held in &self.builds {
            let context =
                copy_build_context(&self.workspace, &held.build.context, None, &mut budget)
                    .map_err(|reason| unbuildable(&held.service, reason))?;
            hasher.update(context);
        }
        Ok(format!("{:x}", hasher.finalize()))
    }

    fn write(&self, cache: &GuestLayerCache, root: &Path, cached: bool) -> Result<()> {
        write_image_layouts(cache, root, &self.images)?;
        write_image_layouts(cache, root, &self.bases)?;
        if self.builds.is_empty() {
            return Ok(());
        }
        let unwritten = |_: std::io::Error| refused(MicroVmRefusal::GuestLayerUnavailable);
        let mut budget = ContextBudget::default();
        for held in &self.builds {
            let target = root.join(CONTEXTS_DIRECTORY).join(&held.service);
            std::fs::create_dir_all(&target).map_err(unwritten)?;
            copy_build_context(&self.workspace, &held.build.context, Some(&target), &mut budget)
                .map_err(|reason| unbuildable(&held.service, reason))?;
        }
        let environment: BTreeMap<_, _> = build_environment()
            .map(|(name, value)| {
                (name.to_string_lossy().into_owned(), value.to_string_lossy().into_owned())
            })
            .collect();
        let document = json!({
            "environment": environment,
            "tunnels": self.tunnels,
            "cache": cached,
            "builds": definitions(&self.builds),
        });
        std::fs::write(root.join(BUILDS_FILE), document.to_string()).map_err(unwritten)
    }

    fn scratch_bytes(&self) -> u64 {
        if !self.builds.is_empty() {
            return BUILD_SCRATCH_MAX_BYTES;
        }
        build_scratch_bytes(&self.images)
    }

    fn arguments(&self, revision: &str) -> Vec<OsString> {
        let names: Vec<_> = self.images.iter().map(|image| image.service.as_str()).collect();
        let mut arguments = vec![NAME_FLAG, DISK_NAME, REVISION_FLAG, revision];
        let names = names.join(",");
        if !names.is_empty() {
            arguments.extend([IMAGES_FLAG, &names]);
        }
        if !self.builds.is_empty() {
            arguments.push(BUILDS_FLAG);
        }
        arguments.into_iter().map(OsString::from).collect()
    }
}

fn built_configs(path: &Path, builds: &[ServiceBuild]) -> Result<BTreeMap<String, Value>> {
    if builds.is_empty() {
        return Ok(BTreeMap::new());
    }
    let unread = || refused(MicroVmRefusal::GuestLayerUnavailable);
    let held = std::fs::symlink_metadata(path).map_err(|_| unread())?;
    if !held.is_file() || held.len() > MAX_DOCUMENT_BYTES {
        return Err(unread());
    }
    let bytes = std::fs::read(path).map_err(|_| unread())?;
    let mut configs: BTreeMap<String, Value> =
        serde_json::from_slice(&bytes).map_err(|_| unread())?;
    let names: BTreeSet<_> = builds.iter().flat_map(ServiceBuild::names).collect();
    configs.retain(|service, _| names.contains(service));
    match configs.len() == names.len() {
        true => Ok(configs),
        false => Err(unread()),
    }
}

fn build_scratch_bytes(images: &[ServiceImage]) -> u64 {
    let stored = images.iter().fold(0_u64, |total, image| total.saturating_add(image.pin.bytes()));
    stored
        .saturating_mul(UNPACKED_PER_STORED_BYTE)
        .saturating_add(BUILD_SCRATCH_RESERVE_BYTES)
        .min(BUILD_SCRATCH_MAX_BYTES)
}

pub fn build_cache_key(identity: &PreviewIdentity) -> String {
    let mut digest = Sha256::new();
    for part in [
        BUILD_CACHE_KEY_DOMAIN,
        identity.repository_identity.as_bytes(),
        identity.provider_repository_id.as_bytes(),
        identity.pull_request_id.as_bytes(),
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    format!("{:x}", digest.finalize())
}

fn builder_vcpus() -> Result<u8> {
    let unknown = || refused(MicroVmRefusal::GuestLayerUnavailable);
    let cores = std::thread::available_parallelism().map_err(|_| unknown())?.get();
    u8::try_from((cores / 2).clamp(1, BUILDER_MAX_VCPUS)).map_err(|_| unknown())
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

fn cached_disk(
    data_dir: &Path,
    key: &str,
) -> Result<Option<(GuestLayerDisk, BTreeMap<String, Value>)>> {
    let cache = GuestLayerCache::new(data_dir)?;
    let Some(disk) = cache.preview_disk(key)? else { return Ok(None) };
    let Some(path) = cache.verified_object(&disk.sha256, disk.bytes)? else { return Ok(None) };
    let lease = cache.lease_object(&disk.sha256)?;
    let digest = digest_bytes(&disk.sha256)?;
    let layer = GuestLayerDisk::new(DISK_SLOT.to_owned(), path, digest, disk.bytes)
        .with_lease(Arc::new(lease));
    Ok(Some((layer, disk.configs)))
}

impl ServiceDiskHost {
    async fn cached(&self, key: &str, identity: &str) -> Result<Option<ServiceDisk>> {
        let data_dir = self.data_dir.clone();
        let key = key.to_owned();
        let cached = run_blocking(DISK_OPERATION, move || cached_disk(&data_dir, &key)).await?;
        let identity = identity.to_owned();
        Ok(cached.map(|(layer, configs)| ServiceDisk { layer, identity, configs }))
    }

    pub async fn service_disk(
        &self,
        sources: ServiceDiskSources,
        stopped: LayerBuildStopped,
    ) -> Result<ServiceDisk> {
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
        let identity = sources.identity(&versions);
        let (sources, key) = {
            let identity = identity.clone();
            run_blocking(DISK_OPERATION, move || {
                let key = sources.content_key(&identity)?;
                Ok((sources, key))
            })
            .await?
        };
        let data_dir = self.data_dir.clone();
        let _operation = run_blocking(DISK_OPERATION, move || {
            GuestLayerCache::new(&data_dir)?.fetch_operation()
        })
        .await?;
        if let Some(disk) = self.cached(&key, &identity).await? {
            return Ok(disk);
        }
        self.build(sources, &key, &revision, (builder, stopped)).await?;
        self.cached(&key, &identity)
            .await?
            .ok_or_else(|| refused(MicroVmRefusal::GuestLayerUnavailable))
    }

    async fn build_cache(&self, sources: &ServiceDiskSources) -> Result<Option<AccountDisks>> {
        let (data_dir, key) = (self.data_dir.clone(), sources.cache_key.clone());
        let beside = sources
            .scratch_bytes()
            .saturating_add(ContextBudget::default().bytes)
            .saturating_add(MAX_PREVIEW_SERVICE_DISK_BYTES);
        let disk = run_blocking(DISK_OPERATION, move || {
            if !BuildCacheDisk::has_room(&data_dir, &key, BUILD_CACHE_DISK_BYTES, beside)? {
                return Ok(Err(CACHE_WITHOUT_ROOM_LINE));
            }
            let disk = BuildCacheDisk::lease(&data_dir, &key, BUILD_CACHE_DISK_BYTES)?;
            Ok(disk.ok_or(CACHE_IN_USE_LINE))
        })
        .await?;
        (sources.output)(FIRST_BUILD_LINE.as_bytes());
        let disk = match disk {
            Ok(disk) => disk,
            Err(line) => {
                (sources.output)(line.as_bytes());
                return Ok(None);
            }
        };
        let account = disk.path().to_path_buf();
        Ok(Some(AccountDisks { program: None, account, lease: Arc::new(disk) }))
    }

    async fn build(
        &self,
        sources: ServiceDiskSources,
        key: &str,
        revision: &str,
        (builder, stopped): (GuestLayerDisk, LayerBuildStopped),
    ) -> Result<()> {
        let memory = preview_services_vm_memory_bytes(host_total_memory_bytes()?);
        let bundle =
            MicroVmBundle::locate_for_user_layer_build(&self.resource_dir, &self.data_dir)?
                .with_capacity(memory, sources.scratch_bytes())?
                .with_vcpus(builder_vcpus()?)?;
        let data_disk = match sources.builds.is_empty() {
            true => None,
            false => self.build_cache(&sources).await?,
        };
        let cached = data_disk.is_some();
        let build = LayerBuild {
            data_disk,
            task_ref: format!("{BUILD_TASK_REF_PREFIX}{key}"),
            arguments: sources.arguments(revision),
            builder,
            progress: Arc::new(|_| Ok(())),
            stopped,
            output_limit: MAX_PREVIEW_SERVICE_DISK_BYTES.saturating_add(DISK_MANIFEST_ROOM_BYTES),
            output: Arc::clone(&sources.output),
        };
        let builds = sources.builds.clone();
        let data_dir = self.data_dir.clone();
        let output = bundle
            .run_layer_builder(
                Arc::clone(&self.store),
                Arc::clone(&self.gateway),
                build,
                move |worktree| {
                    run_blocking(DISK_OPERATION, move || {
                        sources.write(&GuestLayerCache::new(&data_dir)?, &worktree, cached)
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
                let configs = built_configs(&output.layer.with_file_name(CONFIGS_FILE), &builds)?;
                let disk = PreviewServiceDisk {
                    key,
                    sha256: built.sha256,
                    bytes: built.shipped_bytes,
                    configs,
                };
                GuestLayerCache::new(&data_dir)?.install_preview_disk(disk, &output.layer)
            });
            Ok((output, installed))
        })
        .await?;
        output.finish(installed.is_ok()).await?;
        installed
    }
}

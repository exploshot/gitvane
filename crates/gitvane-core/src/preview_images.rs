use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use providers::oci_images::{ImageSession, OciImages, PREVIEW_IMAGE_STAGING_NAME, ResolvedImage};
use sha2::{Digest, Sha256};
use shared_errors::{Error, PreviewImageRefusal, Result};
use shared_types::microvm::GuestArchitecture;
use shared_types::preview_images::{
    MAX_PREVIEW_IMAGES_BYTES, PreviewImageBlob, PreviewImagePin, PreviewImageReference,
    PreviewImageStatus, PreviewImagesState,
};
use store::guest_layer_cache::{GuestLayerCache, PreviewImageRecord};
use workspace_runtime::guest_layers::host_architecture;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, JobContext, named_job_for_scope};
use workspace_runtime::preview_images::PreviewImagePlan;

const FETCH_JOB: &str = "preview-image-fetch";
const WORKER_FAILED: &str = "preview image blocking worker failed";
const MAX_REFUSED_HOSTS: usize = 8;
const FETCH_TIME_LIMIT: Duration = Duration::from_secs(60 * 60);
const BYTES_PER_PROGRESS_UNIT: u64 = 1024 * 1024;
const APPROVAL_SEPARATOR: &str = "\n";

fn architecture() -> Result<&'static str> {
    Ok(match host_architecture()? {
        GuestArchitecture::Aarch64 => "arm64",
        GuestArchitecture::X86_64 => "amd64",
    })
}

#[derive(Clone)]
pub struct PreviewImages {
    data_dir: PathBuf,
    registry: OciImages,
}

impl PreviewImages {
    pub fn new(data_dir: &Path, registry: OciImages) -> Self {
        Self { data_dir: data_dir.to_path_buf(), registry }
    }

    pub fn public(data_dir: &Path) -> Self {
        Self::new(data_dir, OciImages::public())
    }

    async fn cached<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&GuestLayerCache) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || operation(&GuestLayerCache::new(&data_dir)?))
            .await
            .map_err(|_| Error::Validation { reason: WORKER_FAILED.to_owned() })?
    }

    async fn record(&self, plan: &PreviewImagePlan) -> Result<PreviewImageRecord> {
        let key = plan.key.clone();
        let record = self.cached(move |cache| cache.preview_images(&key)).await?;
        Ok(match record {
            Some(record) if record.proposal_sha256 == plan.proposal_sha256 => record,
            _ => PreviewImageRecord::default(),
        })
    }

    async fn update(
        &self,
        plan: &PreviewImagePlan,
        change: impl FnOnce(&mut PreviewImageRecord) + Send + 'static,
    ) -> Result<()> {
        let key = plan.key.clone();
        self.cached(move |cache| cache.update_preview_images(&key, change)).await
    }

    pub async fn state(&self, plan: &PreviewImagePlan) -> Result<PreviewImagesState> {
        let record = self.record(plan).await?;
        let mut hosts: BTreeSet<String> = record.refused.iter().cloned().collect();
        for image in plan.images.keys() {
            let reference =
                PreviewImageReference::parse(image).ok_or_else(|| Error::PreviewImage {
                    image: image.clone(),
                    refusal: PreviewImageRefusal::Reference,
                })?;
            hosts.extend(reference.registry_hosts());
        }
        let hosts: Vec<_> = hosts.into_iter().collect();
        let architecture = architecture()?;
        let mut images = Vec::new();
        for (image, services) in &plan.images {
            let pin = record
                .pins
                .iter()
                .find(|pin| pin.image == *image && pin.architecture == architecture)
                .cloned();
            let present = match pin.clone() {
                Some(pin) => {
                    self.cached(move |cache| {
                        for blob in pin.blobs() {
                            if !cache.preview_blob_on_disk(blob)? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    })
                    .await?
                }
                None => false,
            };
            images.push(PreviewImageStatus {
                image: image.clone(),
                services: services.iter().cloned().collect(),
                digest: pin.as_ref().map(|pin| pin.digest.clone()),
                bytes: pin.as_ref().map(PreviewImagePin::bytes),
                present,
            });
        }
        let mut approval = Sha256::new();
        for part in [&plan.proposal_sha256].into_iter().chain(&hosts).chain(plan.images.keys()) {
            approval.update(part);
            approval.update(APPROVAL_SEPARATOR);
        }
        Ok(PreviewImagesState {
            approval_sha256: format!("{:x}", approval.finalize()),
            architecture: architecture.to_owned(),
            approved: plan.configuration_approved && record.hosts == hosts,
            hosts,
            images,
        })
    }

    pub async fn approve(&self, plan: &PreviewImagePlan, expected_approval: &str) -> Result<()> {
        if !plan.configuration_approved {
            return Err(plan.first_refused(PreviewImageRefusal::NotApproved));
        }
        let state = self.state(plan).await?;
        if state.approval_sha256 != expected_approval {
            return Err(Error::PreviewProposalStale);
        }
        let digest = plan.proposal_sha256.clone();
        self.update(plan, move |record| {
            if record.proposal_sha256 != digest {
                record.refused.clear();
                record.pins.clear();
                record.proposal_sha256 = digest;
            }
            record.hosts = state.hosts;
        })
        .await
    }

    pub async fn schedule_fetch(
        &self,
        scheduler: &GitScheduler,
        plan: PreviewImagePlan,
    ) -> Result<PreviewImagesState> {
        let owner = format!("{}{APPROVAL_SEPARATOR}{}", plan.key, plan.proposal_sha256);
        let scope = self.data_dir.join(format!("{FETCH_JOB}:{:x}", Sha256::digest(owner)));
        let job = named_job_for_scope(FETCH_JOB, &scope)?;
        let images = self.clone();
        scheduler
            .run(
                GitOperationKind::BackgroundTransportMutation,
                Some(scope),
                Some(job),
                move |context| {
                    tokio::runtime::Handle::current().block_on(images.fetch(&plan, Some(&context)))
                },
            )
            .await
    }

    pub async fn fetch(
        &self,
        plan: &PreviewImagePlan,
        context: Option<&JobContext>,
    ) -> Result<PreviewImagesState> {
        let state = self.state(plan).await?;
        if !state.approved {
            return Err(plan.first_refused(PreviewImageRefusal::NotApproved));
        }
        let _operation = self.cached(GuestLayerCache::fetch_operation).await?;
        tokio::time::timeout(FETCH_TIME_LIMIT, self.download(plan, &state.hosts, context))
            .await
            .map_err(|_| plan.first_refused(PreviewImageRefusal::TimedOut))??;
        self.state(plan).await
    }

    async fn download(
        &self,
        plan: &PreviewImagePlan,
        hosts: &[String],
        context: Option<&JobContext>,
    ) -> Result<()> {
        let architecture = architecture()?;
        let record = self.record(plan).await?;
        let mut resolved = Vec::new();
        let mut blobs = BTreeMap::new();
        for image in plan.images.keys() {
            let session = ImageSession::new(image, hosts)?;
            let found = self.registry.resolve(&session, architecture).await;
            let found = self.remember_refused_host(plan, found).await?;
            let moved = record.pins.iter().any(|pin| {
                pin.image == *image
                    && pin.architecture == architecture
                    && pin.digest != found.pin.digest
            });
            if moved {
                let moved = image.clone();
                self.update(plan, move |record| {
                    record.hosts.clear();
                    record.pins.retain(|pin| pin.image != moved);
                })
                .await?;
                let refusal = PreviewImageRefusal::TagMoved;
                return Err(Error::PreviewImage { image: image.clone(), refusal });
            }
            for blob in found.pin.blobs() {
                let held = blobs.insert(blob.digest.clone(), blob.bytes);
                if held.is_some_and(|held| held != blob.bytes) {
                    let refusal = PreviewImageRefusal::Malformed;
                    return Err(Error::PreviewImage { image: image.clone(), refusal });
                }
            }
            let total = blobs.values().fold(0_u64, |sum, bytes| sum.saturating_add(*bytes));
            if total > MAX_PREVIEW_IMAGES_BYTES {
                let refusal = PreviewImageRefusal::TooLarge;
                return Err(Error::PreviewImage { image: image.clone(), refusal });
            }
            resolved.push((session, found));
        }
        let pins: Vec<_> = resolved.iter().map(|(_, found)| found.pin.clone()).collect();
        self.update(plan, move |record| {
            record.pins.retain(|held| !pins.iter().any(|pin| pin.image == held.image));
            record.pins.extend(pins);
        })
        .await?;
        let units = |bytes: u64| {
            u32::try_from(bytes.div_ceil(BYTES_PER_PROGRESS_UNIT))
                .map_err(|_| plan.first_refused(PreviewImageRefusal::TooLarge))
        };
        let total = resolved.iter().try_fold(0_u32, |sum, (_, image)| {
            Ok::<_, Error>(sum.saturating_add(units(image.pin.bytes())?))
        })?;
        let mut done = 0_u32;
        for (session, image) in resolved {
            let ResolvedImage { pin, manifest, config } = image;
            self.keep_document(&pin.manifest, manifest).await?;
            self.keep_document(&pin.config, config).await?;
            for layer in &pin.layers {
                let fetched = self.keep_layer(&session, layer).await;
                self.remember_refused_host(plan, fetched).await?;
                done = done.saturating_add(units(layer.bytes)?).min(total);
                if let Some(context) = context {
                    context.report(done, Some(total))?;
                }
            }
        }
        Ok(())
    }

    async fn remember_refused_host<T>(
        &self,
        plan: &PreviewImagePlan,
        outcome: Result<T>,
    ) -> Result<T> {
        if let Err(Error::PreviewImage {
            refusal: PreviewImageRefusal::HostNotApproved { host },
            ..
        }) = &outcome
        {
            let host = host.clone();
            self.update(plan, move |record| {
                if record.refused.len() < MAX_REFUSED_HOSTS && !record.refused.contains(&host) {
                    record.refused.push(host);
                }
            })
            .await?;
        }
        outcome
    }

    async fn holds(&self, blob: &PreviewImageBlob) -> Result<bool> {
        let blob = blob.clone();
        self.cached(move |cache| Ok(cache.verified_object(&blob.digest, blob.bytes)?.is_some()))
            .await
    }

    async fn keep_document(&self, blob: &PreviewImageBlob, bytes: Vec<u8>) -> Result<()> {
        if self.holds(blob).await? {
            return Ok(());
        }
        let blob = blob.clone();
        self.cached(move |cache| {
            let staging = cache.staging(&blob.digest)?;
            let name = PREVIEW_IMAGE_STAGING_NAME;
            if !staging.completed(name, &blob.digest, blob.bytes)? {
                staging.write_document(name, &blob.digest, &bytes)?;
            }
            cache.install_preview_blob(&blob, &staging.path().join(name))?;
            cache.clear_staging(&blob.digest)
        })
        .await
    }

    async fn keep_layer(&self, session: &ImageSession<'_>, blob: &PreviewImageBlob) -> Result<()> {
        if self.holds(blob).await? {
            return Ok(());
        }
        let digest = blob.digest.clone();
        let staging = self.cached(move |cache| cache.staging(&digest)).await?;
        self.registry.download(session, blob, &staging).await?;
        let blob = blob.clone();
        self.cached(move |cache| {
            let source = staging.path().join(PREVIEW_IMAGE_STAGING_NAME);
            cache.install_preview_blob(&blob, &source)?;
            cache.clear_staging(&blob.digest)
        })
        .await
    }
}

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::future::Future;
use std::pin::Pin;

const REFERENCE_PREFIX: &str = "ghcr.io/exploshot/gitvane-agent-guest@sha256:";
const RELEASE_REGISTRY_ORIGIN: &str = "https://ghcr.io";
const RELEASE_REPOSITORY_PATH: &str = "exploshot/gitvane-agent-guest";
#[cfg(debug_assertions)]
const DEV_REPOSITORY_SUFFIX: &str = "/gitvane-agent-guest";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Clone)]
pub struct GuestArtifactPin {
    reference: String,
    digest_offset: usize,
    registry_origin: String,
    repository_path: String,
    dev: bool,
    manifest_sha256: String,
    manifest_bytes: u64,
}

impl GuestArtifactPin {
    pub fn new(reference: &str, manifest_sha256: &str, manifest_bytes: u64) -> Result<Self> {
        let digest = reference.strip_prefix(REFERENCE_PREFIX).ok_or_else(invalid)?;
        if !valid_digest(digest)
            || !valid_digest(manifest_sha256)
            || !(1..=MAX_MANIFEST_BYTES).contains(&manifest_bytes)
        {
            return Err(invalid());
        }
        Ok(Self {
            reference: reference.to_owned(),
            digest_offset: REFERENCE_PREFIX.len(),
            registry_origin: RELEASE_REGISTRY_ORIGIN.to_owned(),
            repository_path: RELEASE_REPOSITORY_PATH.to_owned(),
            dev: false,
            manifest_sha256: manifest_sha256.to_owned(),
            manifest_bytes,
        })
    }

    #[cfg(debug_assertions)]
    pub fn new_dev(
        reference: &str,
        manifest_sha256: &str,
        manifest_bytes: u64,
        repository: &str,
    ) -> Result<Self> {
        let host = repository.strip_suffix(DEV_REPOSITORY_SUFFIX).ok_or_else(invalid)?;
        let prefix = format!("{repository}@sha256:");
        let digest = reference.strip_prefix(&prefix).ok_or_else(invalid)?;
        if host.is_empty()
            || host.contains('/')
            || !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))
            || !valid_digest(digest)
            || !valid_digest(manifest_sha256)
            || !(1..=MAX_MANIFEST_BYTES).contains(&manifest_bytes)
        {
            return Err(invalid());
        }
        Ok(Self {
            reference: reference.to_owned(),
            digest_offset: prefix.len(),
            registry_origin: format!("https://{host}"),
            repository_path: DEV_REPOSITORY_SUFFIX.trim_start_matches('/').to_owned(),
            dev: true,
            manifest_sha256: manifest_sha256.to_owned(),
            manifest_bytes,
        })
    }

    pub fn manifest_sha256(&self) -> &str {
        &self.manifest_sha256
    }

    pub fn manifest_bytes(&self) -> u64 {
        self.manifest_bytes
    }

    pub fn oci_digest(&self) -> &str {
        &self.reference[self.digest_offset..]
    }

    pub fn registry_origin(&self) -> &str {
        &self.registry_origin
    }

    pub fn repository_path(&self) -> &str {
        &self.repository_path
    }

    pub fn is_dev(&self) -> bool {
        self.dev
    }
}

pub type GuestLayerFetchFuture<'a> = Pin<Box<dyn Future<Output = Result<u64>> + Send + 'a>>;

pub trait GuestLayerFetch<S>: Send + Sync {
    fn fetch<'a>(
        &'a self,
        pin: &'a GuestArtifactPin,
        name: &'a str,
        staging: &'a S,
    ) -> GuestLayerFetchFuture<'a>;
}

pub fn valid_digest(digest: &str) -> bool {
    digest.len() == SHA256_HEX_BYTES
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn invalid() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::InvalidGuestDigest,
    }
}

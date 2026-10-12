use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::future::Future;
use std::pin::Pin;

const REFERENCE_PREFIX: &str = "ghcr.io/exploshot/gitvane-agent-guest@sha256:";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const SHA256_HEX_BYTES: usize = 64;

#[derive(Clone)]
pub struct GuestArtifactPin {
    reference: String,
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
        &self.reference[REFERENCE_PREFIX.len()..]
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

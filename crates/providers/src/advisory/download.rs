use std::fs::File;
use std::future::Future;
use std::io::{Seek, SeekFrom, Write};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::{
    StatusCode, Url,
    header::{CONTENT_ENCODING, HeaderMap},
};
use sha2::{Digest, Sha256};
use shared_errors::{DependencyInsightsRejection, Result};
use shared_types::dependency_insights::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, AdvisoryFreshness, AdvisoryProvenance, AdvisorySourceKind,
    Ecosystem, MAX_ADVISORY_BUNDLE_BYTES,
};

use super::{ArchiveInspection, inspect_archive, invalid, rejected};
use crate::transport::{
    conditional::{RequestKey, ValidatorCache, ValidatorCapture},
    origin::InstanceOrigin,
};

pub const OSV_BULK_ORIGIN_ALLOWLIST: [&str; 1] =
    ["https://storage.googleapis.com/osv-vulnerabilities"];
pub const ADVISORY_BUNDLE_DEADLINE_SECONDS: u64 = 1_800;
const CONNECT_TIMEOUT_SECONDS: u64 = 10;
const BUNDLE_FILE: &str = "all.zip";
const VALIDATOR_SCOPE: &str = "osv-bulk-export";
const USER_AGENT: &str = "GitVane/0.1";
const INVALID_REVALIDATION: &str = "invalid advisory revalidation timestamp";
const BUNDLE_ID: &str = "osv-bundle";
const IDENTITY_ENCODING: &str = "identity";

pub type BundleFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub trait BundleBody: Send {
    fn next_chunk(&mut self) -> BundleFuture<'_, Option<Vec<u8>>>;
}

pub struct AdvisoryResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub content_length: Option<u64>,
    pub body: Box<dyn BundleBody>,
}

pub trait AdvisoryTransport: Send + Sync {
    fn get(&self, url: Url, headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse>;
}

pub type FirstRequestAnnouncer = Arc<dyn Fn() + Send + Sync>;

pub struct ReqwestAdvisoryTransport {
    client: reqwest::Client,
    announcer: Option<FirstRequestAnnouncer>,
    announced: AtomicBool,
}

impl ReqwestAdvisoryTransport {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .https_only(true)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .timeout(Duration::from_secs(ADVISORY_BUNDLE_DEADLINE_SECONDS))
            .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECONDS))
            .no_proxy()
            .user_agent(USER_AGENT)
            .build()
            .map_err(|_| invalid(BUNDLE_ID, "cannot construct HTTPS client"))?;
        Ok(Self { client, announcer: None, announced: AtomicBool::new(false) })
    }

    pub fn announcing_first_request(mut self, announcer: FirstRequestAnnouncer) -> Self {
        self.announcer = Some(announcer);
        self
    }
}

struct ResponseBody(reqwest::Response);

impl BundleBody for ResponseBody {
    fn next_chunk(&mut self) -> BundleFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            self.0
                .chunk()
                .await
                .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
                .map_err(|_| invalid(BUNDLE_ID, "bundle body interrupted"))
        })
    }
}

impl AdvisoryTransport for ReqwestAdvisoryTransport {
    fn get(&self, url: Url, headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async move {
            if let Some(announcer) = &self.announcer
                && !self.announced.swap(true, Ordering::AcqRel)
            {
                announcer();
            }
            let response = self
                .client
                .get(url)
                .headers(headers)
                .header(reqwest::header::ACCEPT_ENCODING, IDENTITY_ENCODING)
                .send()
                .await
                .map_err(|_| invalid(BUNDLE_ID, "bundle request failed"))?;
            Ok(AdvisoryResponse {
                status: response.status(),
                headers: response.headers().clone(),
                content_length: response.content_length(),
                body: Box::new(ResponseBody(response)),
            })
        })
    }
}

pub struct BundleRequest<'a> {
    pub origin: &'a str,
    pub ecosystem: Ecosystem,
    pub byte_budget: u64,
    pub fetched_at_millis: i64,
    pub previous: Option<&'a AdvisoryProvenance>,
    pub expected_sha256: Option<&'a str>,
}

#[derive(Debug)]
pub struct StagedAdvisoryBundle {
    pub ecosystem: Ecosystem,
    pub provenance: AdvisoryProvenance,
    pub compressed_bytes: u64,
    pub inspection: ArchiveInspection,
    pub pending_validator: ValidatorCapture,
    file: File,
}

impl StagedAdvisoryBundle {
    pub fn packages(&mut self) -> Result<super::AdvisoryPackages<&mut File>> {
        if self.provenance.freshness == AdvisoryFreshness::Invalid {
            return Err(invalid(BUNDLE_ID, "invalid archive cannot be ingested"));
        }
        super::AdvisoryPackages::verified(&mut self.file, self.ecosystem)
    }

    pub fn into_reader(mut self) -> Result<File> {
        self.file.rewind().map_err(|error| invalid(BUNDLE_ID, error))?;
        Ok(self.file)
    }
}

#[derive(Debug)]
pub enum AdvisoryDownload {
    NotModified { provenance: AdvisoryProvenance, transferred_bytes: u64 },
    Staged(StagedAdvisoryBundle),
}

pub async fn download_bundle(
    transport: &dyn AdvisoryTransport,
    validators: &ValidatorCache,
    request: BundleRequest<'_>,
) -> Result<AdvisoryDownload> {
    tokio::time::timeout(
        Duration::from_secs(ADVISORY_BUNDLE_DEADLINE_SECONDS),
        download(transport, validators, request),
    )
    .await
    .map_err(|_| invalid(BUNDLE_ID, "bundle deadline exceeded"))?
}

async fn download(
    transport: &dyn AdvisoryTransport,
    validators: &ValidatorCache,
    request: BundleRequest<'_>,
) -> Result<AdvisoryDownload> {
    let started = Instant::now();
    if !OSV_BULK_ORIGIN_ALLOWLIST.contains(&request.origin) {
        return Err(rejected(DependencyInsightsRejection::BundleOriginRejected {
            origin: request
                .origin
                .chars()
                .take(crate::transport::origin::MAX_ORIGIN_BYTES)
                .collect(),
        }));
    }
    if request.expected_sha256.is_some_and(|digest| !valid_digest(digest)) {
        return Err(invalid(BUNDLE_ID, "expected digest is malformed"));
    }
    if request.fetched_at_millis < 0 {
        return Err(invalid(BUNDLE_ID, "negative fetch timestamp"));
    }
    let origin = InstanceOrigin::parse(request.origin)?;
    let ecosystem = match request.ecosystem {
        Ecosystem::Npm => "npm",
        Ecosystem::CratesIo => "crates.io",
    };
    let url = origin.resolve(&[ecosystem, BUNDLE_FILE], &[])?;
    let key = RequestKey::for_url(&url)?;
    let previous = request.previous.filter(|value| {
        value.freshness != AdvisoryFreshness::Absent
            && value.freshness != AdvisoryFreshness::Invalid
            && value.bundle_revision_sha256.as_ref().is_some_and(|digest| valid_digest(digest))
    });
    let cached = if previous.is_some() { validators.lookup(&key)? } else { None };
    let headers = match &cached {
        Some(value) => value.request_headers()?,
        None => HeaderMap::new(),
    };
    let mut response = transport.get(url, headers).await?;
    if response.status == StatusCode::NOT_MODIFIED {
        let provenance = previous
            .filter(|_| cached.is_some())
            .ok_or_else(|| invalid(BUNDLE_ID, "unsolicited not-modified response"))?;
        if let Some(expected) = request.expected_sha256
            && !provenance
                .bundle_revision_sha256
                .as_deref()
                .is_some_and(|observed| observed.eq_ignore_ascii_case(expected))
        {
            return Err(invalid(BUNDLE_ID, "not-modified revision does not match expected digest"));
        }
        let fetched_at =
            provenance.fetched_at_millis.ok_or_else(|| invalid(BUNDLE_ID, INVALID_REVALIDATION))?;
        if request.fetched_at_millis < fetched_at {
            return Err(invalid(BUNDLE_ID, INVALID_REVALIDATION));
        }
        let provenance = AdvisoryProvenance {
            fetched_at_millis: Some(request.fetched_at_millis),
            freshness: AdvisoryFreshness::Fresh,
            ..provenance.clone()
        };
        return Ok(AdvisoryDownload::NotModified { provenance, transferred_bytes: 0 });
    }
    if response.status != StatusCode::OK {
        return Err(invalid(BUNDLE_ID, format!("unexpected HTTP status {}", response.status)));
    }
    if response.headers.get(CONTENT_ENCODING).is_some_and(|value| value != IDENTITY_ENCODING) {
        return Err(invalid(BUNDLE_ID, "encoded bundle responses are forbidden"));
    }
    let limit = request.byte_budget.min(MAX_ADVISORY_BUNDLE_BYTES);
    if let Some(length) = response.content_length {
        check_budget(length, limit)?;
    }
    let mut file = tempfile::tempfile().map_err(|error| invalid(BUNDLE_ID, error))?;
    let mut hash = Sha256::new();
    let mut bytes = 0_u64;
    while let Some(chunk) = response.body.next_chunk().await? {
        if started.elapsed() >= Duration::from_secs(ADVISORY_BUNDLE_DEADLINE_SECONDS) {
            return Err(invalid(BUNDLE_ID, "bundle deadline exceeded"));
        }
        bytes = bytes
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| invalid(BUNDLE_ID, "download byte count overflow"))?;
        check_budget(bytes, limit)?;
        file.write_all(&chunk).map_err(|error| invalid(BUNDLE_ID, error))?;
        hash.update(&chunk);
    }
    if response.content_length.is_some_and(|length| length != bytes) {
        return Err(invalid(BUNDLE_ID, "bundle content length mismatch"));
    }
    let digest = format!("{:x}", hash.finalize());
    if let Some(expected) = request.expected_sha256
        && !expected.eq_ignore_ascii_case(&digest)
    {
        return Err(rejected(DependencyInsightsRejection::BundleDigestMismatch {
            expected: expected.to_owned(),
            observed: digest,
        }));
    }
    file.seek(SeekFrom::Start(0)).map_err(|error| invalid(BUNDLE_ID, error))?;
    let ecosystem = request.ecosystem;
    let (file, inspection) = tokio::task::spawn_blocking(move || {
        let inspection = inspect_archive(&mut file, ecosystem)?;
        Ok::<_, shared_errors::Error>((file, inspection))
    })
    .await
    .map_err(|_| invalid(BUNDLE_ID, "archive inspection worker failed"))??;
    if started.elapsed() >= Duration::from_secs(ADVISORY_BUNDLE_DEADLINE_SECONDS) {
        return Err(invalid(BUNDLE_ID, "bundle deadline exceeded"));
    }
    let freshness = if inspection.invalid_ratio() {
        AdvisoryFreshness::Invalid
    } else {
        AdvisoryFreshness::Fresh
    };
    let provenance = AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: Some(digest),
        fetched_at_millis: Some(request.fetched_at_millis),
        freshness,
    };
    let pending_validator = ValidatorCache::capture(
        VALIDATOR_SCOPE,
        &key,
        &response.headers,
        request.fetched_at_millis,
    )?;
    Ok(AdvisoryDownload::Staged(StagedAdvisoryBundle {
        ecosystem: request.ecosystem,
        provenance,
        compressed_bytes: bytes,
        inspection,
        pending_validator,
        file,
    }))
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == ADVISORY_BUNDLE_DIGEST_HEX_LENGTH
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn check_budget(bytes: u64, limit: u64) -> Result<()> {
    if bytes > limit {
        return Err(rejected(DependencyInsightsRejection::BundleOverBudget { bytes, limit }));
    }
    Ok(())
}

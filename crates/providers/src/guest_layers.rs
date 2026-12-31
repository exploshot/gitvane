use crate::contract::auth::ApiToken;
use futures_util::{Stream, StreamExt};
use reqwest::{Client, ClientBuilder, StatusCode, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, GuestFetchFailure, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_artifact::{
    GuestArtifactPin, GuestLayerFetch, GuestLayerFetchFuture, valid_digest,
};
use shared_types::guest_package::{GUEST_BLOB_PATH_PREFIX, GUEST_TOKEN_ENDPOINT};
use shared_types::host_program::HostProgramPin;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use store::guest_layer_cache::GuestLayerStaging;

const RELEASE_REGISTRY_HOST: &str = "ghcr.io";
const MAX_RELEASE_REDIRECTS: usize = 3;
const ARTIFACT_TYPE: &str = "application/vnd.gitvane.agent-guest.v2";
const OCI_MANIFEST_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";
const TITLE_ANNOTATION: &str = "org.opencontainers.image.title";
const KERNEL_TYPE: &str = "application/vnd.gitvane.agent-guest.kernel.v1";
const ROOTFS_TYPE: &str = "application/vnd.gitvane.agent-guest.squashfs.v1";
const LAYER_TYPE: &str = "application/vnd.gitvane.agent-guest.layer-squashfs.v1";
const MANIFEST_TYPE: &str = "application/vnd.gitvane.agent-guest.manifest.v1+json";
const REPORT_TYPE: &str = "application/vnd.gitvane.agent-guest.size-report.v1+json";
const BASE_FILES: [&str; 4] = ["kernel", "rootfs.squashfs", "manifest.json", "size-report.json"];
const LAYER_FILES: [&str; 3] = ["layer.squashfs", "manifest.json", "size-report.json"];
const LICENCE_TYPE: &str = "application/vnd.gitvane.agent-guest.licenses.v1.tar+gzip";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_BASE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_LAYER_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_TOKEN_BYTES: u64 = 16 * 1024;
pub const MAX_BLOB_ATTEMPTS: usize = 2;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(1800);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LOCAL_BLOB_DIRECTORY: &str = "blobs/sha256";
const USER_AGENT: &str = "GitVane/0.1";
const BLOCKING_WORKER_FAILED: &str = "guest layer blocking worker failed";
const PROXY_VARIABLES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
const NO_PROXY_VARIABLES: [&str; 2] = ["NO_PROXY", "no_proxy"];
const PROXY_SCHEMES: [&str; 4] = ["http", "https", "socks5", "socks5h"];

#[derive(Deserialize)]
struct TokenResponse {
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OciManifest {
    artifact_type: String,
    layers: Vec<OciDescriptor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OciDescriptor {
    media_type: String,
    digest: String,
    size: u64,
    annotations: std::collections::HashMap<String, String>,
}

pub type GuestRegistryCredentialStream<'a> =
    Pin<Box<dyn Stream<Item = Result<(String, ApiToken)>> + Send + 'a>>;

pub trait GuestRegistryCredentials: Send + Sync {
    fn credentials(&self) -> Result<GuestRegistryCredentialStream<'_>>;
}

pub struct GuestLayerFetcher {
    client: Client,
    credentials: Option<Arc<dyn GuestRegistryCredentials>>,
}

impl GuestLayerFetcher {
    pub fn new() -> Result<Self> {
        let builder = Client::builder()
            .retry(reqwest::retry::never())
            .https_only(true)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(USER_AGENT);
        Self::with_proxy_environment(builder, |name| match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => {
                Err(fetch_failed(GuestFetchFailure::ClientUnavailable))
            }
        })
    }

    pub fn with_proxy_environment(
        builder: ClientBuilder,
        lookup: impl Fn(&str) -> Result<Option<String>>,
    ) -> Result<Self> {
        let mut builder = builder.no_proxy();
        if let Some(origin) = proxy_origin(&lookup)? {
            let bypass = no_proxy_rules(&lookup)?;
            let proxy = reqwest::Proxy::all(origin)
                .map_err(|_| fetch_failed(GuestFetchFailure::ClientUnavailable))?
                .no_proxy(bypass);
            builder = builder.proxy(proxy);
        }
        Self::with_client_builder(builder)
    }

    pub fn with_client_builder(builder: ClientBuilder) -> Result<Self> {
        let client = builder
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let release_request = attempt.previous().first().is_some_and(|initial| {
                    initial.scheme() == "https"
                        && initial.host_str() == Some(RELEASE_REGISTRY_HOST)
                        && initial.path().starts_with(GUEST_BLOB_PATH_PREFIX)
                });
                if release_request && attempt.url().scheme() == "https" {
                    reqwest::redirect::Policy::limited(MAX_RELEASE_REDIRECTS).redirect(attempt)
                } else {
                    attempt.stop()
                }
            }))
            .build()
            .map_err(|_| fetch_failed(GuestFetchFailure::ClientUnavailable))?;
        Ok(Self { client, credentials: None })
    }

    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    pub fn with_credentials(mut self, credentials: Arc<dyn GuestRegistryCredentials>) -> Self {
        self.credentials = Some(credentials);
        self
    }

    async fn readable_manifest(&self, manifest_url: &str) -> Result<(String, reqwest::Response)> {
        let anonymous = match self.manifest_as(manifest_url, None).await {
            Ok(Some(access)) => return Ok(access),
            Ok(None) => None,
            Err(error) if is_limited(&error) || is_absent(&error) => Some(error),
            Err(error) => return Err(error),
        };
        let mut unusable = None;
        let mut tried = Vec::new();
        if let Some(provider) = &self.credentials {
            let mut credentials = provider.credentials()?;
            while let Some(credential) = credentials.next().await {
                let (login, token) = match credential {
                    Ok(credential) => credential,
                    Err(error) => {
                        unusable.get_or_insert(error);
                        continue;
                    }
                };
                let secret = std::str::from_utf8(token.expose_bytes()).map_err(|_| malformed())?;
                let account = Some((login.as_str(), secret));
                if let Some(access) = self.manifest_as(manifest_url, account).await? {
                    return Ok(access);
                }
                tried.push(login);
            }
        }
        let limited = match anonymous {
            Some(absent) if is_absent(&absent) => return Err(absent),
            other => other,
        };
        if !tried.is_empty() {
            return Err(Error::GuestImageAccessDenied { accounts: tried.join(", ") });
        }
        match unusable.or(limited) {
            Some(error) => Err(error),
            None => Err(package_access_required()),
        }
    }

    async fn manifest_as(
        &self,
        manifest_url: &str,
        account: Option<(&str, &str)>,
    ) -> Result<Option<(String, reqwest::Response)>> {
        let mut request = self.client.get(GUEST_TOKEN_ENDPOINT);
        if let Some((login, secret)) = account {
            request = request.basic_auth(login, Some(secret));
        }
        let response = request.send().await.map_err(|_| registry_unreachable())?;
        if access_denied(response.status()) {
            return Ok(None);
        }
        if response.status() != StatusCode::OK {
            return Err(fetch_failed(GuestFetchFailure::TokenRefused {
                status: response.status().as_u16(),
            }));
        }
        let bytes = read_response_bounded(response, MAX_TOKEN_BYTES).await?;
        let token: TokenResponse = serde_json::from_slice(&bytes).map_err(|_| malformed())?;
        if token.token.is_empty() {
            return Err(malformed());
        }
        let manifest = self.request_manifest(manifest_url, &token.token).await?;
        if account.is_none() && manifest.status() == StatusCode::NOT_FOUND {
            return Err(fetch_failed(GuestFetchFailure::ManifestRefused {
                status: manifest.status().as_u16(),
            }));
        }
        if access_denied(manifest.status()) || manifest.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if limited_status(manifest.status()) {
            return Err(fetch_failed(GuestFetchFailure::ManifestRefused {
                status: manifest.status().as_u16(),
            }));
        }
        Ok(Some((token.token, manifest)))
    }

    async fn request_manifest(&self, manifest_url: &str, token: &str) -> Result<reqwest::Response> {
        let mut request = self.client.get(manifest_url).header(header::ACCEPT, OCI_MANIFEST_TYPE);
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        request.send().await.map_err(|_| registry_unreachable())
    }

    pub async fn fetch(
        &self,
        pin: &GuestArtifactPin,
        name: &str,
        staging: &GuestLayerStaging,
    ) -> Result<u64> {
        let expected_files = expected_files(name)?;
        let registry = pin.registry_origin();
        let repository = pin.repository_path();
        let manifest_url =
            format!("{registry}/v2/{repository}/manifests/sha256:{}", pin.oci_digest());
        let (token, response) = if pin.is_dev() {
            (String::new(), self.request_manifest(&manifest_url, "").await?)
        } else {
            self.readable_manifest(&manifest_url).await?
        };
        if response.status() != StatusCode::OK {
            return Err(fetch_failed(GuestFetchFailure::ManifestRefused {
                status: response.status().as_u16(),
            }));
        }
        let bytes = read_response_bounded(response, MAX_MANIFEST_BYTES).await?;
        let expected_digest = pin.oci_digest().to_owned();
        let (bytes, matches_digest) = tokio::task::spawn_blocking(move || {
            let matches_digest = format!("{:x}", Sha256::digest(&bytes)) == expected_digest;
            (bytes, matches_digest)
        })
        .await
        .map_err(|_| worker_failed())?;
        if !matches_digest {
            return Err(invalid());
        }
        let (blobs, pinned_manifest_bytes) = plan_blobs(&bytes, pin, expected_files)?;
        for blob in blobs {
            let blob_url = format!("{registry}/v2/{repository}/blobs/sha256:{}", blob.digest);
            self.download_blob(&blob_url, &token, &blob.digest, blob.size, &blob.title, staging)
                .await?;
        }
        Ok(pinned_manifest_bytes)
    }

    pub async fn download_blob(
        &self,
        blob_url: &str,
        token: &str,
        digest: &str,
        size: u64,
        name: &str,
        staging: &GuestLayerStaging,
    ) -> Result<()> {
        let send = |offset: u64| {
            let mut request = self.client.get(blob_url).header(header::ACCEPT_ENCODING, "identity");
            if !token.is_empty() {
                request = request.bearer_auth(token);
            }
            if offset > 0 {
                request = request.header(header::RANGE, format!("bytes={offset}-"));
            }
            async move {
                let response = request.send().await.map_err(|_| registry_unreachable())?;
                require_package_access(response.status(), token)?;
                Ok(response)
            }
        };
        resumable_blob(send, digest, size, name, staging).await
    }
}

pub(crate) async fn resumable_blob<F, R>(
    send: F,
    digest: &str,
    size: u64,
    name: &str,
    staging: &GuestLayerStaging,
) -> Result<()>
where
    F: Fn(u64) -> R,
    R: std::future::Future<Output = Result<reqwest::Response>>,
{
    if completed_off_runtime(staging, name, digest, size).await? {
        return Ok(());
    }
    for _ in 0..MAX_BLOB_ATTEMPTS {
        if blob_attempt(&send, digest, size, name, staging).await? {
            return Ok(());
        }
    }
    Err(invalid())
}

async fn blob_attempt<F, R>(
    send: &F,
    digest: &str,
    size: u64,
    name: &str,
    staging: &GuestLayerStaging,
) -> Result<bool>
where
    F: Fn(u64) -> R,
    R: std::future::Future<Output = Result<reqwest::Response>>,
{
    let (file, offset) = staging.open_partial(name, size)?;
    if offset == size {
        drop(file);
        return complete_partial_off_runtime(staging, name, digest, size).await;
    }
    let mut file = file;
    let mut response = send(offset).await?;
    let mut received = offset;
    if offset == 0 {
        if response.status() != StatusCode::OK {
            return Err(blob_refused(response.status()));
        }
    } else {
        if response.status() != StatusCode::PARTIAL_CONTENT {
            if response.status() != StatusCode::OK {
                staging.discard_partial(name, &file)?;
                return Err(blob_refused(response.status()));
            }
            staging.restart_partial(name, &mut file)?;
            received = 0;
        }
        let expected_range = format!("bytes {offset}-{}/{}", size - 1, size);
        if response.status() == StatusCode::PARTIAL_CONTENT
            && response.headers().get(header::CONTENT_RANGE).and_then(|value| value.to_str().ok())
                != Some(expected_range.as_str())
        {
            return Err(malformed());
        }
    }
    if response.content_length().is_some_and(|length| length != size - received) {
        return Err(malformed());
    }
    while let Some(chunk) = response.chunk().await.map_err(|_| registry_unreachable())? {
        received = received.checked_add(chunk.len() as u64).ok_or_else(invalid)?;
        if received > size {
            return Err(invalid());
        }
        file.write_all(&chunk).map_err(|_| staging_write())?;
    }
    file.sync_all().map_err(|_| staging_write())?;
    if received != size {
        return Err(fetch_failed(GuestFetchFailure::Truncated));
    }
    complete_partial_off_runtime(staging, name, digest, size).await
}

impl GuestLayerFetch<GuestLayerStaging> for GuestLayerFetcher {
    fn fetch<'a>(
        &'a self,
        pin: &'a GuestArtifactPin,
        name: &'a str,
        staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(GuestLayerFetcher::fetch(self, pin, name, staging))
    }

    fn fetch_program<'a>(
        &'a self,
        data_dir: &'a Path,
        pin: HostProgramPin,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(self.download_program(data_dir, pin))
    }
}

struct PlannedBlob {
    title: String,
    digest: String,
    size: u64,
}

fn expected_files(name: &str) -> Result<&'static [&'static str]> {
    if name == "base" {
        Ok(&BASE_FILES)
    } else if matches!(
        name,
        "codex" | "claude-code" | "rust-toolchain" | "nix-builder" | "antigravity"
    ) {
        Ok(&LAYER_FILES)
    } else {
        Err(invalid())
    }
}

pub fn import_blob_count(name: &str) -> Result<usize> {
    // the manifest and the licence texts come on top
    expected_files(name).map(|files| files.len() + 2)
}

fn plan_blobs(
    bytes: &[u8],
    pin: &GuestArtifactPin,
    expected_files: &[&str],
) -> Result<(Vec<PlannedBlob>, u64)> {
    let manifest: OciManifest = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let layers: Vec<_> =
        manifest.layers.into_iter().filter(|layer| layer.media_type != LICENCE_TYPE).collect();
    if manifest.artifact_type != ARTIFACT_TYPE || layers.len() != expected_files.len() {
        return Err(invalid());
    }
    let mut seen = HashSet::new();
    let mut pinned_manifest_bytes = None;
    let mut blobs = Vec::with_capacity(layers.len());
    for layer in layers {
        let title = layer.annotations.get(TITLE_ANNOTATION).ok_or_else(invalid)?;
        let digest = layer.digest.strip_prefix("sha256:").ok_or_else(invalid)?;
        let (limit, media_type) = match title.as_str() {
            "rootfs.squashfs" => (MAX_BASE_BYTES, ROOTFS_TYPE),
            "layer.squashfs" => (MAX_LAYER_BYTES, LAYER_TYPE),
            "kernel" => (MAX_BASE_BYTES, KERNEL_TYPE),
            "manifest.json" => (MAX_MANIFEST_BYTES, MANIFEST_TYPE),
            "size-report.json" => (MAX_MANIFEST_BYTES, REPORT_TYPE),
            _ => return Err(invalid()),
        };
        if !expected_files.contains(&title.as_str())
            || !seen.insert(title.clone())
            || layer.media_type != media_type
            || !valid_digest(digest)
            || layer.size == 0
            || layer.size > limit
        {
            return Err(invalid());
        }
        if title == "manifest.json" {
            if digest != pin.manifest_sha256() || layer.size != pin.manifest_bytes() {
                return Err(invalid());
            }
            pinned_manifest_bytes = Some(layer.size);
        }
        blobs.push(PlannedBlob {
            title: title.clone(),
            digest: digest.to_owned(),
            size: layer.size,
        });
    }
    Ok((blobs, pinned_manifest_bytes.ok_or_else(invalid)?))
}

pub struct LocalGuestLayerSource {
    root: PathBuf,
}

impl LocalGuestLayerSource {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn blob_digests(&self, manifest_digest: &str) -> Result<Vec<String>> {
        let manifest: OciManifest =
            serde_json::from_slice(&read_local_manifest(&self.root, manifest_digest)?)
                .map_err(|_| invalid())?;
        manifest
            .layers
            .iter()
            .map(|layer| {
                layer
                    .digest
                    .strip_prefix("sha256:")
                    .filter(|digest| valid_digest(digest))
                    .map(str::to_owned)
                    .ok_or_else(invalid)
            })
            .collect()
    }

    pub fn open_blob(&self, digest: &str, limit: u64) -> Result<std::fs::File> {
        if !valid_digest(digest) {
            return Err(invalid());
        }
        open_local_blob(&local_blob_path(&self.root, digest), limit)
    }
}

impl GuestLayerFetch<GuestLayerStaging> for LocalGuestLayerSource {
    fn fetch_program<'a>(
        &'a self,
        data_dir: &'a Path,
        pin: HostProgramPin,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(async move { GuestLayerFetcher::new()?.download_program(data_dir, pin).await })
    }

    fn fetch<'a>(
        &'a self,
        pin: &'a GuestArtifactPin,
        name: &'a str,
        staging: &'a GuestLayerStaging,
    ) -> GuestLayerFetchFuture<'a> {
        Box::pin(async move {
            let expected_files = expected_files(name)?;
            let staging = staging.worker_copy()?;
            let root = self.root.clone();
            let pin = pin.clone();
            tokio::task::spawn_blocking(move || import_local(&root, &pin, expected_files, &staging))
                .await
                .map_err(|_| worker_failed())?
        })
    }
}

fn local_blob_path(root: &Path, digest: &str) -> PathBuf {
    root.join(LOCAL_BLOB_DIRECTORY).join(digest)
}

fn import_local(
    root: &Path,
    pin: &GuestArtifactPin,
    expected_files: &[&str],
    staging: &GuestLayerStaging,
) -> Result<u64> {
    let manifest = read_local_manifest(root, pin.oci_digest())?;
    let (blobs, pinned_manifest_bytes) = plan_blobs(&manifest, pin, expected_files)?;
    for blob in blobs {
        if staging.completed(&blob.title, &blob.digest, blob.size)? {
            continue;
        }
        let mut source = open_local_blob(&local_blob_path(root, &blob.digest), blob.size)?;
        let (mut partial, _) = staging.open_partial(&blob.title, blob.size)?;
        staging.restart_partial(&blob.title, &mut partial)?;
        std::io::copy(&mut Read::by_ref(&mut source).take(blob.size), &mut partial)
            .map_err(|_| staging_write())?;
        partial.sync_all().map_err(|_| staging_write())?;
        if !staging.complete_partial(&blob.title, &blob.digest, blob.size)? {
            return Err(invalid());
        }
    }
    Ok(pinned_manifest_bytes)
}

fn read_local_manifest(root: &Path, digest: &str) -> Result<Vec<u8>> {
    if !valid_digest(digest) {
        return Err(invalid());
    }
    let mut manifest = Vec::new();
    open_local_blob(&local_blob_path(root, digest), MAX_MANIFEST_BYTES)?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut manifest)
        .map_err(|_| unavailable())?;
    if manifest.len() as u64 > MAX_MANIFEST_BYTES
        || format!("{:x}", Sha256::digest(&manifest)) != digest
    {
        return Err(invalid());
    }
    Ok(manifest)
}

fn open_local_blob(path: &Path, limit: u64) -> Result<std::fs::File> {
    let file = std::fs::File::from(
        rustix::fs::open(
            path,
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|_| unavailable())?,
    );
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(unavailable());
    }
    Ok(file)
}

async fn read_response_bounded(mut response: reqwest::Response, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| registry_unreachable())? {
        if (bytes.len() as u64).checked_add(chunk.len() as u64).ok_or_else(invalid)? > limit {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn completed_off_runtime(
    staging: &GuestLayerStaging,
    name: &str,
    digest: &str,
    size: u64,
) -> Result<bool> {
    let staging = staging.worker_copy()?;
    let name = name.to_owned();
    let digest = digest.to_owned();
    tokio::task::spawn_blocking(move || staging.completed(&name, &digest, size))
        .await
        .map_err(|_| worker_failed())?
}

async fn complete_partial_off_runtime(
    staging: &GuestLayerStaging,
    name: &str,
    digest: &str,
    size: u64,
) -> Result<bool> {
    let staging = staging.worker_copy()?;
    let name = name.to_owned();
    let digest = digest.to_owned();
    tokio::task::spawn_blocking(move || staging.complete_partial(&name, &digest, size))
        .await
        .map_err(|_| worker_failed())?
}

fn worker_failed() -> Error {
    Error::Validation { reason: BLOCKING_WORKER_FAILED.to_owned() }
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

fn proxy_origin(lookup: &impl Fn(&str) -> Result<Option<String>>) -> Result<Option<String>> {
    for name in PROXY_VARIABLES {
        let Some(value) = lookup(name)? else { continue };
        if value.is_empty() {
            continue;
        }
        let url = reqwest::Url::parse(&value)
            .map_err(|_| fetch_failed(GuestFetchFailure::ClientUnavailable))?;
        if !PROXY_SCHEMES.contains(&url.scheme()) || url.host_str().is_none() {
            return Err(fetch_failed(GuestFetchFailure::ClientUnavailable));
        }
        return Ok(Some(value));
    }
    Ok(None)
}

fn no_proxy_rules(
    lookup: &impl Fn(&str) -> Result<Option<String>>,
) -> Result<Option<reqwest::NoProxy>> {
    for name in NO_PROXY_VARIABLES {
        let Some(value) = lookup(name)? else { continue };
        if let Some(rules) = reqwest::NoProxy::from_string(&value) {
            return Ok(Some(rules));
        }
    }
    Ok(None)
}

pub fn package_access_required() -> Error {
    fetch_failed(GuestFetchFailure::GitHubPackageAccessRequired)
}

fn fetch_failed(failure: GuestFetchFailure) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerFetchFailed(failure),
    }
}

fn registry_unreachable() -> Error {
    fetch_failed(GuestFetchFailure::Unreachable)
}

fn malformed() -> Error {
    fetch_failed(GuestFetchFailure::ResponseMalformed)
}

fn staging_write() -> Error {
    fetch_failed(GuestFetchFailure::StagingWrite)
}

fn access_denied(status: StatusCode) -> bool {
    matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
}

fn limited_status(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn is_limited(error: &Error) -> bool {
    matches!(
        error,
        Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(
                GuestFetchFailure::TokenRefused { status }
                    | GuestFetchFailure::ManifestRefused { status }
            ),
            ..
        } if StatusCode::from_u16(*status).is_ok_and(limited_status)
    )
}

fn is_absent(error: &Error) -> bool {
    matches!(
        error,
        Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::ManifestRefused {
                status,
            }),
            ..
        } if *status == StatusCode::NOT_FOUND.as_u16()
    )
}

fn require_package_access(status: StatusCode, token: &str) -> Result<()> {
    if !token.is_empty() && access_denied(status) {
        return Err(package_access_required());
    }
    Ok(())
}

fn blob_refused(status: StatusCode) -> Error {
    fetch_failed(GuestFetchFailure::BlobRefused { status: status.as_u16() })
}

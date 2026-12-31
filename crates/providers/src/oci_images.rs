use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Response, StatusCode, Url, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, GuestFetchFailure, MicroVmRefusal, PreviewImageRefusal, Result};
use shared_types::guest_artifact::valid_digest;
use shared_types::preview_images::{
    MAX_PREVIEW_IMAGE_BLOB_BYTES, MAX_PREVIEW_IMAGE_BLOBS, PreviewImageBlob, PreviewImagePin,
    PreviewImageReference,
};
use store::guest_layer_cache::GuestLayerStaging;
use tokio::sync::Mutex;

use crate::egress::{EgressRefusal, Resolver, SystemResolver, forbidden, resolve_with_deadline};
use crate::guest_layers::resumable_blob;

pub const PREVIEW_IMAGE_STAGING_NAME: &str = "blob";

const DIGEST_PREFIX: &str = "sha256:";
const HTTPS_SCHEME: &str = "https";
const HTTPS_PORT: u16 = 443;
const BEARER_CHALLENGE: &str = "Bearer ";
const PULL_SCOPE_PREFIX: &str = "repository:";
const PULL_SCOPE_SUFFIX: &str = ":pull";
const IMAGE_OS: &str = "linux";
const ARM_ARCHITECTURE: &str = "arm64";
const ARM_VARIANT: &str = "v8";
const MANIFEST_TYPES: &str = "application/vnd.oci.image.index.v1+json, \
    application/vnd.docker.distribution.manifest.list.v2+json, \
    application/vnd.oci.image.manifest.v1+json, \
    application/vnd.docker.distribution.manifest.v2+json";
const MAX_REDIRECTS: usize = 3;
const MAX_DOCUMENT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOKEN_BYTES: u64 = 16 * 1024;
const MAX_INDEX_ENTRIES: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const USER_AGENT: &str = "GitVane/0.1";

pub type RegistryResponse<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<Response, PreviewImageRefusal>> + Send + 'a>>;

pub struct RegistryRequest<'a> {
    pub url: &'a Url,
    pub accept: Option<&'static str>,
    pub bearer: Option<&'a str>,
    pub offset: u64,
}

pub trait RegistryTransport: Send + Sync {
    fn get<'a>(&'a self, request: RegistryRequest<'a>) -> RegistryResponse<'a>;
}

pub struct PublicRegistryTransport {
    resolver: Arc<dyn Resolver>,
}

impl PublicRegistryTransport {
    pub fn new(resolver: Arc<dyn Resolver>) -> Self {
        Self { resolver }
    }

    async fn send(
        &self,
        request: RegistryRequest<'_>,
    ) -> std::result::Result<Response, PreviewImageRefusal> {
        let host = request.url.host_str().ok_or(PreviewImageRefusal::Malformed)?;
        let not_public = || PreviewImageRefusal::NotPublic { host: host.to_owned() };
        if request.url.scheme() != HTTPS_SCHEME
            || request.url.domain().is_none()
            || request.url.port().is_some()
            || !request.url.username().is_empty()
            || request.url.password().is_some()
        {
            return Err(not_public());
        }
        let addresses =
            resolve_with_deadline(&*self.resolver, host, EgressRefusal::AddressForbidden)
                .await
                .map_err(|_| PreviewImageRefusal::Unreachable)?;
        if addresses.is_empty() || addresses.iter().any(|address| forbidden(*address)) {
            return Err(not_public());
        }
        let addresses: Vec<_> =
            addresses.into_iter().map(|address| SocketAddr::new(address, HTTPS_PORT)).collect();
        let client = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(USER_AGENT)
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|_| PreviewImageRefusal::Unreachable)?;
        let mut builder =
            client.get(request.url.clone()).header(header::ACCEPT_ENCODING, "identity");
        if let Some(accept) = request.accept {
            builder = builder.header(header::ACCEPT, accept);
        }
        if let Some(token) = request.bearer {
            builder = builder.bearer_auth(token);
        }
        if request.offset > 0 {
            builder = builder.header(header::RANGE, format!("bytes={}-", request.offset));
        }
        builder.send().await.map_err(|_| PreviewImageRefusal::Unreachable)
    }
}

impl RegistryTransport for PublicRegistryTransport {
    fn get<'a>(&'a self, request: RegistryRequest<'a>) -> RegistryResponse<'a> {
        Box::pin(self.send(request))
    }
}

pub struct ImageSession<'a> {
    image: &'a str,
    reference: PreviewImageReference,
    hosts: &'a [String],
    token: Mutex<Option<String>>,
}

impl<'a> ImageSession<'a> {
    pub fn new(image: &'a str, hosts: &'a [String]) -> Result<Self> {
        let reference = PreviewImageReference::parse(image)
            .ok_or_else(|| refused(image, PreviewImageRefusal::Reference))?;
        Ok(Self { image, reference, hosts, token: Mutex::new(None) })
    }

    fn refused(&self, refusal: PreviewImageRefusal) -> Error {
        refused(self.image, refusal)
    }

    fn url(&self, kind: &str, name: &str) -> Result<Url> {
        let (host, repository) = (self.reference.api_host(), &self.reference.repository);
        Url::parse(&format!("{HTTPS_SCHEME}://{host}/v2/{repository}/{kind}/{name}"))
            .map_err(|_| self.refused(PreviewImageRefusal::Reference))
    }

    fn require_approved(&self, url: &Url) -> Result<()> {
        let host = url.host_str().ok_or_else(|| self.refused(PreviewImageRefusal::Malformed))?;
        if url.scheme() != HTTPS_SCHEME {
            let host = host.to_owned();
            return Err(self.refused(PreviewImageRefusal::NotPublic { host }));
        }
        let approved = self.hosts.iter().any(|allowed| match allowed.strip_prefix("*.") {
            Some(suffix) => host.split_once('.').is_some_and(|(_, rest)| rest == suffix),
            None => allowed == host,
        });
        if !approved {
            let host = host.to_owned();
            return Err(self.refused(PreviewImageRefusal::HostNotApproved { host }));
        }
        Ok(())
    }
}

pub struct ResolvedImage {
    pub pin: PreviewImagePin,
    pub manifest: Vec<u8>,
    pub config: Vec<u8>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    manifests: Vec<Descriptor>,
    config: Option<Descriptor>,
    #[serde(default)]
    layers: Vec<Descriptor>,
}

#[derive(Deserialize)]
struct Descriptor {
    digest: String,
    size: u64,
    platform: Option<Platform>,
}

#[derive(Deserialize)]
struct Platform {
    architecture: String,
    os: String,
    variant: Option<String>,
}

#[derive(Deserialize)]
struct ImageConfig {
    architecture: String,
    os: String,
}

#[derive(Deserialize)]
struct Token {
    token: Option<String>,
    access_token: Option<String>,
}

#[derive(Clone)]
pub struct OciImages {
    transport: Arc<dyn RegistryTransport>,
}

impl OciImages {
    pub fn new(transport: Arc<dyn RegistryTransport>) -> Self {
        Self { transport }
    }

    pub fn public() -> Self {
        Self::new(Arc::new(PublicRegistryTransport::new(Arc::new(SystemResolver))))
    }

    pub async fn resolve(
        &self,
        session: &ImageSession<'_>,
        architecture: &str,
    ) -> Result<ResolvedImage> {
        let pinned = session.reference.digest.as_deref();
        let target = match pinned {
            Some(digest) => format!("{DIGEST_PREFIX}{digest}"),
            None => session.reference.tag.clone(),
        };
        let url = session.url("manifests", &target)?;
        let (mut bytes, top) = self.document(session, url, Some(MANIFEST_TYPES), pinned).await?;
        let mut manifest: Manifest = parse(session, &bytes)?;
        let mut digest = top.clone();
        if !manifest.manifests.is_empty() {
            let chosen = platform_manifest(session, manifest.manifests, architecture)?;
            let url = session.url("manifests", &format!("{DIGEST_PREFIX}{}", chosen.digest))?;
            (bytes, digest) =
                self.document(session, url, Some(MANIFEST_TYPES), Some(&chosen.digest)).await?;
            manifest = parse(session, &bytes)?;
        }
        let malformed = || session.refused(PreviewImageRefusal::Malformed);
        let config = blob_of(session, manifest.config.ok_or_else(malformed)?)?;
        if manifest.layers.is_empty() || manifest.layers.len() >= MAX_PREVIEW_IMAGE_BLOBS {
            return Err(malformed());
        }
        let layers = manifest
            .layers
            .into_iter()
            .map(|layer| blob_of(session, layer))
            .collect::<Result<Vec<_>>>()?;
        let url = session.url("blobs", &format!("{DIGEST_PREFIX}{}", config.digest))?;
        let (config_bytes, _) = self.document(session, url, None, Some(&config.digest)).await?;
        let platform: ImageConfig = parse(session, &config_bytes)?;
        if platform.os != IMAGE_OS || platform.architecture != architecture {
            return Err(missing_architecture(session, architecture));
        }
        if config_bytes.len() as u64 != config.bytes {
            return Err(session.refused(PreviewImageRefusal::DigestMismatch));
        }
        let pin = PreviewImagePin {
            image: session.image.to_owned(),
            architecture: architecture.to_owned(),
            digest: top,
            manifest: PreviewImageBlob { digest, bytes: bytes.len() as u64 },
            config,
            layers,
        };
        Ok(ResolvedImage { pin, manifest: bytes, config: config_bytes })
    }

    pub async fn download(
        &self,
        session: &ImageSession<'_>,
        blob: &PreviewImageBlob,
        staging: &GuestLayerStaging,
    ) -> Result<()> {
        let url = session.url("blobs", &format!("{DIGEST_PREFIX}{}", blob.digest))?;
        let send = |offset| self.open(session, url.clone(), None, offset);
        resumable_blob(send, &blob.digest, blob.bytes, PREVIEW_IMAGE_STAGING_NAME, staging)
            .await
            .map_err(|error| image_error(session, error))
    }

    async fn document(
        &self,
        session: &ImageSession<'_>,
        url: Url,
        accept: Option<&'static str>,
        expected: Option<&str>,
    ) -> Result<(Vec<u8>, String)> {
        let response = self.open(session, url, accept, 0).await?;
        if response.status() != StatusCode::OK {
            let status = response.status().as_u16();
            return Err(session.refused(PreviewImageRefusal::Refused { status }));
        }
        let bytes = bounded(session, response, MAX_DOCUMENT_BYTES).await?;
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if expected.is_some_and(|expected| expected != digest) {
            return Err(session.refused(PreviewImageRefusal::DigestMismatch));
        }
        Ok((bytes, digest))
    }

    async fn open(
        &self,
        session: &ImageSession<'_>,
        mut url: Url,
        accept: Option<&'static str>,
        offset: u64,
    ) -> Result<Response> {
        let mut redirects = 0;
        let mut signed_in = false;
        loop {
            session.require_approved(&url)?;
            let registry = url.host_str() == Some(session.reference.api_host());
            let token = if registry { session.token.lock().await.clone() } else { None };
            let request = RegistryRequest { url: &url, accept, bearer: token.as_deref(), offset };
            let response =
                self.transport.get(request).await.map_err(|refusal| session.refused(refusal))?;
            let status = response.status();
            if status.is_redirection() {
                redirects += 1;
                url = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .filter(|_| redirects <= MAX_REDIRECTS)
                    .and_then(|location| url.join(location).ok())
                    .ok_or_else(|| session.refused(PreviewImageRefusal::Malformed))?;
            } else if status == StatusCode::UNAUTHORIZED && registry && !signed_in {
                signed_in = true;
                let challenge = response
                    .headers()
                    .get(header::WWW_AUTHENTICATE)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                let token = self.anonymous_token(session, challenge).await?;
                *session.token.lock().await = Some(token);
            } else if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                return Err(session.refused(PreviewImageRefusal::SignInNeeded));
            } else {
                return Ok(response);
            }
        }
    }

    async fn anonymous_token(
        &self,
        session: &ImageSession<'_>,
        challenge: Option<String>,
    ) -> Result<String> {
        let sign_in = || session.refused(PreviewImageRefusal::SignInNeeded);
        let challenge = challenge
            .as_deref()
            .and_then(|value| value.strip_prefix(BEARER_CHALLENGE))
            .ok_or_else(sign_in)?;
        let mut url = challenge_value(challenge, "realm")
            .and_then(|realm| Url::parse(realm).ok())
            .ok_or_else(sign_in)?;
        session.require_approved(&url)?;
        url.set_query(None);
        if let Some(service) = challenge_value(challenge, "service") {
            url.query_pairs_mut().append_pair("service", service);
        }
        let repository = &session.reference.repository;
        url.query_pairs_mut()
            .append_pair("scope", &format!("{PULL_SCOPE_PREFIX}{repository}{PULL_SCOPE_SUFFIX}"));
        let request = RegistryRequest { url: &url, accept: None, bearer: None, offset: 0 };
        let response =
            self.transport.get(request).await.map_err(|refusal| session.refused(refusal))?;
        if response.status() != StatusCode::OK {
            return Err(sign_in());
        }
        let bytes = bounded(session, response, MAX_TOKEN_BYTES).await?;
        let token: Token = parse(session, &bytes)?;
        token
            .token
            .or(token.access_token)
            .filter(|token| !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic()))
            .ok_or_else(sign_in)
    }
}

fn challenge_value<'a>(challenge: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = challenge;
    while let Some((name, tail)) = rest.split_once("=\"") {
        let (value, tail) = tail.split_once('"')?;
        if name.trim_start_matches([',', ' ']) == key {
            return Some(value);
        }
        rest = tail;
    }
    None
}

fn refused(image: &str, refusal: PreviewImageRefusal) -> Error {
    Error::PreviewImage { image: image.to_owned(), refusal }
}

fn image_error(session: &ImageSession<'_>, error: Error) -> Error {
    let refusal = match &error {
        Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. } => {
            PreviewImageRefusal::DigestMismatch
        }
        Error::MicroVmRefused {
            reason: MicroVmRefusal::GuestLayerFetchFailed(failure), ..
        } => match failure {
            GuestFetchFailure::BlobRefused { status } => {
                PreviewImageRefusal::Refused { status: *status }
            }
            GuestFetchFailure::Unreachable | GuestFetchFailure::Truncated => {
                PreviewImageRefusal::Unreachable
            }
            GuestFetchFailure::ResponseMalformed => PreviewImageRefusal::Malformed,
            _ => return error,
        },
        _ => return error,
    };
    session.refused(refusal)
}

fn parse<T: serde::de::DeserializeOwned>(session: &ImageSession<'_>, bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| session.refused(PreviewImageRefusal::Malformed))
}

fn blob_of(session: &ImageSession<'_>, descriptor: Descriptor) -> Result<PreviewImageBlob> {
    let digest = descriptor
        .digest
        .strip_prefix(DIGEST_PREFIX)
        .filter(|digest| valid_digest(digest))
        .ok_or_else(|| session.refused(PreviewImageRefusal::Malformed))?;
    if descriptor.size == 0 {
        return Err(session.refused(PreviewImageRefusal::Malformed));
    }
    if descriptor.size > MAX_PREVIEW_IMAGE_BLOB_BYTES {
        return Err(session.refused(PreviewImageRefusal::TooLarge));
    }
    Ok(PreviewImageBlob { digest: digest.to_owned(), bytes: descriptor.size })
}

fn missing_architecture(session: &ImageSession<'_>, architecture: &str) -> Error {
    let architecture = format!("{IMAGE_OS}/{architecture}");
    session.refused(PreviewImageRefusal::Architecture { architecture })
}

fn platform_manifest(
    session: &ImageSession<'_>,
    manifests: Vec<Descriptor>,
    architecture: &str,
) -> Result<PreviewImageBlob> {
    if manifests.len() > MAX_INDEX_ENTRIES {
        return Err(session.refused(PreviewImageRefusal::Malformed));
    }
    let fits = |platform: &Platform| {
        platform.os == IMAGE_OS
            && platform.architecture == architecture
            && platform
                .variant
                .as_deref()
                .is_none_or(|variant| architecture == ARM_ARCHITECTURE && variant == ARM_VARIANT)
    };
    let chosen = manifests
        .into_iter()
        .find(|manifest| manifest.platform.as_ref().is_some_and(fits))
        .ok_or_else(|| missing_architecture(session, architecture))?;
    blob_of(session, chosen)
}

async fn bounded(
    session: &ImageSession<'_>,
    mut response: Response,
    limit: u64,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while let Some(chunk) =
        response.chunk().await.map_err(|_| session.refused(PreviewImageRefusal::Unreachable))?
    {
        if (bytes.len() as u64).saturating_add(chunk.len() as u64) > limit {
            return Err(session.refused(PreviewImageRefusal::TooLarge));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

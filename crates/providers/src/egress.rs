use std::collections::VecDeque;
use std::future::Future;
use std::net::ToSocketAddrs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha1::{Digest, Sha1};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use reqwest::{
    Url,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue, LOCATION},
    redirect::Policy,
};
use serde::Deserialize;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId as ModelAccountId, AccountProfile, AccountRegistry,
    AccountToolKind, OPENAI_SERVICE_URL,
};
use shared_types::microvm::MAX_EGRESS_HOST_BYTES;
use shared_types::provider::{ProviderProfile, ProviderTokenKind};
use tokio::sync::{Semaphore, mpsc};

use crate::contract::auth::{
    ApiCredentialStore, AuthScheme, BoundCredential, GITLAB_PRIVATE_TOKEN_HEADER,
    OsApiCredentialStore,
};
use crate::contract::identity::{AccountId, AccountScope, ProviderInstance};
use crate::egress_routes::path_refused;
use crate::model_keys::{ModelKeychain, ModelSecret, OsModelKeychain};
use crate::model_spend::{RunSpendMeter, SpendReservation};
use crate::oauth::secret::{OAuthCredentialStore, OsOAuthCredentialStore};
use crate::subscription_auth::SubscriptionSource;
use crate::transport::origin::InstanceOrigin;

const NONCE_BYTES: usize = 32;
pub const MAX_EGRESS_EVENTS: usize = 256;
const HTTPS_PORT: u16 = shared_types::microvm::EGRESS_HTTPS_PORT;
const MAX_REDIRECTS: usize = 5;
pub use shared_types::microvm::MAX_EGRESS_BODY_BYTES;
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MODEL_OPENAI_HOST: &str = "api.openai.com";
const MODEL_ANTHROPIC_HOST: &str = "api.anthropic.com";
const MODEL_CHATGPT_HOST: &str = "chatgpt.com";
const MODEL_CHATGPT_GOV_HOST: &str = "gov.chatgpt.com";
const ANTIGRAVITY_RUN_HOSTS: [&str; 6] = [
    "oauth2.googleapis.com",
    "daily-cloudcode-pa.googleapis.com",
    "cloudcode-pa.googleapis.com",
    "aicode.googleapis.com",
    "www.googleapis.com",
    "businessaicode.googleapis.com",
];
const ANTIGRAVITY_SIGN_IN_HOSTS: [&str; 1] = ["accounts.google.com"];
const ANTIGRAVITY_BLOCKED_HOSTS: &[&str] = &["lh3.googleusercontent.com"];
const MODEL_CHATGPT_WORKSPACE_HOSTS: [&str; 2] = [MODEL_CHATGPT_HOST, MODEL_CHATGPT_GOV_HOST];
const MODEL_CHATGPT_PATH: &str = "/backend-api/codex/";
const CODEX_AUTH_HOST: &str = "auth.openai.com";
pub(crate) const ANTHROPIC_KEY_HEADER: &str = "x-api-key";
const ANTHROPIC_VERSION_HEADER: &str = "anthropic-version";
const ANTHROPIC_BETA_HEADER: &str = "anthropic-beta";
const ACCEPT_HEADER: &str = "accept";
const CONTENT_TYPE_HEADER: &str = "content-type";
const GOOGLE_CLIENT_HEADERS: [&str; 3] =
    [CONTENT_TYPE_HEADER, "user-agent", "x-aicode-account-track"];
const AUTHORIZATION_HEADER: &str = "authorization";
const GOOGLE_IDENTITY_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
const MAX_GOOGLE_IDENTITY_BYTES: usize = 64 * 1024;
const MAX_REFUSED_TOKENS: usize = 16;
const MAX_UNANSWERED_LOOKUPS: usize = 64;
const BEARER_SCHEME: &str = "Bearer ";
pub(crate) const MESSAGES_RESOURCE: &str = "messages";
const PAID_RESOURCES: [&str; 2] = ["responses", MESSAGES_RESOURCE];
const FREE_RESOURCES: [&str; 2] = ["messages/count_tokens", "models"];
const SUCCESS_STATUSES: std::ops::Range<u16> = 200..300;
const REDACTED_SECRET: &[u8] = b"[REDACTED]";
const PACKAGE_NIX_CACHE_HOST: &str = "cache.nixos.org";
const CHATGPT_ACCOUNT_HEADER: &str = "chatgpt-account-id";
const ACCOUNT_ROUTING_HEADER: &str = "x-openai-account-routing-override";
const FEDRAMP_HEADER: &str = "x-openai-fedramp";
const FEDRAMP_TRUE: &str = "true";
const ACCOUNT_ROUTING_US: &str = "us";
const ACCOUNT_ROUTING_US_CR: &str = "us_cr";
const CONTENT_ENCODING_HEADER: &str = "content-encoding";
const ZSTD_CONTENT_ENCODING: &str = "zstd";
const GZIP_CONTENT_ENCODING: &str = "gzip";
const UPGRADE_HEADER: &str = "upgrade";
const CONNECTION_HEADER: &str = "connection";
const WEBSOCKET_KEY_HEADER: &str = "sec-websocket-key";
const WEBSOCKET_VERSION_HEADER: &str = "sec-websocket-version";
const WEBSOCKET_ACCEPT_HEADER: &str = "sec-websocket-accept";
const OPENAI_BETA_HEADER: &str = "openai-beta";
const WEBSOCKET_PROTOCOL: &str = "websocket";
const KEEP_ALIVE_CONNECTION: &str = "keep-alive";
const WEBSOCKET_VERSION: &str = "13";
const WEBSOCKET_KEY_BYTES: usize = 16;
const WEBSOCKET_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const WEBSOCKET_STATUS: u16 = 101;
const MAX_GUEST_HEADERS: usize = 14;
pub const MAX_GUEST_HEADER_VALUE_BYTES: usize = 4096;
const ANTHROPIC_VERSION: &str = "2023-06-01";
const JSON_CONTENT_TYPE: &str = "application/json";
pub(crate) const BEARER_PREFIX: &[u8] = b"Bearer ";
const PACKAGE_HOSTS: &[&str] = &[
    PACKAGE_NIX_CACHE_HOST,
    "index.crates.io",
    "static.crates.io",
    "registry.npmjs.org",
    "pypi.org",
    "files.pythonhosted.org",
];
const STREAM_CHANNEL_CAPACITY: usize = 1;
const STREAM_CHUNK_BYTES: usize = 64 * 1024;
const EVENT_STREAM_CONTENT_TYPE: &str = "text/event-stream";
const REDIRECT_STATUSES: &[u16] = &[301, 302, 303, 307, 308];
const INVALID_EVENT_HOST: &str = "<invalid>";
const MAX_DNS_LABEL_BYTES: usize = 63;
const DNS_RESOLUTION_TIMEOUT: Duration = Duration::from_secs(2);
pub const EGRESS_FIRST_REPLY_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_CONCURRENT_DNS_RESOLUTIONS: usize = 16;
static DNS_RESOLUTION_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
const DNS_POLICY_PROBE_ADDRESS: Ipv4Addr = Ipv4Addr::new(8, 8, 8, 8);
const IPV6_GLOBAL_UNICAST_MASK: u16 = 0xe000;
const IPV6_GLOBAL_UNICAST_PREFIX: u16 = 0x2000;
const IPV6_TRANSITION_PREFIX: u16 = 0x2002;
const IPV6_SPECIAL_PREFIX: u16 = 0x2001;
const IPV6_TEREDO_SUFFIX: u16 = 0;
const IPV6_DOCUMENTATION_SUFFIX: u16 = 0x0db8;
const NON_GLOBAL_V4_NETWORKS: &[(Ipv4Addr, u8)] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EgressTimeoutContract {
    pub first_reply_seconds: u64,
    pub inter_chunk_seconds: u64,
    pub total_seconds: u64,
    pub allowed_chunk_count: u64,
}

pub fn egress_timeout_contract() -> Result<EgressTimeoutContract> {
    let contract: EgressTimeoutContract =
        serde_json::from_str(include_str!("../../../nix/egress-timeouts.json"))
            .map_err(|_| refused())?;
    let body_chunk_count = contract.allowed_chunk_count.checked_sub(1).ok_or_else(refused)?;
    let body_budget =
        contract.inter_chunk_seconds.checked_mul(body_chunk_count).ok_or_else(refused)?;
    let first_reply_budget =
        contract.inter_chunk_seconds.checked_add(contract.total_seconds).ok_or_else(refused)?;
    if contract.inter_chunk_seconds == 0
        || contract.total_seconds != body_budget
        || contract.first_reply_seconds <= first_reply_budget
    {
        return Err(refused());
    }
    Ok(contract)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressMethod {
    Get,
    Post,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressRefusal {
    WrongSession,
    WrongNonce,
    InvalidRequest,
    HostNotAllowed,
    AddressForbidden,
    ResolutionChanged,
    ResolutionTimedOut,
    RedirectNotAllowed,
    Revoked,
    WrongCapability,
    CredentialUnavailable,
    PathNotAllowed,
    ForeignCredential,
    RequestTooLarge,
    IdentityUnverified,
    KnownHostBlocked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressDecision {
    Allowed,
    ConnectFailed,
    Refused(EgressRefusal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressEvent {
    pub session: MicroVmSessionId,
    pub host: String,
    pub decision: EgressDecision,
    pub status: Option<u16>,
    pub elapsed_ms: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct EgressNonce([u8; NONCE_BYTES]);

#[derive(Clone, PartialEq, Eq)]
pub struct GatewayCapability([u8; NONCE_BYTES]);

impl GatewayCapability {
    pub fn as_bytes(&self) -> &[u8; NONCE_BYTES] {
        &self.0
    }
}

impl TryFrom<&[u8]> for GatewayCapability {
    type Error = Error;

    fn try_from(bytes: &[u8]) -> Result<Self> {
        let bytes = bytes.try_into().map_err(|_| refused())?;
        Ok(Self(bytes))
    }
}

#[derive(Clone)]
pub struct AllowedHost {
    host: String,
    methods: Vec<EgressMethod>,
}

impl AllowedHost {
    pub fn new(host: &str, methods: Vec<EgressMethod>) -> Result<Self> {
        if !valid_host(host) || host.parse::<IpAddr>().is_ok() || methods.is_empty() {
            return Err(refused());
        }
        Ok(Self { host: host.to_owned(), methods })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn methods(&self) -> &[EgressMethod] {
        &self.methods
    }
}

#[derive(Clone)]
pub struct EgressPolicy {
    hosts: Vec<AllowedHost>,
}

impl EgressPolicy {
    pub fn new(hosts: Vec<AllowedHost>) -> Self {
        Self { hosts }
    }

    pub fn hosts(&self) -> &[AllowedHost] {
        &self.hosts
    }
}

pub struct EgressRequest {
    pub url: String,
    pub method: EgressMethod,
    pub account_id: String,
    pub headers: Vec<(String, String)>,
}

pub struct EgressResponse {
    pub status: u16,
    pub body: EgressBody,
}

pub struct HttpResponse {
    pub status: u16,
    pub location: Option<String>,
    pub body: EgressBody,
}

pub enum EgressBody {
    Complete(Vec<u8>),
    Streaming(mpsc::Receiver<Result<Option<Vec<u8>>>>),
    Chunked(mpsc::Receiver<Result<Option<Vec<u8>>>>),
    WebSocket {
        accept: String,
        sender: mpsc::Sender<Vec<u8>>,
        receiver: mpsc::Receiver<Result<Option<Vec<u8>>>>,
    },
}

pub type HttpFuture<'a> = Pin<Box<dyn Future<Output = Result<HttpResponse>> + Send + 'a>>;

pub trait HttpTransport: Send + Sync {
    fn exchange<'a>(
        &'a self,
        destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a>;
}

pub struct PinnedHttpsTransport;

impl HttpTransport for PinnedHttpsTransport {
    fn exchange<'a>(
        &'a self,
        destination: &'a PinnedDestination,
        request: &'a EgressRequest,
        body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        Box::pin(async move {
            let timeouts = egress_timeout_contract()?;
            let websocket_key = websocket_request_key(request)?;
            let client = reqwest::Client::builder()
                .http1_only()
                .https_only(true)
                .no_proxy()
                .redirect(Policy::none())
                .connect_timeout(EGRESS_FIRST_REPLY_TIMEOUT)
                .resolve(destination.tls_host(), destination.address())
                .build()
                .map_err(|_| refused())?;
            let mut builder = match request.method {
                EgressMethod::Get => client.get(&request.url),
                EgressMethod::Post => client.post(&request.url).body(body.to_vec()),
            };
            if request.method == EgressMethod::Post
                && !request.headers.iter().any(|(name, _)| name == CONTENT_TYPE_HEADER)
            {
                builder = builder.header(CONTENT_TYPE, JSON_CONTENT_TYPE);
            }
            let has_authorization = authorization.is_some();
            if let Some((name, value)) = authorization {
                if name != AUTHORIZATION
                    && name != HeaderName::from_static(GITLAB_PRIVATE_TOKEN_HEADER)
                    && name != HeaderName::from_static(ANTHROPIC_KEY_HEADER)
                {
                    return Err(refused());
                }
                if name == HeaderName::from_static(ANTHROPIC_KEY_HEADER)
                    && !request.headers.iter().any(|(name, _)| name == ANTHROPIC_VERSION_HEADER)
                {
                    builder = builder.header(ANTHROPIC_VERSION_HEADER, ANTHROPIC_VERSION);
                }
                builder = builder.header(name, value);
            }
            for (name, value) in &request.headers {
                let name = HeaderName::try_from(name.as_str()).map_err(|_| refused())?;
                if has_authorization
                    && (name == AUTHORIZATION || name.as_str() == ANTHROPIC_KEY_HEADER)
                {
                    continue;
                }
                let value = HeaderValue::try_from(value.as_str()).map_err(|_| refused())?;
                builder = builder.header(name, value);
            }
            let response = tokio::time::timeout(EGRESS_FIRST_REPLY_TIMEOUT, builder.send())
                .await
                .map_err(|_| refused())?
                .map_err(|error| {
                    if error.is_connect() { not_sent(&destination.session) } else { refused() }
                })?;
            if let Some(key) = websocket_key
                && response.status().as_u16() == WEBSOCKET_STATUS
            {
                return receive_upstream_websocket(response, key).await;
            }
            receive_upstream_response(response, timeouts).await
        })
    }
}

fn websocket_connection(value: &str) -> bool {
    let mut upgrade = false;
    for token in value.split(',').map(str::trim) {
        if token.eq_ignore_ascii_case(UPGRADE_HEADER) && !upgrade {
            upgrade = true;
        } else if !token.eq_ignore_ascii_case(KEEP_ALIVE_CONNECTION) {
            return false;
        }
    }
    upgrade
}

fn websocket_request_key(request: &EgressRequest) -> Result<Option<&str>> {
    let websocket_headers =
        [UPGRADE_HEADER, CONNECTION_HEADER, WEBSOCKET_KEY_HEADER, WEBSOCKET_VERSION_HEADER];
    if !request.headers.iter().any(|(name, _)| websocket_headers.contains(&name.as_str())) {
        return Ok(None);
    }
    let url = Url::parse(&request.url).map_err(|_| refused())?;
    if request.method != EgressMethod::Get
        || url.scheme() != "https"
        || !url.host_str().is_some_and(chatgpt_workspace_host)
        || !url.path().starts_with(MODEL_CHATGPT_PATH)
    {
        return Err(refused());
    }
    for name in websocket_headers {
        if request.headers.iter().filter(|(candidate, _)| candidate == name).count() != 1 {
            return Err(refused());
        }
    }
    let value = |name| {
        request
            .headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
            .ok_or_else(refused)
    };
    if !value(UPGRADE_HEADER)?.eq_ignore_ascii_case(WEBSOCKET_PROTOCOL)
        || !websocket_connection(value(CONNECTION_HEADER)?)
        || value(WEBSOCKET_VERSION_HEADER)? != WEBSOCKET_VERSION
    {
        return Err(refused());
    }
    let key = value(WEBSOCKET_KEY_HEADER)?;
    if BASE64.decode(key).map_err(|_| refused())?.len() != WEBSOCKET_KEY_BYTES {
        return Err(refused());
    }
    Ok(Some(key))
}

pub async fn receive_upstream_websocket(
    response: reqwest::Response,
    key: &str,
) -> Result<HttpResponse> {
    let expected_accept = BASE64.encode(Sha1::digest(format!("{key}{WEBSOCKET_GUID}").as_bytes()));
    let headers = response.headers();
    let header = |name| {
        if headers.get_all(name).iter().count() != 1 {
            return Err(refused());
        }
        headers.get(name).ok_or_else(refused)?.to_str().map_err(|_| refused())
    };
    if response.status().as_u16() != WEBSOCKET_STATUS
        || !header(UPGRADE_HEADER)?.eq_ignore_ascii_case(WEBSOCKET_PROTOCOL)
        || !websocket_connection(header(CONNECTION_HEADER)?)
        || header(WEBSOCKET_ACCEPT_HEADER)? != expected_accept
    {
        return Err(refused());
    }
    let upgraded = tokio::time::timeout(EGRESS_FIRST_REPLY_TIMEOUT, response.upgrade())
        .await
        .map_err(|_| refused())?
        .map_err(|_| refused())?;
    let (sender, receiver) = relay_duplex(upgraded)?;
    Ok(HttpResponse {
        status: WEBSOCKET_STATUS,
        location: None,
        body: EgressBody::WebSocket { accept: expected_accept, sender, receiver },
    })
}

type DuplexChannels = (mpsc::Sender<Vec<u8>>, mpsc::Receiver<Result<Option<Vec<u8>>>>);

fn relay_duplex<S>(connection: S) -> Result<DuplexChannels>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (sender, mut input) = mpsc::channel::<Vec<u8>>(STREAM_CHANNEL_CAPACITY);
    let (output, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let timeout = Duration::from_secs(egress_timeout_contract()?.inter_chunk_seconds);
    tokio::spawn(async move {
        let (mut read, mut write) = tokio::io::split(connection);
        let download = async {
            let mut buffer = vec![0; STREAM_CHUNK_BYTES];
            let mut received = 0_usize;
            loop {
                let length = tokio::time::timeout(timeout, read.read(&mut buffer))
                    .await
                    .map_err(|_| refused())?
                    .map_err(|_| refused())?;
                if length == 0 {
                    return Ok(None);
                }
                received = received.checked_add(length).ok_or_else(refused)?;
                if received > MAX_RESPONSE_BYTES {
                    return Err(refused());
                }
                output.send(Ok(Some(buffer[..length].to_vec()))).await.map_err(|_| refused())?;
            }
        };
        let upload = async {
            let mut sent = 0_usize;
            while let Some(chunk) = input.recv().await {
                sent = sent.checked_add(chunk.len()).ok_or_else(refused)?;
                if chunk.is_empty() || chunk.len() > STREAM_CHUNK_BYTES || sent > MAX_RESPONSE_BYTES
                {
                    return Err(refused());
                }
                tokio::time::timeout(timeout, write.write_all(&chunk))
                    .await
                    .map_err(|_| refused())?
                    .map_err(|_| refused())?;
            }
            Ok(None)
        };
        let result = tokio::select! {
            biased;
            () = output.closed() => return,
            result = upload => result,
            result = download => result,
        };
        let _ = output.send(result).await;
    });
    Ok((sender, receiver))
}

async fn receive_upstream_response(
    mut response: reqwest::Response,
    timeouts: EgressTimeoutContract,
) -> Result<HttpResponse> {
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(LOCATION)
        .map(|value| value.to_str().map(str::to_owned).map_err(|_| refused()))
        .transpose()?;
    if REDIRECT_STATUSES.contains(&status) && location.is_some() {
        return Ok(HttpResponse { status, location, body: EgressBody::Complete(Vec::new()) });
    }
    let streaming = response
        .headers()
        .get(CONTENT_TYPE)
        .map(|value| {
            value
                .to_str()
                .map(|text| {
                    text.split(';').next().is_some_and(|kind| {
                        kind.trim().eq_ignore_ascii_case(EVENT_STREAM_CONTENT_TYPE)
                    })
                })
                .map_err(|_| refused())
        })
        .transpose()?
        == Some(true);
    let (sender, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let inter_chunk_timeout = Duration::from_secs(timeouts.inter_chunk_seconds);
    tokio::spawn(async move {
        let mut total = 0_usize;
        let deadline = if streaming {
            None
        } else {
            Some(tokio::time::Instant::now() + Duration::from_secs(timeouts.total_seconds))
        };
        loop {
            let inter_chunk_deadline = tokio::time::Instant::now() + inter_chunk_timeout;
            let chunk_deadline = match deadline {
                Some(total_deadline) => total_deadline.min(inter_chunk_deadline),
                None => inter_chunk_deadline,
            };
            let chunk = tokio::select! {
                biased;
                () = sender.closed() => return,
                chunk = tokio::time::timeout_at(chunk_deadline, response.chunk()) => chunk,
            };
            let chunk = match chunk {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) => break,
                Ok(Err(_)) | Err(_) => {
                    let _ = sender.send(Err(refused())).await;
                    return;
                }
            };
            total = match total.checked_add(chunk.len()) {
                Some(length) if length <= MAX_RESPONSE_BYTES => length,
                _ => {
                    let _ = sender.send(Err(refused())).await;
                    return;
                }
            };
            for part in chunk.chunks(STREAM_CHUNK_BYTES) {
                if sender.send(Ok(Some(part.to_vec()))).await.is_err() {
                    return;
                }
            }
        }
        let _ = sender.send(Ok(None)).await;
    });
    let body =
        if streaming { EgressBody::Streaming(receiver) } else { EgressBody::Chunked(receiver) };
    Ok(HttpResponse { status, location, body })
}

pub struct EgressExchange {
    pub decisions: Vec<EgressEvent>,
    pub response: Result<EgressResponse>,
}

pub trait CredentialAttachment: Send + Sync {
    fn authorization(
        &self,
        host: &str,
        account_id: &str,
        url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>>;

    fn upstream(&self, _account_id: &str, _url: &Url) -> Result<Option<Url>> {
        Ok(None)
    }

    fn paid(&self, _account_id: &str, _url: &Url) -> bool {
        false
    }

    fn known_blocked_hosts(&self) -> &'static [&'static str] {
        &[]
    }

    fn admit(
        &self,
        host: &str,
        account_id: &str,
        url: &Url,
        headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal>;

    fn unidentified_token(
        &self,
        _host: &str,
        _account_id: &str,
        _headers: &[(String, String)],
    ) -> Option<String> {
        None
    }

    fn identified(
        &self,
        _token: String,
        _subject: Option<String>,
    ) -> std::result::Result<(), EgressRefusal> {
        Ok(())
    }
}

fn presented_credentials(headers: &[(String, String)]) -> impl Iterator<Item = &(String, String)> {
    headers.iter().filter(|(name, _)| name == AUTHORIZATION_HEADER || name == ANTHROPIC_KEY_HEADER)
}

fn bearer_token((name, value): &(String, String)) -> Option<&str> {
    value.strip_prefix(BEARER_SCHEME).filter(|_| name == AUTHORIZATION_HEADER)
}

#[derive(Deserialize)]
struct GoogleAccount {
    id: String,
}

struct IdentityLookup;

impl CredentialAttachment for IdentityLookup {
    fn authorization(
        &self,
        _host: &str,
        _account_id: &str,
        _url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>> {
        Ok(None)
    }

    fn admit(
        &self,
        _host: &str,
        _account_id: &str,
        _url: &Url,
        _headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal> {
        Ok(())
    }
}

async fn google_subject(body: EgressBody) -> Option<String> {
    let bytes = match body {
        EgressBody::Complete(bytes) => bytes,
        EgressBody::Streaming(mut chunks) | EgressBody::Chunked(mut chunks) => {
            let mut bytes = Vec::new();
            while let Some(chunk) = chunks.recv().await?.ok()? {
                bytes.extend_from_slice(&chunk);
                if bytes.len() > MAX_GOOGLE_IDENTITY_BYTES {
                    return None;
                }
            }
            bytes
        }
        EgressBody::WebSocket { .. } => return None,
    };
    if bytes.len() > MAX_GOOGLE_IDENTITY_BYTES {
        return None;
    }
    serde_json::from_slice::<GoogleAccount>(&bytes).ok().map(|account| account.id)
}

fn refuse_any_credential(headers: &[(String, String)]) -> std::result::Result<(), EgressRefusal> {
    match presented_credentials(headers).next() {
        Some(_) => Err(EgressRefusal::ForeignCredential),
        None => Ok(()),
    }
}

pub struct NoCredentials;

impl CredentialAttachment for NoCredentials {
    fn authorization(
        &self,
        _host: &str,
        _account_id: &str,
        _url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>> {
        Ok(None)
    }

    fn admit(
        &self,
        _host: &str,
        _account_id: &str,
        _url: &Url,
        headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal> {
        refuse_any_credential(headers)
    }
}

pub struct HostScopedCredentials {
    credentials: Arc<dyn CredentialAttachment>,
    credential_hosts: Vec<String>,
}

impl HostScopedCredentials {
    pub fn new(credentials: Arc<dyn CredentialAttachment>, credential_hosts: Vec<String>) -> Self {
        Self { credentials, credential_hosts }
    }
}

impl CredentialAttachment for HostScopedCredentials {
    fn authorization(
        &self,
        host: &str,
        account_id: &str,
        url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>> {
        if self.credential_hosts.iter().any(|allowed| allowed == host) {
            self.credentials.authorization(host, account_id, url)
        } else {
            Ok(None)
        }
    }

    fn upstream(&self, account_id: &str, url: &Url) -> Result<Option<Url>> {
        self.credentials.upstream(account_id, url)
    }

    fn paid(&self, account_id: &str, url: &Url) -> bool {
        self.credentials.paid(account_id, url)
    }

    fn known_blocked_hosts(&self) -> &'static [&'static str] {
        self.credentials.known_blocked_hosts()
    }

    fn admit(
        &self,
        host: &str,
        account_id: &str,
        url: &Url,
        headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal> {
        if self.credential_hosts.iter().any(|allowed| allowed == host) {
            self.credentials.admit(host, account_id, url, headers)
        } else {
            refuse_any_credential(headers)
        }
    }

    fn unidentified_token(
        &self,
        host: &str,
        account_id: &str,
        headers: &[(String, String)],
    ) -> Option<String> {
        self.credential_hosts
            .iter()
            .any(|allowed| allowed == host)
            .then(|| self.credentials.unidentified_token(host, account_id, headers))
            .flatten()
    }

    fn identified(
        &self,
        token: String,
        subject: Option<String>,
    ) -> std::result::Result<(), EgressRefusal> {
        self.credentials.identified(token, subject)
    }
}

pub type GoogleAccountSlot = Arc<Mutex<Option<String>>>;

#[derive(Default)]
struct KnownTokens {
    accepted: Vec<String>,
    foreign: Vec<String>,
    unanswered: usize,
}

impl KnownTokens {
    fn accepts(&self, token: &str) -> bool {
        self.accepted.iter().any(|known| known == token)
    }

    fn refuses(&self, token: &str) -> bool {
        self.foreign.iter().any(|known| known == token)
    }

    fn exhausted(&self) -> bool {
        self.foreign.len() >= MAX_REFUSED_TOKENS
    }

    fn settle(&mut self, token: String, own: bool) {
        if own {
            self.accepted.push(token);
        } else if !self.exhausted() {
            self.foreign.push(token);
        }
    }
}

struct GoogleIdentity {
    subject: GoogleAccountSlot,
    learning: bool,
    tokens: Mutex<KnownTokens>,
}

impl GoogleIdentity {
    fn admit(&self, token: &str) -> std::result::Result<(), EgressRefusal> {
        let asked_and_refused = {
            let tokens = self.tokens.lock().map_err(|_| EgressRefusal::CredentialUnavailable)?;
            if tokens.accepts(token) {
                return Ok(());
            }
            tokens.refuses(token) || tokens.exhausted()
        };
        let unknown_account = !self.learning
            && self.subject.lock().map_err(|_| EgressRefusal::CredentialUnavailable)?.is_none();
        Err(if unknown_account {
            EgressRefusal::CredentialUnavailable
        } else if asked_and_refused {
            EgressRefusal::ForeignCredential
        } else {
            EgressRefusal::IdentityUnverified
        })
    }

    fn wants(&self, token: &str) -> bool {
        let known_account =
            self.learning || self.subject.lock().is_ok_and(|subject| subject.is_some());
        known_account
            && self.tokens.lock().is_ok_and(|tokens| {
                !tokens.accepts(token)
                    && !tokens.refuses(token)
                    && !tokens.exhausted()
                    && tokens.unanswered < MAX_UNANSWERED_LOOKUPS
            })
    }

    fn settle(
        &self,
        token: String,
        subject: Option<String>,
    ) -> std::result::Result<(), EgressRefusal> {
        let Some(subject) = subject else {
            let mut tokens =
                self.tokens.lock().map_err(|_| EgressRefusal::CredentialUnavailable)?;
            tokens.unanswered = tokens.unanswered.saturating_add(1);
            return Ok(());
        };
        let mut own = self.subject.lock().map_err(|_| EgressRefusal::CredentialUnavailable)?;
        let mut tokens = self.tokens.lock().map_err(|_| EgressRefusal::CredentialUnavailable)?;
        if self.learning && own.is_none() {
            *own = Some(subject.clone());
        }
        let matches = own.as_ref() == Some(&subject);
        tokens.unanswered = 0;
        tokens.settle(token, matches);
        Ok(())
    }
}

struct OwnSubscription {
    account_id: String,
    source: SubscriptionSource,
    tokens: Mutex<KnownTokens>,
}

impl OwnSubscription {
    fn holds(&self, token: &str) -> std::result::Result<bool, EgressRefusal> {
        let mut tokens = self.tokens.lock().map_err(|_| EgressRefusal::CredentialUnavailable)?;
        if tokens.accepts(token) {
            return Ok(true);
        }
        if tokens.refuses(token) || tokens.exhausted() {
            return Ok(false);
        }
        let current =
            self.source.access_token().map_err(|_| EgressRefusal::CredentialUnavailable)?;
        let matches = current == token;
        tokens.settle(token.to_owned(), matches);
        Ok(matches)
    }
}

struct ProfileCredential {
    host: String,
    scope: AccountScope,
    token_kind: ProviderTokenKind,
}

struct ModelCredential {
    host: String,
    account_id: String,
    key: Option<ModelKey>,
}

#[derive(Clone)]
struct ModelKey {
    handle: String,
    base: String,
    routed: bool,
}

fn model_resource<'a>(base: &str, url: &'a Url) -> Option<&'a str> {
    let resource = url.as_str().strip_prefix(base)?.strip_prefix('/')?;
    let path = resource.split('?').next()?;
    PAID_RESOURCES.iter().chain(&FREE_RESOURCES).any(|known| *known == path).then_some(resource)
}

pub struct ProfileCredentials {
    entries: Vec<ProfileCredential>,
    model_entries: Vec<ModelCredential>,
    model_keychain: Arc<dyn ModelKeychain>,
    own_subscription: Option<OwnSubscription>,
    google: Option<GoogleIdentity>,
    known_blocked: &'static [&'static str],
}

impl ProfileCredentials {
    pub fn hold_google_account(&mut self, subject: Option<String>) {
        self.google = Some(GoogleIdentity {
            subject: Arc::new(Mutex::new(subject)),
            learning: false,
            tokens: Mutex::default(),
        });
    }

    pub fn learn_google_account(&mut self, slot: GoogleAccountSlot) {
        self.google =
            Some(GoogleIdentity { subject: slot, learning: true, tokens: Mutex::default() });
    }

    pub fn hold_subscription(&mut self, account: &ModelAccountId, source: SubscriptionSource) {
        self.own_subscription = Some(OwnSubscription {
            account_id: account.as_str().to_owned(),
            source,
            tokens: Mutex::default(),
        });
    }

    pub fn for_key_account(account: &AccountProfile) -> Result<(EgressPolicy, Self)> {
        if !account.enabled || !account.paid_by_key() {
            return Err(refused());
        }
        let (mut policy, mut credentials) = Self::from_profiles(&[])?;
        credentials.allow_model_account(
            &mut policy,
            account.tool,
            &account.credential,
            &account.id,
            false,
        )?;
        Ok((policy, credentials))
    }

    pub fn model_request_url(&self, account_id: &str, target: &str) -> Result<String> {
        let key = self
            .model_entries
            .iter()
            .find(|entry| entry.account_id == account_id)
            .and_then(|entry| entry.key.as_ref())
            .ok_or_else(refused)?;
        let request_base = if key.routed { OPENAI_SERVICE_URL } else { &key.base };
        let base = Url::parse(request_base).map_err(|_| refused())?;
        let origin = base.origin().ascii_serialization();
        let raw = format!("{origin}{target}");
        let url = Url::parse(&raw).map_err(|_| refused())?;
        if !target.starts_with('/')
            || url.as_str() != raw
            || model_resource(request_base, &url).is_none()
        {
            return Err(refused());
        }
        Ok(raw)
    }

    pub fn model_hosts(&self) -> Vec<String> {
        self.model_entries.iter().map(|entry| entry.host.clone()).collect()
    }

    pub fn from_profiles(profiles: &[ProviderProfile]) -> Result<(EgressPolicy, Self)> {
        let mut entries = Vec::new();
        let mut hosts = Vec::new();
        for profile in profiles {
            let api = InstanceOrigin::parse(&profile.account.api_origin)?;
            let web = InstanceOrigin::parse(&profile.account.web_origin)?;
            if api.port() != HTTPS_PORT
                || profile.proxy.is_some()
                || profile.trusted_root_pem.is_some()
            {
                return Err(refused());
            }
            let scope = AccountScope::new(
                ProviderInstance::new(
                    profile.account.kind,
                    profile.account.deployment,
                    api.clone(),
                    web,
                ),
                AccountId::new(&profile.account.account_id)?,
            );
            if entries.iter().any(|entry: &ProfileCredential| {
                entry.host == api.host()
                    && entry.scope.account().as_str() == scope.account().as_str()
            }) {
                return Err(refused());
            }
            if !hosts.iter().any(|allowed: &AllowedHost| allowed.host() == api.host()) {
                hosts.push(AllowedHost::new(api.host(), vec![EgressMethod::Get])?);
            }
            entries.push(ProfileCredential {
                host: api.host().to_owned(),
                scope,
                token_kind: profile.token_kind,
            });
        }
        Ok((
            EgressPolicy::new(hosts),
            Self {
                entries,
                model_entries: Vec::new(),
                model_keychain: Arc::new(OsModelKeychain),
                own_subscription: None,
                google: None,
                known_blocked: &[],
            },
        ))
    }

    pub fn from_configuration(
        profiles: &[ProviderProfile],
        registry: &AccountRegistry,
        selected_account: Option<&ModelAccountId>,
    ) -> Result<(EgressPolicy, Self)> {
        Self::from_configuration_with_keychain(
            profiles,
            registry,
            selected_account,
            Arc::new(OsModelKeychain),
        )
    }

    pub fn from_configuration_with_keychain(
        profiles: &[ProviderProfile],
        registry: &AccountRegistry,
        selected_account: Option<&ModelAccountId>,
        model_keychain: Arc<dyn ModelKeychain>,
    ) -> Result<(EgressPolicy, Self)> {
        let (mut policy, mut credentials) = Self::with_package_hosts(profiles, model_keychain)?;
        if let Some(selected_account) = selected_account {
            let account = registry
                .accounts()
                .iter()
                .find(|account| &account.id == selected_account && account.enabled)
                .ok_or_else(refused)?;
            credentials.allow_model_account(
                &mut policy,
                account.tool,
                &account.credential,
                &account.id,
                true,
            )?;
        }
        Ok((policy, credentials))
    }

    pub fn from_injected_subscription(
        profiles: &[ProviderProfile],
        tool: AccountToolKind,
        account: &ModelAccountId,
    ) -> Result<(EgressPolicy, Self)> {
        let (mut policy, mut credentials) =
            Self::with_package_hosts(profiles, Arc::new(OsModelKeychain))?;
        credentials.allow_model_account(
            &mut policy,
            tool,
            &AccountCredentialReference::SubscriptionProfile,
            account,
            false,
        )?;
        Ok((policy, credentials))
    }

    fn with_package_hosts(
        profiles: &[ProviderProfile],
        model_keychain: Arc<dyn ModelKeychain>,
    ) -> Result<(EgressPolicy, Self)> {
        let (mut policy, mut credentials) = Self::from_profiles(profiles)?;
        credentials.model_keychain = model_keychain;
        for host in PACKAGE_HOSTS {
            if !policy.hosts.iter().any(|allowed| allowed.host() == *host) {
                policy.hosts.push(AllowedHost::new(host, vec![EgressMethod::Get])?);
            }
        }
        Ok((policy, credentials))
    }

    pub fn allow_antigravity_sign_in(
        &mut self,
        policy: &mut EgressPolicy,
        account: &ModelAccountId,
    ) -> Result<()> {
        let hosts = ANTIGRAVITY_SIGN_IN_HOSTS.map(str::to_owned).to_vec();
        self.allow_model_hosts(policy, hosts, account, None)
    }

    fn model_entry(&self, host: &str, account_id: &str) -> Option<&ModelCredential> {
        let opened_by_the_guest = account_id.is_empty() && google_host(host);
        self.model_entries.iter().find(|entry| {
            entry.host == host && (entry.account_id == account_id || opened_by_the_guest)
        })
    }

    fn allow_model_hosts(
        &mut self,
        policy: &mut EgressPolicy,
        hosts: Vec<String>,
        account: &ModelAccountId,
        key: Option<ModelKey>,
    ) -> Result<()> {
        for host in hosts {
            if !policy.hosts.iter().any(|allowed| allowed.host() == host) {
                policy
                    .hosts
                    .push(AllowedHost::new(&host, vec![EgressMethod::Get, EgressMethod::Post])?);
            }
            self.model_entries.push(ModelCredential {
                host,
                account_id: account.as_str().to_owned(),
                key: key.clone(),
            });
        }
        Ok(())
    }

    fn allow_model_account(
        &mut self,
        policy: &mut EgressPolicy,
        tool: AccountToolKind,
        credential: &AccountCredentialReference,
        account: &ModelAccountId,
        refreshable: bool,
    ) -> Result<()> {
        if matches!(credential, AccountCredentialReference::Endpoint { .. }) {
            return Err(refused());
        }
        let (hosts, key) = match credential.key_handle().zip(credential.service_url(tool)) {
            Some((handle, base)) => {
                let url = Url::parse(base).map_err(|_| refused())?;
                let host = url.host_str().ok_or_else(refused)?.to_owned();
                let key = ModelKey {
                    handle: handle.to_owned(),
                    base: base.to_owned(),
                    routed: matches!(
                        credential,
                        AccountCredentialReference::OpenAiCompatible { .. }
                    ),
                };
                (vec![host], Some(key))
            }
            None => match tool {
                AccountToolKind::ClaudeCode => (vec![MODEL_ANTHROPIC_HOST.to_owned()], None),
                AccountToolKind::Codex => {
                    (MODEL_CHATGPT_WORKSPACE_HOSTS.map(str::to_owned).to_vec(), None)
                }
                AccountToolKind::Antigravity => {
                    (ANTIGRAVITY_RUN_HOSTS.map(str::to_owned).to_vec(), None)
                }
            },
        };
        self.allow_model_hosts(policy, hosts, account, key)?;
        if tool == AccountToolKind::Antigravity {
            self.known_blocked = ANTIGRAVITY_BLOCKED_HOSTS;
        }
        if refreshable
            && tool == AccountToolKind::Codex
            && matches!(credential, AccountCredentialReference::SubscriptionProfile)
        {
            policy.hosts.push(AllowedHost::new(CODEX_AUTH_HOST, vec![EgressMethod::Post])?);
            self.model_entries.push(ModelCredential {
                host: CODEX_AUTH_HOST.to_owned(),
                account_id: account.as_str().to_owned(),
                key: None,
            });
        }
        Ok(())
    }
}

impl CredentialAttachment for ProfileCredentials {
    fn known_blocked_hosts(&self) -> &'static [&'static str] {
        self.known_blocked
    }

    fn admit(
        &self,
        host: &str,
        account_id: &str,
        url: &Url,
        headers: &[(String, String)],
    ) -> std::result::Result<(), EgressRefusal> {
        let Some(entry) = self.model_entry(host, account_id) else {
            return refuse_any_credential(headers);
        };
        if let Some(key) = &entry.key {
            return model_resource(&key.base, url).map(|_| ()).ok_or(EgressRefusal::PathNotAllowed);
        }
        for header in presented_credentials(headers) {
            let token = bearer_token(header).ok_or(EgressRefusal::ForeignCredential)?;
            if google_host(host) {
                self.google.as_ref().ok_or(EgressRefusal::ForeignCredential)?.admit(token)?;
                continue;
            }
            let own = self
                .own_subscription
                .as_ref()
                .filter(|own| own.account_id == account_id)
                .ok_or(EgressRefusal::ForeignCredential)?;
            if !own.holds(token)? {
                return Err(EgressRefusal::ForeignCredential);
            }
        }
        Ok(())
    }

    fn unidentified_token(
        &self,
        host: &str,
        account_id: &str,
        headers: &[(String, String)],
    ) -> Option<String> {
        if !google_host(host) || self.model_entry(host, account_id).is_none() {
            return None;
        }
        let token = presented_credentials(headers).find_map(bearer_token)?;
        self.google.as_ref()?.wants(token).then(|| token.to_owned())
    }

    fn identified(
        &self,
        token: String,
        subject: Option<String>,
    ) -> std::result::Result<(), EgressRefusal> {
        self.google.as_ref().ok_or(EgressRefusal::ForeignCredential)?.settle(token, subject)
    }

    fn authorization(
        &self,
        host: &str,
        account_id: &str,
        url: &Url,
    ) -> Result<Option<(HeaderName, HeaderValue)>> {
        if PACKAGE_HOSTS.contains(&host) {
            return Ok(None);
        }
        if let Some(entry) = self.model_entry(host, account_id) {
            return match &entry.key {
                Some(key) if model_resource(&key.base, url).is_some() => {
                    let secret = self.model_keychain.read(&key.handle).map_err(|_| refused())?;
                    let (name, prefix) = if host == MODEL_ANTHROPIC_HOST {
                        (HeaderName::from_static(ANTHROPIC_KEY_HEADER), &b""[..])
                    } else {
                        (AUTHORIZATION, BEARER_PREFIX)
                    };
                    Ok(Some((name, secret.header(prefix).map_err(|_| refused())?)))
                }
                _ => Ok(None),
            };
        }
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.host == host && entry.scope.account().as_str() == account_id)
            .ok_or_else(refused)?;
        let token = match entry.token_kind {
            ProviderTokenKind::PersonalAccess => OsApiCredentialStore.load(&entry.scope)?,
            ProviderTokenKind::OAuth => {
                let envelope = OsOAuthCredentialStore.load(&entry.scope)?;
                if let Some(expires_at) = envelope.expires_at() {
                    let now =
                        SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| refused())?;
                    let now = i64::try_from(now.as_secs()).map_err(|_| refused())?;
                    if now >= expires_at {
                        return Err(refused());
                    }
                }
                envelope.access().to_api_token()?
            }
        };
        let scheme = if entry.token_kind == ProviderTokenKind::OAuth {
            AuthScheme::Bearer
        } else {
            AuthScheme::default_for(entry.scope.instance().kind())
        };
        let credential = BoundCredential::new(
            entry.scope.clone(),
            entry.scope.instance().origin().clone(),
            scheme,
            token,
        )?;
        credential.authorize(url).map(Some)
    }

    fn upstream(&self, account_id: &str, url: &Url) -> Result<Option<Url>> {
        let Some(resource) = model_resource(OPENAI_SERVICE_URL, url) else { return Ok(None) };
        self.model_entries
            .iter()
            .filter(|entry| entry.account_id == account_id)
            .find_map(|entry| entry.key.as_ref().filter(|key| key.routed))
            .map(|key| Url::parse(&format!("{}/{resource}", key.base)).map_err(|_| refused()))
            .transpose()
    }

    fn paid(&self, account_id: &str, url: &Url) -> bool {
        self.model_entries
            .iter()
            .filter(|entry| entry.account_id == account_id)
            .filter_map(|entry| model_resource(&entry.key.as_ref()?.base, url)?.split('?').next())
            .any(|resource| PAID_RESOURCES.contains(&resource))
    }
}

struct SecretScrubber {
    secret: ModelSecret,
    held: Vec<u8>,
    spend: Option<SpendReservation>,
}

impl SecretScrubber {
    fn new(authorization: &HeaderValue) -> Result<Self> {
        let secret = authorization
            .as_bytes()
            .rsplit(|byte| byte.is_ascii_whitespace())
            .next()
            .ok_or_else(refused)?;
        let secret = ModelSecret::new(secret.to_vec()).map_err(|_| refused())?;
        Ok(Self { secret, held: Vec::new(), spend: None })
    }

    fn scrub(&mut self, chunk: &[u8]) -> Vec<u8> {
        if let Some(spend) = &mut self.spend {
            spend.observe(chunk);
        }
        let secret = self.secret.as_bytes();
        let mut pending = std::mem::take(&mut self.held);
        pending.extend_from_slice(chunk);
        let mut clean = Vec::with_capacity(pending.len());
        let mut rest = pending.as_slice();
        while let Some(at) = rest.windows(secret.len()).position(|window| window == secret) {
            clean.extend_from_slice(&rest[..at]);
            clean.extend_from_slice(REDACTED_SECRET);
            rest = &rest[at + secret.len()..];
        }
        let longest = rest.len().min(secret.len() - 1);
        let split = (1..=longest)
            .rev()
            .find(|length| rest.ends_with(&secret[..*length]))
            .map_or(rest.len(), |length| rest.len() - length);
        let (safe, held) = rest.split_at(split);
        clean.extend_from_slice(safe);
        self.held = held.to_vec();
        clean
    }

    async fn finish(&mut self) -> Result<Vec<u8>> {
        if let Some(spend) = self.spend.take() {
            spend.settle().await?;
        }
        Ok(std::mem::take(&mut self.held))
    }

    fn waive(&mut self) {
        if let Some(spend) = &mut self.spend {
            spend.waive();
        }
    }

    async fn body(mut self, status: u16, body: EgressBody) -> Result<EgressBody> {
        if !SUCCESS_STATUSES.contains(&status) {
            self.waive();
        }
        Ok(match body {
            EgressBody::Complete(bytes) => {
                let mut clean = self.scrub(&bytes);
                clean.append(&mut self.finish().await?);
                EgressBody::Complete(clean)
            }
            EgressBody::Streaming(input) => EgressBody::Streaming(self.relay(input)),
            EgressBody::Chunked(input) => EgressBody::Chunked(self.relay(input)),
            socket @ EgressBody::WebSocket { .. } => socket,
        })
    }

    fn relay(
        mut self,
        mut input: mpsc::Receiver<Result<Option<Vec<u8>>>>,
    ) -> mpsc::Receiver<Result<Option<Vec<u8>>>> {
        let (output, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        tokio::spawn(async move {
            loop {
                let item = tokio::select! {
                    biased;
                    () = output.closed() => return,
                    item = input.recv() => item,
                };
                let Some(item) = item else { return };
                let (clean, end) = match item {
                    Ok(Some(chunk)) => (self.scrub(&chunk), None),
                    Ok(None) => match self.finish().await {
                        Ok(held) => (held, Some(Ok(None))),
                        Err(error) => (Vec::new(), Some(Err(error))),
                    },
                    Err(error) => (Vec::new(), Some(Err(error))),
                };
                for part in clean.chunks(STREAM_CHUNK_BYTES) {
                    if output.send(Ok(Some(part.to_vec()))).await.is_err() {
                        return;
                    }
                }
                if let Some(end) = end {
                    let _ = output.send(end).await;
                    return;
                }
            }
        });
        receiver
    }
}

#[derive(Clone)]
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>> {
        let addresses = (host, HTTPS_PORT).to_socket_addrs().map_err(|_| refused())?;
        let answers: Vec<IpAddr> = addresses.map(|address| address.ip()).collect();
        if answers.is_empty() {
            return Err(refused());
        }
        Ok(answers)
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(self.clone())
    }
}

pub trait Resolver: Send + Sync {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>>;
    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync>;
}

struct ResolvedAnswers(Vec<IpAddr>);

impl Resolver for ResolvedAnswers {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        Ok(self.0.clone())
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(Self(self.0.clone()))
    }
}

async fn resolve_with_deadline<R: Resolver + ?Sized>(
    resolver: &R,
    host: &str,
    unavailable: EgressRefusal,
) -> std::result::Result<Vec<IpAddr>, EgressRefusal> {
    let deadline = tokio::time::Instant::now() + DNS_RESOLUTION_TIMEOUT;
    let permits = DNS_RESOLUTION_PERMITS
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_DNS_RESOLUTIONS)));
    let permit = tokio::time::timeout_at(deadline, Arc::clone(permits).acquire_owned())
        .await
        .map_err(|_| EgressRefusal::ResolutionTimedOut)?
        .map_err(|_| EgressRefusal::ResolutionTimedOut)?;
    let worker = resolver.duplicate();
    let host = host.to_owned();
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        worker.resolve(&host)
    });
    match tokio::time::timeout_at(deadline, task).await {
        Ok(Ok(Ok(answers))) => Ok(answers),
        Ok(Ok(Err(_))) | Ok(Err(_)) => Err(unavailable),
        Err(_) => Err(EgressRefusal::ResolutionTimedOut),
    }
}

pub trait Connector {
    type Connection;

    fn connect(&self, destination: &PinnedDestination) -> Result<Self::Connection>;
}

struct ApprovedConnector;

impl Connector for ApprovedConnector {
    type Connection = ();

    fn connect(&self, _destination: &PinnedDestination) -> Result<()> {
        Ok(())
    }
}

pub struct EgressService {
    policy: EgressPolicy,
}

pub struct EgressExchangeContext {
    pub session: MicroVmSessionId,
    pub first_reply_deadline: tokio::time::Instant,
    pub spend: Option<Arc<RunSpendMeter>>,
}

impl EgressService {
    pub fn new(policy: EgressPolicy) -> Self {
        Self { policy }
    }

    pub async fn execute(
        &self,
        session: MicroVmSessionId,
        request: EgressRequest,
        body: &[u8],
        resolver: &(impl Resolver + ?Sized),
        transport: &(impl HttpTransport + ?Sized),
        credentials: &(impl CredentialAttachment + ?Sized),
    ) -> Result<EgressExchange> {
        self.execute_until(
            EgressExchangeContext {
                session,
                first_reply_deadline: tokio::time::Instant::now() + EGRESS_FIRST_REPLY_TIMEOUT,
                spend: None,
            },
            request,
            body,
            resolver,
            transport,
            credentials,
        )
        .await
    }

    pub async fn execute_until(
        &self,
        context: EgressExchangeContext,
        request: EgressRequest,
        body: &[u8],
        resolver: &(impl Resolver + ?Sized),
        transport: &(impl HttpTransport + ?Sized),
        credentials: &(impl CredentialAttachment + ?Sized),
    ) -> Result<EgressExchange> {
        let EgressExchangeContext { session, first_reply_deadline, spend } = context;
        let (mut proxy, nonce) = EgressProxy::new(session.clone(), self.policy.clone())?;
        proxy.current_host = event_host(&request.url);
        proxy.known_blocked = credentials.known_blocked_hosts();
        let result = tokio::time::timeout_at(first_reply_deadline, async {
            match self.identify(&session, &request, resolver, transport, credentials).await {
                Ok(()) => {
                    Self::execute_checked(
                        &mut proxy,
                        &nonce,
                        (request, body, spend),
                        resolver,
                        transport,
                        credentials,
                    )
                    .await
                }
                Err(error) => Err(error),
            }
        })
        .await;
        let response = match result {
            Ok(response) => response,
            Err(_) => {
                proxy.fail_pending_hop();
                Err(Error::MicroVmFailed {
                    stage: MicroVmStage::Egress,
                    session_id: session,
                    cause: None,
                })
            }
        };
        Ok(EgressExchange { decisions: proxy.events().iter().cloned().collect(), response })
    }

    async fn identify(
        &self,
        session: &MicroVmSessionId,
        request: &EgressRequest,
        resolver: &(impl Resolver + ?Sized),
        transport: &(impl HttpTransport + ?Sized),
        credentials: &(impl CredentialAttachment + ?Sized),
    ) -> Result<()> {
        let host = event_host(&request.url);
        let Some(token) =
            credentials.unidentified_token(&host, &request.account_id, &request.headers)
        else {
            return Ok(());
        };
        let lookup = EgressRequest {
            url: GOOGLE_IDENTITY_URL.to_owned(),
            method: EgressMethod::Get,
            account_id: request.account_id.clone(),
            headers: vec![(AUTHORIZATION_HEADER.to_owned(), format!("{BEARER_SCHEME}{token}"))],
        };
        let (mut proxy, nonce) = EgressProxy::new(session.clone(), self.policy.clone())?;
        proxy.current_host = event_host(&lookup.url);
        let reply = Self::execute_checked(
            &mut proxy,
            &nonce,
            (lookup, &[], None),
            resolver,
            transport,
            &IdentityLookup,
        )
        .await;
        let subject = match reply {
            Ok(reply) if SUCCESS_STATUSES.contains(&reply.status) => {
                google_subject(reply.body).await
            }
            Ok(_) | Err(_) => None,
        };
        credentials.identified(token, subject).map_err(|_| refused())
    }

    async fn execute_checked(
        proxy: &mut EgressProxy,
        nonce: &EgressNonce,
        (mut request, body, spend): (EgressRequest, &[u8], Option<Arc<RunSpendMeter>>),
        resolver: &(impl Resolver + ?Sized),
        transport: &(impl HttpTransport + ?Sized),
        credentials: &(impl CredentialAttachment + ?Sized),
    ) -> Result<EgressResponse> {
        let session = &proxy.session.clone();
        let header_host =
            Url::parse(&request.url).ok().and_then(|url| url.host_str().map(str::to_owned));
        let chatgpt_host = header_host.as_deref().is_some_and(chatgpt_workspace_host);
        let google = header_host.as_deref().is_some_and(google_host);
        if websocket_request_key(&request).is_err()
            || request.headers.len() > MAX_GUEST_HEADERS
            || request.headers.iter().any(|(name, value)| {
                !matches!(
                    name.as_str(),
                    "authorization"
                        | ANTHROPIC_KEY_HEADER
                        | ANTHROPIC_VERSION_HEADER
                        | ANTHROPIC_BETA_HEADER
                        | ACCEPT_HEADER
                        | CHATGPT_ACCOUNT_HEADER
                        | ACCOUNT_ROUTING_HEADER
                        | FEDRAMP_HEADER
                        | CONTENT_ENCODING_HEADER
                        | UPGRADE_HEADER
                        | CONNECTION_HEADER
                        | WEBSOCKET_KEY_HEADER
                        | WEBSOCKET_VERSION_HEADER
                        | OPENAI_BETA_HEADER
                ) && !(google && GOOGLE_CLIENT_HEADERS.contains(&name.as_str()))
                    || (name == OPENAI_BETA_HEADER && !chatgpt_host)
                    || (name == CHATGPT_ACCOUNT_HEADER && !chatgpt_host)
                    || (name == FEDRAMP_HEADER && (!chatgpt_host || value != FEDRAMP_TRUE))
                    || (name == ACCOUNT_ROUTING_HEADER
                        && (!chatgpt_host
                            || !matches!(
                                value.as_str(),
                                ACCOUNT_ROUTING_US | ACCOUNT_ROUTING_US_CR
                            )))
                    || (name == CONTENT_ENCODING_HEADER
                        && (request.method != EgressMethod::Post
                            || !((chatgpt_host && value == ZSTD_CONTENT_ENCODING)
                                || (google && value == GZIP_CONTENT_ENCODING))))
                    || value.len() > MAX_GUEST_HEADER_VALUE_BYTES
                    || HeaderValue::try_from(value.as_str()).is_err()
            })
            || (header_host.as_deref() == Some(PACKAGE_NIX_CACHE_HOST)
                && request.headers.iter().any(|(name, _)| name != ACCEPT_HEADER))
            || (header_host.as_deref() == Some(CODEX_AUTH_HOST)
                && request.headers.iter().any(|(name, _)| name != ACCEPT_HEADER))
            || (!request.headers.is_empty()
                && !chatgpt_host
                && !google
                && !matches!(
                    header_host.as_deref(),
                    Some(
                        MODEL_OPENAI_HOST
                            | MODEL_ANTHROPIC_HOST
                            | CODEX_AUTH_HOST
                            | PACKAGE_NIX_CACHE_HOST
                    )
                ))
        {
            proxy.record(
                &event_host(&request.url),
                EgressDecision::Refused(EgressRefusal::InvalidRequest),
            );
            return Err(refused());
        }
        let body_refusal = if body.len() > MAX_EGRESS_BODY_BYTES {
            Some(EgressRefusal::RequestTooLarge)
        } else if request.method != EgressMethod::Post && !body.is_empty() {
            Some(EgressRefusal::InvalidRequest)
        } else {
            None
        };
        if let Some(refusal) = body_refusal {
            proxy.record(&event_host(&request.url), EgressDecision::Refused(refusal));
            return Err(refused());
        }
        let guest_url = Url::parse(&request.url).map_err(|_| {
            proxy
                .record(INVALID_EVENT_HOST, EgressDecision::Refused(EgressRefusal::InvalidRequest));
            refused()
        })?;
        if let Some(upstream) = credentials.upstream(&request.account_id, &guest_url)? {
            request.url = upstream.to_string();
        }
        for hop in 0..=MAX_REDIRECTS {
            let hop_started = Instant::now();
            proxy.current_host = event_host(&request.url);
            let probe = ResolvedAnswers(vec![IpAddr::V4(DNS_POLICY_PROBE_ADDRESS)]);
            let checked = if hop == 0 {
                proxy.authorize(session, nonce, &request, &probe)?
            } else {
                proxy.authorize_redirect(session, nonce, &request, &probe)?
            };
            let host = checked.tls_host();
            let answers = match resolve_with_deadline(
                resolver,
                host,
                EgressRefusal::AddressForbidden,
            )
            .await
            {
                Ok(answers) => answers,
                Err(reason) => {
                    proxy.record(host, EgressDecision::Refused(reason.clone()));
                    return Err(resolution_error(reason));
                }
            };
            let resolved = ResolvedAnswers(answers);
            let pinned = if hop == 0 {
                proxy.authorize(session, nonce, &request, &resolved)?
            } else {
                proxy.authorize_redirect(session, nonce, &request, &resolved)?
            };
            let url = Url::parse(&request.url).map_err(|_| refused())?;
            if let Err(reason) =
                credentials.admit(pinned.tls_host(), &request.account_id, &url, &request.headers)
            {
                proxy.record(pinned.tls_host(), EgressDecision::Refused(reason));
                return Err(refused());
            }
            let authorization =
                match credentials.authorization(pinned.tls_host(), &request.account_id, &url) {
                    Ok(value) => value,
                    Err(_) => {
                        proxy.record(
                            pinned.tls_host(),
                            EgressDecision::Refused(EgressRefusal::CredentialUnavailable),
                        );
                        return Err(refused());
                    }
                };
            let mut scrubber =
                authorization.as_ref().map(|(_, value)| SecretScrubber::new(value)).transpose()?;
            let answers = match resolve_with_deadline(
                resolver,
                pinned.tls_host(),
                EgressRefusal::ResolutionChanged,
            )
            .await
            {
                Ok(answers) => answers,
                Err(reason) => {
                    proxy.record(pinned.tls_host(), EgressDecision::Refused(reason.clone()));
                    return Err(resolution_error(reason));
                }
            };
            let mut counted_body = None;
            if let Some(scrubber) = &mut scrubber
                && credentials.paid(&request.account_id, &url)
            {
                let meter = spend
                    .clone()
                    .filter(|_| request.method == EgressMethod::Post)
                    .ok_or_else(refused)?;
                let (reservation, counted) = meter.begin(&url, body).await?;
                scrubber.spend = Some(reservation);
                counted_body = Some(counted);
            }
            let sent = match &counted_body {
                Some(counted) => counted.as_slice(),
                None => body,
            };
            proxy.connect(&pinned, &ResolvedAnswers(answers), &ApprovedConnector)?;
            if let Some(spend) = scrubber.as_mut().and_then(|scrubber| scrubber.spend.as_mut()) {
                spend.sent();
            }
            let reply = match transport.exchange(&pinned, &request, sent, authorization).await {
                Ok(reply) => reply,
                Err(error) => {
                    if let Some(scrubber) = &mut scrubber
                        && matches!(error, Error::MicroVmFailed { .. })
                    {
                        scrubber.waive();
                    }
                    proxy.fail_hop(pinned.tls_host());
                    return Err(refused());
                }
            };
            let elapsed_ms =
                u64::try_from(hop_started.elapsed().as_millis()).map_err(|_| refused())?;
            proxy.complete_hop(pinned.tls_host(), reply.status, elapsed_ms)?;
            if REDIRECT_STATUSES.contains(&reply.status)
                && let Some(location) = reply.location
            {
                if hop == MAX_REDIRECTS
                    || request.method != EgressMethod::Get
                    || !request.headers.is_empty()
                {
                    proxy.record(
                        pinned.tls_host(),
                        EgressDecision::Refused(EgressRefusal::RedirectNotAllowed),
                    );
                    return Err(refused());
                }
                let next = match url.join(&location) {
                    Ok(next) => next,
                    Err(_) => {
                        proxy.record(
                            pinned.tls_host(),
                            EgressDecision::Refused(EgressRefusal::RedirectNotAllowed),
                        );
                        return Err(refused());
                    }
                };
                request.url = next.to_string();
                continue;
            }
            let body = match scrubber {
                Some(scrubber) => scrubber.body(reply.status, reply.body).await?,
                None => reply.body,
            };
            return Ok(EgressResponse { status: reply.status, body });
        }
        Err(refused())
    }
}

fn google_host(host: &str) -> bool {
    ANTIGRAVITY_RUN_HOSTS.contains(&host) || ANTIGRAVITY_SIGN_IN_HOSTS.contains(&host)
}

fn resolution_error(reason: EgressRefusal) -> Error {
    if reason == EgressRefusal::ResolutionTimedOut {
        Error::MicroVmRefused {
            stage: MicroVmStage::Egress,
            reason: MicroVmRefusal::EgressDnsTimedOut,
        }
    } else {
        refused()
    }
}

pub struct PinnedDestination {
    session: MicroVmSessionId,
    nonce: EgressNonce,
    host: String,
    address: IpAddr,
    answers: Vec<IpAddr>,
}

impl PinnedDestination {
    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(self.address, HTTPS_PORT)
    }

    pub fn tls_host(&self) -> &str {
        &self.host
    }
}

struct EgressEventBuffer {
    events: VecDeque<EgressEvent>,
}

impl EgressEventBuffer {
    fn new() -> Self {
        Self { events: VecDeque::with_capacity(MAX_EGRESS_EVENTS) }
    }

    fn push(&mut self, event: EgressEvent) {
        if self.events.len() == MAX_EGRESS_EVENTS {
            let _ = self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

pub struct EgressProxy {
    session: MicroVmSessionId,
    nonce: EgressNonce,
    policy: EgressPolicy,
    events: EgressEventBuffer,
    current_host: String,
    known_blocked: &'static [&'static str],
}

impl EgressProxy {
    pub fn new(session: MicroVmSessionId, policy: EgressPolicy) -> Result<(Self, EgressNonce)> {
        let mut bytes = [0; NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| refused())?;
        let nonce = EgressNonce(bytes);
        Ok((
            Self {
                session,
                nonce: nonce.clone(),
                policy,
                events: EgressEventBuffer::new(),
                current_host: INVALID_EVENT_HOST.to_owned(),
                known_blocked: &[],
            },
            nonce,
        ))
    }

    pub fn events(&self) -> &VecDeque<EgressEvent> {
        &self.events.events
    }

    pub fn authorize(
        &mut self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &(impl Resolver + ?Sized),
    ) -> Result<PinnedDestination> {
        let result = self.authorize_checked(session, nonce, request, resolver, false);
        if let Err(reason) = &result {
            self.record(&event_host(&request.url), EgressDecision::Refused(reason.clone()));
        }
        result.map_err(|_| refused())
    }

    pub fn authorize_redirect(
        &mut self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &(impl Resolver + ?Sized),
    ) -> Result<PinnedDestination> {
        let result = self.authorize_checked(session, nonce, request, resolver, true);
        if let Err(reason) = &result {
            self.record(&event_host(&request.url), EgressDecision::Refused(reason.clone()));
        }
        result.map_err(|_| refused())
    }

    pub fn connect<C: Connector>(
        &mut self,
        pinned: &PinnedDestination,
        resolver: &(impl Resolver + ?Sized),
        connector: &C,
    ) -> Result<C::Connection> {
        if let Err(reason) = self.connect_checked(pinned, resolver) {
            self.record(pinned.tls_host(), EgressDecision::Refused(reason));
            return Err(refused());
        }
        let result = connector.connect(pinned);
        self.record(
            pinned.tls_host(),
            if result.is_ok() { EgressDecision::Allowed } else { EgressDecision::ConnectFailed },
        );
        result
    }

    fn authorize_checked(
        &self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &(impl Resolver + ?Sized),
        redirect: bool,
    ) -> std::result::Result<PinnedDestination, EgressRefusal> {
        self.check_identity(session, nonce)?;
        let url = Url::parse(&request.url).map_err(|_| EgressRefusal::InvalidRequest)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.fragment().is_some()
        {
            return Err(EgressRefusal::InvalidRequest);
        }
        let host = match url.host_str() {
            Some(host)
                if valid_host(host) && !host.contains('*') && host.parse::<IpAddr>().is_err() =>
            {
                host
            }
            _ => return Err(EgressRefusal::InvalidRequest),
        };
        let authority = request
            .url
            .strip_prefix("https://")
            .ok_or(EgressRefusal::InvalidRequest)?
            .split(['/', '?', '#'])
            .next()
            .ok_or(EgressRefusal::InvalidRequest)?;
        if authority != host {
            return Err(EgressRefusal::InvalidRequest);
        }
        if !self.policy.hosts.iter().any(|allowed| {
            host_matches(&allowed.host, host) && allowed.methods.contains(&request.method)
        }) {
            return Err(if redirect {
                EgressRefusal::RedirectNotAllowed
            } else if self.known_blocked.contains(&host) {
                EgressRefusal::KnownHostBlocked
            } else {
                EgressRefusal::HostNotAllowed
            });
        }
        if path_refused(host, &request.method, &url) {
            eprintln!("agent egress refused path: {host}{:.200}", url.path());
            return Err(EgressRefusal::PathNotAllowed);
        }
        let answers = resolver.resolve(host).map_err(|_| EgressRefusal::AddressForbidden)?;
        if answers.is_empty() || answers.iter().any(|address| forbidden(*address)) {
            return Err(EgressRefusal::AddressForbidden);
        }
        let address = answers[0];
        Ok(PinnedDestination {
            session: session.clone(),
            nonce: nonce.clone(),
            host: host.to_owned(),
            address,
            answers,
        })
    }

    fn connect_checked(
        &self,
        pinned: &PinnedDestination,
        resolver: &(impl Resolver + ?Sized),
    ) -> std::result::Result<(), EgressRefusal> {
        self.check_identity(&pinned.session, &pinned.nonce)?;
        let mut current =
            resolver.resolve(&pinned.host).map_err(|_| EgressRefusal::ResolutionChanged)?;
        if current.is_empty() || current.iter().any(|address| forbidden(*address)) {
            return Err(EgressRefusal::AddressForbidden);
        }
        let mut approved = pinned.answers.clone();
        current.sort_unstable();
        approved.sort_unstable();
        if current != approved {
            return Err(EgressRefusal::ResolutionChanged);
        }
        Ok(())
    }

    fn check_identity(
        &self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
    ) -> std::result::Result<(), EgressRefusal> {
        if session != &self.session {
            return Err(EgressRefusal::WrongSession);
        }
        if nonce != &self.nonce {
            return Err(EgressRefusal::WrongNonce);
        }
        Ok(())
    }

    fn record(&mut self, host: &str, decision: EgressDecision) {
        self.events.push(EgressEvent {
            session: self.session.clone(),
            host: host.to_owned(),
            decision,
            status: None,
            elapsed_ms: None,
        });
    }

    fn complete_hop(&mut self, host: &str, status: u16, elapsed_ms: u64) -> Result<()> {
        let event = self.events.events.back_mut().ok_or_else(refused)?;
        if event.host != host || event.decision != EgressDecision::Allowed {
            return Err(refused());
        }
        event.status = Some(status);
        event.elapsed_ms = Some(elapsed_ms);
        Ok(())
    }

    fn fail_hop(&mut self, host: &str) {
        if let Some(event) = self.events.events.back_mut()
            && event.host == host
            && event.decision == EgressDecision::Allowed
        {
            event.decision = EgressDecision::ConnectFailed;
        } else {
            self.record(host, EgressDecision::ConnectFailed);
        }
    }

    fn fail_pending_hop(&mut self) {
        if let Some(event) = self.events.events.back_mut()
            && event.decision == EgressDecision::Allowed
            && event.status.is_none()
        {
            event.decision = EgressDecision::ConnectFailed;
        } else {
            self.record(&self.current_host.clone(), EgressDecision::ConnectFailed);
        }
    }
}

pub struct Gateway {
    session: MicroVmSessionId,
    capability: GatewayCapability,
    active: Arc<AtomicBool>,
    events: EgressEventBuffer,
}

pub struct Channel {
    session: MicroVmSessionId,
    active: Arc<AtomicBool>,
}

impl Channel {
    pub fn session(&self) -> &MicroVmSessionId {
        &self.session
    }

    pub fn require_active(&self, gateway: &mut Gateway) -> Result<()> {
        gateway.check_channel(self)
    }
}

impl Gateway {
    pub fn new(session: MicroVmSessionId) -> Result<(Self, GatewayCapability)> {
        let mut bytes = [0; NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| refused())?;
        let capability = GatewayCapability(bytes);
        Ok((
            Self {
                session,
                capability: capability.clone(),
                active: Arc::new(AtomicBool::new(true)),
                events: EgressEventBuffer::new(),
            },
            capability,
        ))
    }

    pub fn events(&self) -> &VecDeque<EgressEvent> {
        &self.events.events
    }

    pub fn open(
        &mut self,
        session: &MicroVmSessionId,
        capability: &GatewayCapability,
    ) -> Result<Channel> {
        let result = if !self.active.load(Ordering::Acquire) {
            Err(EgressRefusal::Revoked)
        } else if session != &self.session {
            Err(EgressRefusal::WrongSession)
        } else if capability != &self.capability {
            Err(EgressRefusal::WrongCapability)
        } else {
            Ok(Channel { session: self.session.clone(), active: Arc::clone(&self.active) })
        };
        self.record_invalid_host_decision(&result);
        result.map_err(|_| refused())
    }

    fn record_invalid_host_decision<T>(&mut self, result: &std::result::Result<T, EgressRefusal>) {
        self.events.push(EgressEvent {
            session: self.session.clone(),
            host: INVALID_EVENT_HOST.to_owned(),
            decision: match result {
                Ok(_) => EgressDecision::Allowed,
                Err(reason) => EgressDecision::Refused(reason.clone()),
            },
            status: None,
            elapsed_ms: None,
        });
    }

    fn check_channel(&mut self, channel: &Channel) -> Result<()> {
        let result =
            if !Arc::ptr_eq(&self.active, &channel.active) || channel.session != self.session {
                Err(EgressRefusal::WrongSession)
            } else if !self.active.load(Ordering::Acquire) {
                Err(EgressRefusal::Revoked)
            } else {
                Ok(())
            };
        self.record_invalid_host_decision(&result);
        result.map_err(|_| refused())
    }

    pub fn revoke(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

pub(crate) fn refused() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied }
}

fn not_sent(session: &MicroVmSessionId) -> Error {
    Error::MicroVmFailed { stage: MicroVmStage::Egress, session_id: session.clone(), cause: None }
}

fn event_host(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(url) => match url.host_str() {
            Some(host) if valid_host(host) => host.to_owned(),
            _ => INVALID_EVENT_HOST.to_owned(),
        },
        Err(_) => INVALID_EVENT_HOST.to_owned(),
    }
}

fn valid_host(host: &str) -> bool {
    let value = match host.strip_prefix("*.") {
        Some(suffix) => suffix,
        None => host,
    };
    !value.is_empty()
        && host.len() <= MAX_EGRESS_HOST_BYTES
        && value.parse::<IpAddr>().is_err()
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= MAX_DNS_LABEL_BYTES
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

fn chatgpt_workspace_host(host: &str) -> bool {
    MODEL_CHATGPT_WORKSPACE_HOSTS.contains(&host)
}

fn host_matches(allowed: &str, actual: &str) -> bool {
    match allowed.strip_prefix("*.") {
        Some(suffix) => actual.split_once('.').is_some_and(|(_, remainder)| remainder == suffix),
        None => allowed == actual,
    }
}

pub(crate) fn forbidden(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => forbidden_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4() {
                return forbidden_v4(mapped);
            }
            let segments = ip.segments();
            segments[0] & IPV6_GLOBAL_UNICAST_MASK != IPV6_GLOBAL_UNICAST_PREFIX
                || segments[0] == IPV6_TRANSITION_PREFIX
                || (segments[0] == IPV6_SPECIAL_PREFIX
                    && (segments[1] == IPV6_TEREDO_SUFFIX
                        || segments[1] == IPV6_DOCUMENTATION_SUFFIX))
        }
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_unspecified()
        || NON_GLOBAL_V4_NETWORKS.iter().any(|(network, prefix)| {
            let mask = u32::MAX << (u32::BITS - u32::from(*prefix));
            u32::from(ip) & mask == u32::from(*network) & mask
        })
}

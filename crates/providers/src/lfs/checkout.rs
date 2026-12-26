use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::future::Future;
use std::io::Read;
use std::net::SocketAddr;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::stream;
use git_engine::{
    ClientCertificate, ConnectionSettings, GitCredential, HttpSettings, LfsHop, LfsObject,
    LfsServer, TransferAgent,
};
use openssl::pkey::PKey;
use reqwest::header::{
    ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HeaderName, HeaderValue, LOCATION,
    WWW_AUTHENTICATE,
};
use reqwest::redirect::Policy;
use reqwest::{Certificate, Client, Identity, Method, NoProxy, Proxy, Response, StatusCode, Url};
use shared_errors::{Error, LfsDownloadRefusal, Result};

use super::address::AddressPolicy;
use super::{
    BatchRequestBody, BatchResponseAction, BatchResponseBody, BatchResponseObject, CONNECT_TIMEOUT,
    DownloadAction, LFS_MEDIA_TYPE, LfsProgress, MAX_HREF_BYTES, MAX_STORAGE_HEADER_NAME_BYTES,
    MAX_STORAGE_HEADER_VALUE_BYTES, MINIMUM_THROUGHPUT_GRACE, OBJECT_IDLE_TIMEOUT,
    RESPONSE_HEADER_TIMEOUT, batch_url, download_timeout, receive_body, refusal, status_refusal,
};

const HTTP: &str = "http";
const OCTET_STREAM: &str = "application/octet-stream";
const UPLOAD_PART_BYTES: u64 = 64 * 1024;
const IDLE_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const LOCKS_PATH_SUFFIX: &str = "/locks/verify";
const LOCKS_PER_PAGE: u32 = 100;
const HTTPS: &str = "https";
const MAX_ANSWER_BYTES: usize = 4 * 1024 * 1024;
const MAX_ANSWER_HEADERS: usize = 64;
const MAX_REDIRECTS: usize = 5;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CERTIFICATE_FILES: usize = 512;
const EXPIRY_MARGIN: Duration = Duration::from_secs(5);
const LONGEST_ACCESS: Duration = Duration::from_secs(24 * 60 * 60);
const KEY_HAS_PASSPHRASE: &str =
    "the key has a passphrase; GitVane can only use a client key without one";
const CLIENTS_POISONED: &str = "the Git LFS connections are unavailable";
const TRANSPORT_HEADERS: [&str; 11] = [
    "host",
    "content-length",
    "connection",
    "keep-alive",
    "transfer-encoding",
    "te",
    "trailer",
    "upgrade",
    "expect",
    "proxy-authorization",
    "proxy-connection",
];

const REDIRECTS: [StatusCode; 5] = [
    StatusCode::MOVED_PERMANENTLY,
    StatusCode::FOUND,
    StatusCode::SEE_OTHER,
    StatusCode::TEMPORARY_REDIRECT,
    StatusCode::PERMANENT_REDIRECT,
];
const LFS_AUTHENTICATE: &str = "lfs-authenticate";
const UNSUPPORTED_SIGN_INS: [&str; 2] = ["negotiate", "ntlm"];
const CHALLENGE_SEPARATOR: char = ',';
const COOKIE_SEPARATOR: &str = "; ";
const HTTP_ONLY_COOKIE: &str = "#HttpOnly_";
const COMMENT: char = '#';
const COOKIE_FIELD_SEPARATOR: char = '\t';
const COOKIE_FLAG: &str = "TRUE";
const SESSION_COOKIE: i64 = 0;

type Headers = Vec<(HeaderName, HeaderValue)>;
type ClientKey = (String, LfsHop, ConnectionSettings);

#[derive(serde::Deserialize)]
struct AccessAnswer {
    #[serde(default)]
    href: String,
    #[serde(default)]
    header: BTreeMap<String, String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    expires_at: Option<String>,
}

pub struct SshAccess {
    href: Option<Url>,
    headers: Headers,
    expires: Option<Instant>,
}

impl SshAccess {
    pub fn parse(answer: &[u8]) -> Result<Self> {
        let invalid =
            || Error::LfsDownload { host: None, reason: LfsDownloadRefusal::AnswerInvalid };
        let answer: AccessAnswer = serde_json::from_slice(answer).map_err(|_| invalid())?;
        let href = if answer.href.is_empty() {
            None
        } else {
            let href = checked_href(&answer.href).ok_or_else(invalid)?;
            if href.scheme() != HTTPS {
                return Err(refusal(host_of(&href), LfsDownloadRefusal::EndpointNotHttps));
            }
            Some(href)
        };
        let seconds = match (answer.expires_in, answer.expires_at) {
            (Some(seconds), _) if seconds != 0 => Some(seconds),
            (_, Some(moment)) => {
                let moment =
                    chrono::DateTime::parse_from_rfc3339(&moment).map_err(|_| invalid())?;
                Some(moment.signed_duration_since(chrono::Utc::now()).num_seconds())
            }
            _ => None,
        };
        let expires = seconds
            .and_then(|seconds| u64::try_from(seconds).ok())
            .filter(|seconds| *seconds > 0)
            .map(|seconds| Instant::now() + Duration::from_secs(seconds).min(LONGEST_ACCESS));
        let headers = checked_headers(answer.header).ok_or_else(invalid)?;
        Ok(Self { href, headers, expires })
    }

    pub fn is_expired(&self) -> bool {
        self.expires.is_some_and(|expires| Instant::now() + EXPIRY_MARGIN >= expires)
    }
}

pub enum Authorization {
    Anonymous,
    Account(GitCredential),
    Ssh(SshAccess),
}

impl Authorization {
    fn server<'a>(&'a self, server: &'a LfsServer) -> Result<&'a Url> {
        let named = match self {
            Self::Ssh(access) => access.href.as_ref(),
            Self::Anonymous | Self::Account(_) => None,
        };
        named
            .or_else(|| server.address().map(git_engine::LfsAddress::url))
            .ok_or(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::EndpointInvalid })
    }

    fn headers(&self) -> Result<Headers> {
        match self {
            Self::Anonymous => Ok(Headers::new()),
            Self::Ssh(access) => Ok(access.headers.clone()),
            Self::Account(credential) => {
                let header = credential.basic_authorization()?;
                let mut value = HeaderValue::from_bytes(header.as_ascii()).map_err(|_| {
                    Error::LfsDownload { host: None, reason: LfsDownloadRefusal::SignInRefused }
                })?;
                value.set_sensitive(true);
                Ok(vec![(AUTHORIZATION, value)])
            }
        }
    }
}

pub enum PlannedDownload {
    Basic(DownloadAction),
    Agent(TransferAgent, BatchResponseAction),
}

pub type PlannedDownloads = Vec<(LfsObject, Result<PlannedDownload>)>;

struct Call {
    method: Method,
    url: Url,
    headers: Headers,
    body: Option<Payload>,
    timeout: Duration,
}

enum Payload {
    Bytes(Vec<u8>),
    File(UploadContent),
}

#[derive(Clone)]
pub struct UploadContent {
    file: Arc<File>,
    size: u64,
    sent: Arc<AtomicU64>,
    counted: Arc<AtomicU64>,
}

impl UploadContent {
    pub fn new(file: File, size: u64, sent: Arc<AtomicU64>) -> Self {
        Self { file: Arc::new(file), size, sent, counted: Arc::default() }
    }

    pub fn forget(&self) {
        self.sent.fetch_sub(self.counted.swap(0, Ordering::Relaxed), Ordering::Relaxed);
    }

    async fn watched<T>(&self, host: &str, work: impl Future<Output = T>) -> Result<T> {
        let mut work = std::pin::pin!(work);
        let (mut seen, mut since) = (0, Instant::now());
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Ok(done),
                () = tokio::time::sleep(IDLE_CHECK_INTERVAL) => {}
            }
            let counted = self.counted.load(Ordering::Relaxed);
            if counted != seen {
                (seen, since) = (counted, Instant::now());
                continue;
            }
            let limit =
                if counted == self.size { MINIMUM_THROUGHPUT_GRACE } else { OBJECT_IDLE_TIMEOUT };
            if since.elapsed() >= limit {
                return Err(refusal(host, LfsDownloadRefusal::TimedOut));
            }
        }
    }

    fn body(&self) -> reqwest::Body {
        self.forget();
        let (file, size) = (Arc::clone(&self.file), self.size);
        let (sent, counted) = (Arc::clone(&self.sent), Arc::clone(&self.counted));
        let parts = stream::try_unfold(0_u64, move |offset| {
            let part = read_part(&file, offset, size);
            if let Ok(Some((part, _))) = &part {
                let length = part.len() as u64;
                sent.fetch_add(length, Ordering::Relaxed);
                counted.fetch_add(length, Ordering::Relaxed);
            }
            std::future::ready(part)
        });
        reqwest::Body::wrap_stream(parts)
    }
}

fn read_part(file: &File, offset: u64, size: u64) -> std::io::Result<Option<(Vec<u8>, u64)>> {
    let wanted = (size - offset).min(UPLOAD_PART_BYTES);
    if wanted == 0 {
        return Ok(None);
    }
    let mut part = vec![0; wanted as usize];
    file.read_exact_at(&mut part, offset)?;
    Ok(Some((part, offset + wanted)))
}

#[derive(Clone, Copy)]
enum Direction {
    Download,
    Upload,
}

struct Batched<'o> {
    objects: &'o [LfsObject],
    url: Url,
    response: BatchResponseBody,
    answers: HashMap<String, BatchResponseObject>,
    signed: Headers,
    headers: Headers,
}

impl Batched<'_> {
    fn own<'a>(
        &self,
        server: &'a LfsServer,
        agent: Option<&'a TransferAgent>,
        authorization: &Authorization,
    ) -> Result<Own<'a>> {
        Ok(Own {
            server,
            agent,
            signed: self.signed.clone(),
            is_account: matches!(authorization, Authorization::Account(_)),
            headers: self.headers.clone(),
        })
    }
}

pub struct PlannedUpload {
    pub upload: DownloadAction,
    pub verify: Option<DownloadAction>,
}

pub type PlannedUploads = Vec<(LfsObject, Result<Option<PlannedUpload>>)>;

async fn answer_of(server: &Url, mut response: Response) -> Result<Vec<u8>> {
    let host = host_of(server);
    let mut answer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| unreachable(host, &error))? {
        if answer.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(invalid(server));
        }
        answer.extend_from_slice(&chunk);
    }
    Ok(answer)
}

#[derive(serde::Serialize)]
struct LockRef<'a> {
    name: &'a str,
}

#[derive(serde::Serialize)]
struct LockQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
    limit: u32,
    #[serde(rename = "ref")]
    git_ref: LockRef<'a>,
}

#[derive(serde::Deserialize)]
pub struct LockPage {
    #[serde(default)]
    pub theirs: Vec<HeldLock>,
    #[serde(default)]
    pub next_cursor: String,
}

#[derive(serde::Deserialize)]
pub struct HeldLock {
    pub path: String,
    #[serde(default)]
    pub owner: Option<LockOwner>,
}

#[derive(serde::Deserialize)]
pub struct LockOwner {
    #[serde(default)]
    pub name: String,
}

fn invalid(server: &Url) -> Error {
    refusal(host_of(server), LfsDownloadRefusal::AnswerInvalid)
}

fn with_media_type(mut headers: Headers) -> Headers {
    for name in [CONTENT_TYPE, ACCEPT] {
        headers.retain(|(known, _)| *known != name);
        headers.push((name, HeaderValue::from_static(LFS_MEDIA_TYPE)));
    }
    headers
}

fn accepted(response: &Response) -> Result<()> {
    match status_refusal(response.status()) {
        Some(reason) => Err(refusal(host_of(response.url()), reason)),
        None => Ok(()),
    }
}

pub struct LfsConnection {
    server: Arc<LfsServer>,
    addresses: AddressPolicy,
    clients: Mutex<HashMap<ClientKey, Client>>,
}

impl LfsConnection {
    pub fn new(server: Arc<LfsServer>) -> Self {
        let addresses = AddressPolicy::new(Arc::clone(&server));
        Self { server, addresses, clients: Mutex::default() }
    }

    pub async fn plan(
        &self,
        authorization: &Authorization,
        objects: &[LfsObject],
    ) -> Result<PlannedDownloads> {
        let agents = self.server.agents();
        let parts = self.batched(authorization, objects, Direction::Download).await?;
        let mut planned = Vec::with_capacity(objects.len());
        for mut part in parts {
            let name = part.response.transfer.as_deref();
            let agent = agents.iter().find(|agent| name == Some(agent.name()));
            let own = part.own(&self.server, agent, authorization)?;
            planned.extend(part.objects.iter().map(|object| {
                let answer = part.answers.remove(object.oid()).ok_or_else(|| invalid(&part.url));
                let answered =
                    answer.and_then(|answer| planned_download(&own, &part.url, object, answer));
                (object.clone(), answered)
            }));
        }
        Ok(planned)
    }

    pub async fn plan_uploads(
        &self,
        authorization: &Authorization,
        objects: &[LfsObject],
    ) -> Result<PlannedUploads> {
        let parts = self.batched(authorization, objects, Direction::Upload).await?;
        let mut planned = Vec::with_capacity(objects.len());
        for mut part in parts {
            if !part.response.is_basic_sha256() {
                return Err(invalid(&part.url));
            }
            let own = part.own(&self.server, None, authorization)?;
            planned.extend(part.objects.iter().map(|object| {
                let answer = part.answers.remove(object.oid()).ok_or_else(|| invalid(&part.url));
                let answered =
                    answer.and_then(|answer| planned_upload(&own, &part.url, object, answer));
                (object.clone(), answered)
            }));
        }
        Ok(planned)
    }

    pub async fn verify_locks(
        &self,
        authorization: &Authorization,
        ref_name: &str,
        cursor: Option<&str>,
    ) -> Result<Option<LockPage>> {
        let server = authorization.server(&self.server)?;
        let host = host_of(server);
        let mut url = server.clone();
        let path = format!("{}{LOCKS_PATH_SUFFIX}", url.path().trim_end_matches('/'));
        url.set_path(&path);
        let body = LockQuery { cursor, limit: LOCKS_PER_PAGE, git_ref: LockRef { name: ref_name } };
        let body = serde_json::to_vec(&body).map_err(|_| invalid(server))?;
        let call = Call {
            method: Method::POST,
            url,
            headers: with_media_type(self.signed(server, authorization)?),
            body: Some(Payload::Bytes(body)),
            timeout: RESPONSE_HEADER_TIMEOUT,
        };
        let response = self.send(LfsHop::Server, call).await?;
        if [StatusCode::NOT_FOUND, StatusCode::NOT_IMPLEMENTED].contains(&response.status()) {
            return Ok(None);
        }
        if let Some(reason) = status_refusal(response.status()) {
            return Err(refusal(host, reason));
        }
        let answer = answer_of(server, response).await?;
        serde_json::from_slice(&answer).map(Some).map_err(|_| invalid(server))
    }

    async fn batched<'o>(
        &self,
        authorization: &Authorization,
        objects: &'o [LfsObject],
        direction: Direction,
    ) -> Result<Vec<Batched<'o>>> {
        let mut waiting = vec![objects];
        let mut answered = Vec::new();
        while let Some(part) = waiting.pop() {
            match self.request(authorization, part, direction).await? {
                Some(batched) => answered.push(batched),
                None => {
                    let (first, second) = part.split_at(part.len() / 2);
                    waiting.extend([second, first]);
                }
            }
        }
        Ok(answered)
    }

    async fn request<'o>(
        &self,
        authorization: &Authorization,
        objects: &'o [LfsObject],
        direction: Direction,
    ) -> Result<Option<Batched<'o>>> {
        let server = authorization.server(&self.server)?;
        let host = host_of(server);
        let agents = self.server.agents().iter().map(TransferAgent::name);
        let body = match direction {
            Direction::Download => BatchRequestBody::download(objects, agents),
            Direction::Upload => BatchRequestBody::upload(objects),
        };
        let body = serde_json::to_vec(&body).map_err(|_| invalid(server))?;
        let signed = self.signed(server, authorization)?;
        let call = Call {
            method: Method::POST,
            url: batch_url(server),
            headers: with_media_type(signed.clone()),
            body: Some(Payload::Bytes(body)),
            timeout: RESPONSE_HEADER_TIMEOUT,
        };
        let response = self.send(LfsHop::Server, call).await?;
        if response.status() == StatusCode::PAYLOAD_TOO_LARGE && objects.len() > 1 {
            return Ok(None);
        }
        if response.status() == StatusCode::UNAUTHORIZED && !offers_known_sign_in(&response) {
            return Err(refusal(host, LfsDownloadRefusal::SignInUnsupported));
        }
        if let Some(reason) = status_refusal(response.status()) {
            return Err(refusal(host, reason));
        }
        let answer = answer_of(server, response).await?;
        let mut answer: BatchResponseBody =
            serde_json::from_slice(&answer).map_err(|_| invalid(server))?;
        if !answer.is_sha256() {
            return Err(invalid(server));
        }
        let answers = std::mem::take(&mut answer.objects)
            .into_iter()
            .map(|answer| (answer.oid.clone(), answer))
            .collect();
        let settings = self.server.http_settings(server, LfsHop::Server)?;
        Ok(Some(Batched {
            objects,
            url: server.clone(),
            response: answer,
            answers,
            signed,
            headers: user_headers(server, &settings)?,
        }))
    }

    fn signed(&self, server: &Url, authorization: &Authorization) -> Result<Headers> {
        if self.server.may_sign_in() && !self.server.is_permitted_storage(server) {
            authorization.headers()
        } else {
            Ok(Headers::new())
        }
    }

    pub async fn upload(
        &self,
        action: &DownloadAction,
        object: &LfsObject,
        content: &UploadContent,
    ) -> Result<()> {
        let mut headers = action.headers.clone();
        if headers.iter().all(|(name, _)| *name != CONTENT_TYPE) {
            headers.push((CONTENT_TYPE, HeaderValue::from_static(OCTET_STREAM)));
        }
        headers.push((CONTENT_LENGTH, HeaderValue::from(object.size())));
        let call = Call {
            method: Method::PUT,
            url: action.href.clone(),
            headers,
            body: Some(Payload::File(content.clone())),
            timeout: download_timeout(object.size()),
        };
        accepted(&self.send(LfsHop::Storage, call).await?)
    }

    pub async fn verify(&self, action: &DownloadAction, object: &LfsObject) -> Result<()> {
        let body = serde_json::json!({ "oid": object.oid(), "size": object.size() });
        let call = Call {
            method: Method::POST,
            url: action.href.clone(),
            headers: with_media_type(action.headers.clone()),
            body: Some(Payload::Bytes(body.to_string().into_bytes())),
            timeout: RESPONSE_HEADER_TIMEOUT,
        };
        accepted(&self.send(LfsHop::Storage, call).await?)
    }

    pub async fn download(
        &self,
        action: &DownloadAction,
        object: &LfsObject,
        progress: &dyn LfsProgress,
    ) -> Result<Vec<u8>> {
        let call = Call {
            method: Method::GET,
            url: action.href.clone(),
            headers: action.headers.clone(),
            body: None,
            timeout: download_timeout(object.size()),
        };
        let response = self.send(LfsHop::Storage, call).await?;
        let host = host_of(response.url()).to_owned();
        receive_body(response, &host, object, progress).await
    }

    async fn send(&self, role: LfsHop, call: Call) -> Result<Response> {
        let Call { method, mut url, mut headers, body, timeout } = call;
        let mut hop = role;
        let mut redirects = 0;
        loop {
            let settings = self.server.http_settings(&url, hop)?;
            let client = self.client(&url, hop, &settings.connection).await?;
            let mut request = client.request(method.clone(), url.clone()).timeout(timeout);
            for (name, value) in user_headers(&url, &settings)? {
                if headers.iter().all(|(known, _)| *known != name) {
                    request = request.header(name, value);
                }
            }
            for (name, value) in &headers {
                request = request.header(name, value);
            }
            let content = match &body {
                Some(Payload::Bytes(bytes)) => {
                    request = request.body(bytes.clone());
                    None
                }
                Some(Payload::File(content)) => {
                    request = request.body(content.body());
                    Some(content)
                }
                None => None,
            };
            let host = host_of(&url);
            let answered = match content {
                Some(content) => content.watched(host, request.send()).await?,
                None => tokio::time::timeout(RESPONSE_HEADER_TIMEOUT, request.send())
                    .await
                    .map_err(|_| refusal(host, LfsDownloadRefusal::TimedOut))?,
            };
            let response = answered.map_err(|error| unreachable(host, &error))?;
            let next = redirect(role, &url, &response).filter(|_| redirects < MAX_REDIRECTS);
            let Some(next) = next else { return Ok(response) };
            if next.origin() != url.origin() {
                hop = LfsHop::Redirected;
                headers.retain(|(name, _)| [CONTENT_TYPE, CONTENT_LENGTH, ACCEPT].contains(name));
            }
            url = next;
            redirects += 1;
        }
    }

    async fn client(
        &self,
        url: &Url,
        hop: LfsHop,
        settings: &ConnectionSettings,
    ) -> Result<Client> {
        let poisoned = || Error::Ipc { detail: CLIENTS_POISONED.to_owned() };
        let key = (url.origin().ascii_serialization(), hop, settings.clone());
        let known = self.clients.lock().map_err(|_| poisoned())?.get(&key).cloned();
        if let Some(client) = known {
            return Ok(client);
        }
        let addresses = self.addresses.checked(url, hop).await?;
        let client = build_client(url, settings, &addresses)?;
        self.clients.lock().map_err(|_| poisoned())?.insert(key, client.clone());
        Ok(client)
    }
}

fn build_client(
    url: &Url,
    settings: &ConnectionSettings,
    addresses: &[SocketAddr],
) -> Result<Client> {
    let host = host_of(url);
    let mut builder = Client::builder()
        .https_only(url.scheme() == HTTPS)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .resolve_to_addrs(host, addresses)
        .tls_danger_accept_invalid_certs(settings.accepts_any_certificate)
        .tls_danger_accept_invalid_hostnames(settings.accepts_any_certificate)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(CONNECT_TIMEOUT);
    builder = match &settings.proxy {
        Some(proxy) if proxy.is_empty() => builder.no_proxy(),
        Some(proxy) => builder.proxy(
            Proxy::all(proxy.as_str())
                .map_err(|_| refusal(host, LfsDownloadRefusal::Unreachable))?
                .no_proxy(NoProxy::from_env()),
        ),
        None => builder,
    };
    if let Some(directory) = &settings.certificate_directory {
        builder = builder.tls_certs_merge(certificates_in(directory)?);
    }
    if let Some(file) = &settings.certificate_file {
        builder = builder.tls_certs_only(certificates(file)?);
    }
    if let Some(certificate) = &settings.client_certificate {
        builder = builder.identity(identity(certificate)?);
    }
    builder.build().map_err(|_| refusal(host, LfsDownloadRefusal::Unreachable))
}

fn offers_known_sign_in(response: &Response) -> bool {
    let mut offered = [LFS_AUTHENTICATE, WWW_AUTHENTICATE.as_str()]
        .into_iter()
        .flat_map(|name| response.headers().get_all(name))
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(CHALLENGE_SEPARATOR))
        .filter_map(|challenge| challenge.split_whitespace().next())
        .peekable();
    offered.peek().is_none()
        || offered.any(|kind| {
            !UNSUPPORTED_SIGN_INS.iter().any(|unsupported| kind.eq_ignore_ascii_case(unsupported))
        })
}

fn redirect(role: LfsHop, previous: &Url, response: &Response) -> Option<Url> {
    if !REDIRECTS.contains(&response.status()) {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    let next = checked_href(previous.join(location).ok()?.as_str())?;
    let is_downgrade = previous.scheme() == HTTPS && next.scheme() != HTTPS;
    let stays = previous.origin() == next.origin()
        || (previous.host_str() == next.host_str() && previous.scheme() == HTTP);
    (!is_downgrade && (role == LfsHop::Storage || stays)).then_some(next)
}

fn user_headers(url: &Url, settings: &HttpSettings) -> Result<Headers> {
    let mut headers = Headers::new();
    for (name, value) in &settings.headers {
        if is_transport_header(name) {
            continue;
        }
        let invalid = || refusal(host_of(url), LfsDownloadRefusal::StorageHeadersRefused);
        let name = HeaderName::try_from(name.as_str()).map_err(|_| invalid())?;
        let mut value = HeaderValue::from_str(value).map_err(|_| invalid())?;
        value.set_sensitive(true);
        headers.push((name, value));
    }
    if let Some(file) = &settings.cookie_file
        && file.exists()
    {
        let content = bounded(file)?;
        let cookies = cookies_for(url, &String::from_utf8_lossy(&content));
        if !cookies.is_empty() {
            let mut value =
                HeaderValue::from_str(&cookies).map_err(|error| unreadable(file, &error))?;
            value.set_sensitive(true);
            headers.push((COOKIE, value));
        }
    }
    Ok(headers)
}

fn cookies_for(url: &Url, content: &str) -> String {
    let now = chrono::Utc::now().timestamp();
    let cookies: Vec<_> = content
        .lines()
        .filter_map(|line| match line.strip_prefix(HTTP_ONLY_COOKIE) {
            Some(cookie) => Some(cookie),
            None => (!line.starts_with(COMMENT)).then_some(line),
        })
        .filter_map(|line| {
            let fields: Vec<_> = line.splitn(7, COOKIE_FIELD_SEPARATOR).collect();
            let [domain, subdomains, path, secure, expires, name, value] = fields[..] else {
                return None;
            };
            let expires: i64 = expires.parse().ok()?;
            let applies = cookie_host_matches(host_of(url), domain, subdomains == COOKIE_FLAG)
                && cookie_path_matches(url.path(), path)
                && (secure != COOKIE_FLAG || url.scheme() == HTTPS)
                && (expires == SESSION_COOKIE || expires > now);
            applies.then(|| format!("{name}={value}"))
        })
        .collect();
    cookies.join(COOKIE_SEPARATOR)
}

fn cookie_host_matches(host: &str, domain: &str, includes_subdomains: bool) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    host == domain
        || (includes_subdomains
            && !domain.is_empty()
            && host.parse::<std::net::IpAddr>().is_err()
            && host.strip_suffix(&domain).is_some_and(|rest| rest.ends_with('.')))
}

fn cookie_path_matches(path: &str, cookie: &str) -> bool {
    path.strip_prefix(cookie)
        .is_some_and(|rest| rest.is_empty() || cookie.ends_with('/') || rest.starts_with('/'))
}

fn identity(certificate: &ClientCertificate) -> Result<Identity> {
    let is_locked = Cell::new(false);
    let without_passphrase = |_: &mut [u8]| {
        is_locked.set(true);
        Ok(0)
    };
    let key = PKey::private_key_from_pem_callback(&bounded(&certificate.key)?, without_passphrase)
        .and_then(|key| key.private_key_to_pem_pkcs8())
        .map_err(|error| {
            let reason: &dyn std::fmt::Display =
                if is_locked.get() { &KEY_HAS_PASSPHRASE } else { &error };
            unreadable(&certificate.key, reason)
        })?;
    Identity::from_pkcs8_pem(&bounded(&certificate.certificate)?, &key)
        .map_err(|error| unreadable(&certificate.certificate, &error))
}

fn unreachable(host: &str, error: &reqwest::Error) -> Error {
    let reason = if error.is_timeout() {
        LfsDownloadRefusal::TimedOut
    } else {
        LfsDownloadRefusal::Unreachable
    };
    refusal(host, reason)
}

fn host_of(url: &Url) -> &str {
    match url.host_str() {
        Some(host) => host,
        None => url.as_str(),
    }
}

fn certificates_in(directory: &Path) -> Result<Vec<Certificate>> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(directory).map_err(|error| unreadable(directory, &error))?;
    for entry in entries.take(MAX_CERTIFICATE_FILES) {
        let path = entry.map_err(|error| unreadable(directory, &error))?.path();
        if path.is_file() {
            found.extend(certificates(&path)?);
        }
    }
    Ok(found)
}

fn certificates(file: &Path) -> Result<Vec<Certificate>> {
    Certificate::from_pem_bundle(&bounded(file)?).map_err(|error| unreadable(file, &error))
}

fn bounded(file: &Path) -> Result<Vec<u8>> {
    let mut content = Vec::new();
    std::fs::File::open(file)
        .and_then(|opened| opened.take(MAX_FILE_BYTES).read_to_end(&mut content))
        .map_err(|error| unreadable(file, &error))?;
    Ok(content)
}

fn unreadable(path: &Path, error: &dyn std::fmt::Display) -> Error {
    Error::Repo {
        operation: "lfs_certificates",
        path: Some(path.to_path_buf()),
        detail: format!("{}: {error}", path.display()),
    }
}

fn checked_href(href: &str) -> Option<Url> {
    if href.len() > MAX_HREF_BYTES {
        return None;
    }
    let href = Url::parse(href).ok()?;
    let is_usable = matches!(href.scheme(), HTTP | HTTPS)
        && href.username().is_empty()
        && href.password().is_none()
        && href.host_str().is_some();
    is_usable.then_some(href)
}

fn is_transport_header(name: &str) -> bool {
    TRANSPORT_HEADERS.iter().any(|header| name.eq_ignore_ascii_case(header))
}

fn checked_headers(named: BTreeMap<String, String>) -> Option<Headers> {
    if named.len() > MAX_ANSWER_HEADERS {
        return None;
    }
    let mut headers = Headers::with_capacity(named.len());
    for (name, value) in named {
        if is_transport_header(&name) {
            continue;
        }
        if name.len() > MAX_STORAGE_HEADER_NAME_BYTES
            || value.len() > MAX_STORAGE_HEADER_VALUE_BYTES
        {
            return None;
        }
        let name = HeaderName::try_from(name).ok()?;
        let mut value = HeaderValue::from_str(&value).ok()?;
        value.set_sensitive(true);
        headers.push((name, value));
    }
    Some(headers)
}

struct Own<'a> {
    server: &'a LfsServer,
    agent: Option<&'a TransferAgent>,
    signed: Headers,
    is_account: bool,
    headers: Headers,
}

fn checked_answer(server: &Url, object: &LfsObject, answer: &BatchResponseObject) -> Result<()> {
    if let Some(error) = &answer.error {
        return Err(refusal(host_of(server), error.refusal()));
    }
    if answer.size.is_some_and(|size| size != object.size()) {
        return Err(invalid(server));
    }
    Ok(())
}

fn planned_download(
    own: &Own<'_>,
    server: &Url,
    object: &LfsObject,
    mut answer: BatchResponseObject,
) -> Result<PlannedDownload> {
    checked_answer(server, object, &answer)?;
    let action = answer
        .actions
        .take()
        .and_then(|actions| actions.download)
        .ok_or_else(|| refusal(host_of(server), LfsDownloadRefusal::NotOnServer))?;
    if let Some(agent) = own.agent {
        return Ok(PlannedDownload::Agent(agent.clone(), action));
    }
    checked_action(own, server, answer.authenticated, action).map(PlannedDownload::Basic)
}

fn planned_upload(
    own: &Own<'_>,
    server: &Url,
    object: &LfsObject,
    mut answer: BatchResponseObject,
) -> Result<Option<PlannedUpload>> {
    if answer.error.is_some() {
        return Err(refusal(host_of(server), LfsDownloadRefusal::StorageRefused));
    }
    checked_answer(server, object, &answer)?;
    let Some(actions) = answer.actions.take() else { return Ok(None) };
    let Some(upload) = actions.upload else { return Ok(None) };
    let checked = |action| checked_action(own, server, answer.authenticated, action);
    Ok(Some(PlannedUpload {
        upload: checked(upload)?,
        verify: actions.verify.map(checked).transpose()?,
    }))
}

fn checked_action(
    own: &Own<'_>,
    server: &Url,
    authenticated: Option<bool>,
    action: BatchResponseAction,
) -> Result<DownloadAction> {
    let host = host_of(server);
    let href = checked_href(&action.href).ok_or_else(|| invalid(server))?;
    if href.scheme() == HTTP && server.scheme() != HTTP {
        return Err(refusal(host_of(&href), LfsDownloadRefusal::StorageAddressRefused));
    }
    let mut headers = checked_headers(action.header)
        .ok_or_else(|| refusal(host, LfsDownloadRefusal::StorageHeadersRefused))?;
    let is_unsigned = !own.server.may_sign_in() || own.server.is_permitted_storage(&href);
    if is_unsigned && headers.iter().any(|(name, _)| *name == AUTHORIZATION) {
        return Err(refusal(host_of(&href), LfsDownloadRefusal::StorageHeadersRefused));
    }
    if href.origin() != server.origin() {
        let is_ours = |header: &(HeaderName, HeaderValue)| {
            own.headers.contains(header) || (own.is_account && own.signed.contains(header))
        };
        if headers.iter().any(is_ours) {
            return Err(refusal(host_of(&href), LfsDownloadRefusal::StorageHeadersRefused));
        }
    } else if authenticated != Some(true) && headers.iter().all(|(name, _)| *name != AUTHORIZATION)
    {
        headers.extend(own.signed.iter().filter(|(name, _)| *name == AUTHORIZATION).cloned());
    }
    Ok(DownloadAction { href, headers })
}

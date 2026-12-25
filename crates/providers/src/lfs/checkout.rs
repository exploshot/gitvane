use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use git_engine::{GitCredential, LfsObject, LfsServer};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Certificate, Client, NoProxy, Proxy, StatusCode, Url};
use shared_errors::{Error, LfsDownloadRefusal, Result};

use super::{
    BatchRequestBody, BatchResponseBody, BatchResponseObject, CONNECT_TIMEOUT, DownloadAction,
    LFS_MEDIA_TYPE, LfsProgress, MAX_HREF_BYTES, MAX_STORAGE_HEADER_NAME_BYTES,
    MAX_STORAGE_HEADER_VALUE_BYTES, RESPONSE_HEADER_TIMEOUT, batch_url, download_timeout, receive,
    refusal, status_refusal,
};

const HTTP: &str = "http";
const HTTPS: &str = "https";
const MAX_ANSWER_BYTES: usize = 4 * 1024 * 1024;
const MAX_ANSWER_HEADERS: usize = 64;
const MAX_REDIRECTS: usize = 5;
const MAX_CERTIFICATE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CERTIFICATE_FILES: usize = 512;
const EXPIRY_MARGIN: Duration = Duration::from_secs(5);
const LONGEST_ACCESS: Duration = Duration::from_secs(24 * 60 * 60);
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

type Headers = Vec<(HeaderName, HeaderValue)>;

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

pub type PlannedDownloads = Vec<(LfsObject, Result<DownloadAction>)>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Server,
    Storage,
}

pub struct LfsConnection {
    server: Arc<LfsServer>,
    clients: Mutex<HashMap<(Role, String), Client>>,
}

impl LfsConnection {
    pub fn new(server: Arc<LfsServer>) -> Self {
        Self { server, clients: Mutex::default() }
    }

    pub async fn plan(
        &self,
        authorization: &Authorization,
        objects: &[LfsObject],
    ) -> Result<PlannedDownloads> {
        let mut waiting = vec![objects];
        let mut planned = Vec::with_capacity(objects.len());
        while let Some(part) = waiting.pop() {
            match self.request(authorization, part).await? {
                Some(answers) => planned.extend(answers),
                None => {
                    let (first, second) = part.split_at(part.len() / 2);
                    waiting.extend([second, first]);
                }
            }
        }
        Ok(planned)
    }

    async fn request(
        &self,
        authorization: &Authorization,
        objects: &[LfsObject],
    ) -> Result<Option<PlannedDownloads>> {
        let server = authorization.server(&self.server)?;
        let host = host_of(server);
        let invalid = || refusal(host, LfsDownloadRefusal::AnswerInvalid);
        let body =
            serde_json::to_vec(&BatchRequestBody::download(objects)).map_err(|_| invalid())?;
        let mut request = self.client(Role::Server, server)?.post(batch_url(server)).body(body);
        for (name, value) in authorization.headers()? {
            request = request.header(name, value);
        }
        let request = request
            .header(CONTENT_TYPE, LFS_MEDIA_TYPE)
            .header(ACCEPT, LFS_MEDIA_TYPE)
            .timeout(RESPONSE_HEADER_TIMEOUT);
        let mut response = request.send().await.map_err(|error| unreachable(host, &error))?;
        if response.status() == StatusCode::PAYLOAD_TOO_LARGE && objects.len() > 1 {
            return Ok(None);
        }
        if let Some(reason) = status_refusal(response.status()) {
            return Err(refusal(host, reason));
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| unreachable(host, &error))? {
            if answer.len() + chunk.len() > MAX_ANSWER_BYTES {
                return Err(invalid());
            }
            answer.extend_from_slice(&chunk);
        }
        let answer: BatchResponseBody = serde_json::from_slice(&answer).map_err(|_| invalid())?;
        if !answer.is_basic_sha256() {
            return Err(invalid());
        }
        let mut answers: HashMap<_, _> =
            answer.objects.into_iter().map(|answer| (answer.oid.clone(), answer)).collect();
        let planned = objects.iter().map(|object| {
            let planned = answers
                .remove(object.oid())
                .ok_or_else(invalid)
                .and_then(|answer| planned_download(authorization, server, object, answer));
            (object.clone(), planned)
        });
        Ok(Some(planned.collect()))
    }

    pub async fn download(
        &self,
        action: &DownloadAction,
        object: &LfsObject,
        progress: &dyn LfsProgress,
    ) -> Result<Vec<u8>> {
        let mut request = self
            .client(Role::Storage, &action.href)?
            .get(action.href.clone())
            .timeout(download_timeout(object.size()));
        for (name, value) in &action.headers {
            request = request.header(name, value);
        }
        receive(request, host_of(&action.href), object, progress).await
    }

    fn client(&self, role: Role, url: &Url) -> Result<Client> {
        let key = (role, url.origin().ascii_serialization());
        let mut clients =
            self.clients.lock().map_err(|_| Error::Ipc { detail: CLIENTS_POISONED.to_owned() })?;
        if let Some(client) = clients.get(&key) {
            return Ok(client.clone());
        }
        let client = self.build_client(role, url)?;
        clients.insert(key, client.clone());
        Ok(client)
    }

    fn build_client(&self, role: Role, url: &Url) -> Result<Client> {
        let host = host_of(url);
        let settings = match role {
            Role::Server => self.server.server_settings(url),
            Role::Storage => self.server.storage_settings(url),
        }?;
        let mut builder = Client::builder()
            .https_only(url.scheme() == HTTPS)
            .redirect(redirects(role))
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(CONNECT_TIMEOUT);
        builder = match settings.proxy {
            Some(proxy) if proxy.is_empty() => builder.no_proxy(),
            Some(proxy) => builder.proxy(
                Proxy::all(proxy)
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
        builder.build().map_err(|_| refusal(host, LfsDownloadRefusal::Unreachable))
    }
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

fn redirects(role: Role) -> Policy {
    Policy::custom(move |attempt| {
        let is_allowed = attempt.previous().last().is_some_and(|previous| {
            let next = attempt.url();
            let is_downgrade = previous.scheme() == HTTPS && next.scheme() != HTTPS;
            let stays = previous.origin() == next.origin()
                || (previous.host_str() == next.host_str() && previous.scheme() == HTTP);
            !is_downgrade && (role == Role::Storage || stays)
        });
        if is_allowed && attempt.previous().len() <= MAX_REDIRECTS {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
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
    use std::io::Read;

    let mut content = Vec::new();
    std::fs::File::open(file)
        .and_then(|opened| opened.take(MAX_CERTIFICATE_BYTES).read_to_end(&mut content))
        .map_err(|error| unreadable(file, &error))?;
    Certificate::from_pem_bundle(&content).map_err(|error| unreadable(file, &error))
}

fn unreadable(path: &Path, error: &dyn std::fmt::Display) -> Error {
    Error::Repo {
        operation: "lfs_certificates",
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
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

fn checked_headers(named: BTreeMap<String, String>) -> Option<Headers> {
    if named.len() > MAX_ANSWER_HEADERS {
        return None;
    }
    let mut headers = Headers::with_capacity(named.len());
    for (name, value) in named {
        if TRANSPORT_HEADERS.iter().any(|header| name.eq_ignore_ascii_case(header)) {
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

fn planned_download(
    authorization: &Authorization,
    server: &Url,
    object: &LfsObject,
    answer: BatchResponseObject,
) -> Result<DownloadAction> {
    let host = host_of(server);
    let invalid = || refusal(host, LfsDownloadRefusal::AnswerInvalid);
    if let Some(error) = answer.error {
        return Err(refusal(host, error.refusal()));
    }
    if answer.size.is_some_and(|size| size != object.size()) {
        return Err(invalid());
    }
    let action = answer
        .actions
        .and_then(|actions| actions.download)
        .ok_or_else(|| refusal(host, LfsDownloadRefusal::NotOnServer))?;
    let href = checked_href(&action.href).ok_or_else(invalid)?;
    if href.scheme() == HTTP && server.scheme() != HTTP {
        return Err(refusal(host_of(&href), LfsDownloadRefusal::StorageAddressRefused));
    }
    let mut headers = checked_headers(action.header)
        .ok_or_else(|| refusal(host, LfsDownloadRefusal::StorageHeadersRefused))?;
    let named = headers.iter().find(|(name, _)| *name == AUTHORIZATION).map(|(_, value)| value);
    let ours = authorization.headers()?.into_iter().find(|(name, _)| *name == AUTHORIZATION);
    if href.origin() != server.origin() {
        if matches!(authorization, Authorization::Account(_))
            && named.is_some()
            && named == ours.as_ref().map(|(_, value)| value)
        {
            return Err(refusal(host_of(&href), LfsDownloadRefusal::StorageHeadersRefused));
        }
    } else if named.is_none() && answer.authenticated != Some(true) {
        headers.extend(ours);
    }
    Ok(DownloadAction { href, headers })
}

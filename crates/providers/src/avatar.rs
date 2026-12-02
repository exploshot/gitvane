use crate::image_download::{DownloadError, MAX_URL_BYTES, download_image};
use image::{ExtendedColorType, ImageEncoder, ImageFormat, ImageReader, codecs::png::PngEncoder};
use reqwest::{Client, Url, redirect::Policy};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;
use std::io::Cursor;
use std::time::Duration;
use tokio::sync::Semaphore;

const AVATAR_PROVIDER: &str = "avatar";
const GITHUB_INSTANCE_HOST: &str = "github.com";
const GITHUB_AVATAR_HOST: &str = "avatars.githubusercontent.com";
const GHES_AVATAR_HOST_PREFIX: &str = "avatars.";
const GITLAB_GRAVATAR_HOSTS: [&str; 3] =
    ["secure.gravatar.com", "www.gravatar.com", "gravatar.com"];
const SIZE_PARAM: &str = "s";
const HTTPS_SCHEME: &str = "https";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_IMAGE_BYTES: usize = 512 * 1024;
const MAX_DIMENSION: u32 = 1024;
const MAX_CONCURRENT_FETCHES: usize = 6;

#[derive(Debug, PartialEq, Eq)]
pub struct AvatarImage {
    pub png_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AvatarUnavailable {
    ConnectionUnavailable,
    ConnectionUrlInvalid,
    UrlInvalid,
    HostNotPermitted,
    RedirectRefused,
    Refused,
    InvalidImage,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AvatarFetch {
    Image(AvatarImage),
    Unavailable(AvatarUnavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AvatarHosts {
    connection_host: String,
    github_avatar_host: Option<String>,
    avatar_hosts: Vec<String>,
}

impl AvatarHosts {
    fn of(kind: ProviderKind, connection_host: String) -> Self {
        let github_avatar_host = match kind {
            ProviderKind::GitHub if connection_host == GITHUB_INSTANCE_HOST => {
                Some(GITHUB_AVATAR_HOST.to_owned())
            }
            ProviderKind::GitHub => Some(format!("{GHES_AVATAR_HOST_PREFIX}{connection_host}")),
            ProviderKind::GitLab => None,
        };
        let avatar_hosts = match &github_avatar_host {
            Some(host) => vec![host.clone()],
            None => GITLAB_GRAVATAR_HOSTS.iter().map(|host| (*host).to_owned()).collect(),
        };
        Self { connection_host, github_avatar_host, avatar_hosts }
    }

    fn noreply_domain(&self) -> String {
        format!("{NOREPLY_DOMAIN_PREFIX}{}", self.connection_host)
    }

    pub fn connection_host(&self) -> &str {
        &self.connection_host
    }

    fn sizes_by_query(&self, host: &str) -> bool {
        self.avatar_hosts.iter().any(|sized| sized.eq_ignore_ascii_case(host))
    }

    fn permits(&self, host: &str) -> bool {
        self.connection_host.eq_ignore_ascii_case(host)
            || self.avatar_hosts.iter().any(|permitted| permitted.eq_ignore_ascii_case(host))
    }
}

const NOREPLY_DOMAIN_PREFIX: &str = "users.noreply.";
const USER_ID_SEGMENT: &str = "u";
const NOREPLY_ID_SEPARATOR: char = '+';
const LOGIN_SEPARATOR: char = '-';
const LOGIN_MAX_CHARS: usize = 39;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureLookup {
    Url(String),
    NotGithub,
    NotNoreply,
    InvalidLogin,
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= LOGIN_MAX_CHARS
        && !login.starts_with(LOGIN_SEPARATOR)
        && !login.ends_with(LOGIN_SEPARATOR)
        && !login.contains("--")
        && login.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AvatarOrigin {
    Permitted(AvatarHosts),
    Unavailable(AvatarUnavailable),
}

impl AvatarOrigin {
    fn github_hosts(&self) -> Option<(&AvatarHosts, &str)> {
        match self {
            Self::Permitted(hosts) => {
                hosts.github_avatar_host.as_deref().map(|avatar_host| (hosts, avatar_host))
            }
            Self::Unavailable(_) => None,
        }
    }

    pub fn is_github(&self) -> bool {
        self.github_hosts().is_some()
    }

    pub fn github_login_picture(&self, login: &str) -> PictureLookup {
        let Some((_, avatar_host)) = self.github_hosts() else {
            return PictureLookup::NotGithub;
        };
        if !valid_login(login) {
            return PictureLookup::InvalidLogin;
        }
        PictureLookup::Url(format!("{HTTPS_SCHEME}://{avatar_host}/{login}"))
    }

    pub fn github_noreply_picture(&self, email: &str) -> PictureLookup {
        let Some((hosts, avatar_host)) = self.github_hosts() else {
            return PictureLookup::NotGithub;
        };
        let Some((local, domain)) = email.rsplit_once('@') else {
            return PictureLookup::NotNoreply;
        };
        if !domain.eq_ignore_ascii_case(&hosts.noreply_domain()) {
            return PictureLookup::NotNoreply;
        }
        match local.split_once(NOREPLY_ID_SEPARATOR) {
            Some((id, _)) if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) => {
                PictureLookup::Url(format!("{HTTPS_SCHEME}://{avatar_host}/{USER_ID_SEGMENT}/{id}"))
            }
            Some(_) => PictureLookup::InvalidLogin,
            None => self.github_login_picture(local),
        }
    }

    pub fn for_connection(kind: ProviderKind, web_url: &str) -> Self {
        match connection_host(web_url) {
            Ok(host) => Self::Permitted(AvatarHosts::of(kind, host)),
            Err(reason) => Self::Unavailable(reason),
        }
    }
}

pub struct AvatarFetcher {
    client: Client,
    permits: Semaphore,
}

impl AvatarFetcher {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| failure("avatar client unavailable"))?;
        Ok(Self { client, permits: Semaphore::new(MAX_CONCURRENT_FETCHES) })
    }

    pub async fn fetch(
        &self,
        url: &str,
        hosts: &AvatarHosts,
        max_edge: u32,
    ) -> Result<AvatarFetch> {
        let url = match permitted_url(url, hosts) {
            Ok(url) => sized(url, hosts, max_edge),
            Err(reason) => return Ok(AvatarFetch::Unavailable(reason)),
        };
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| failure("avatar request capacity unavailable"))?;
        let response =
            self.client.get(url).send().await.map_err(|_| failure("could not fetch avatar"))?;
        if response.status().is_redirection() {
            return Ok(AvatarFetch::Unavailable(AvatarUnavailable::RedirectRefused));
        }
        let downloaded = match download_image(response, MAX_IMAGE_BYTES, "avatar", failure).await {
            Ok(downloaded) => downloaded,
            Err(DownloadError::Rejected(_)) => {
                return Ok(AvatarFetch::Unavailable(AvatarUnavailable::Refused));
            }
            Err(DownloadError::Transport(error)) => return Err(error),
        };
        let bytes = downloaded.bytes;
        tokio::task::spawn_blocking(move || downscale(&bytes, max_edge))
            .await
            .map_err(|_| failure("avatar decoding worker failed"))?
    }
}

fn sized(mut url: Url, hosts: &AvatarHosts, edge: u32) -> Url {
    let sizes = url.host_str().is_some_and(|host| hosts.sizes_by_query(host));
    if !sizes {
        return url;
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != SIZE_PARAM)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut().clear().extend_pairs(kept).append_pair(SIZE_PARAM, &edge.to_string());
    url
}

fn connection_host(web_url: &str) -> std::result::Result<String, AvatarUnavailable> {
    let url = Url::parse(web_url).map_err(|_| AvatarUnavailable::ConnectionUrlInvalid)?;
    if url.scheme() != HTTPS_SCHEME {
        return Err(AvatarUnavailable::ConnectionUrlInvalid);
    }
    url.host_str().map(str::to_ascii_lowercase).ok_or(AvatarUnavailable::ConnectionUrlInvalid)
}

fn permitted_url(raw: &str, hosts: &AvatarHosts) -> std::result::Result<Url, AvatarUnavailable> {
    if raw.len() > MAX_URL_BYTES {
        return Err(AvatarUnavailable::UrlInvalid);
    }
    let url = Url::parse(raw).map_err(|_| AvatarUnavailable::UrlInvalid)?;
    let host = url.host_str().ok_or(AvatarUnavailable::UrlInvalid)?;
    if url.scheme() != HTTPS_SCHEME
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(AvatarUnavailable::UrlInvalid);
    }
    if !hosts.permits(host) {
        return Err(AvatarUnavailable::HostNotPermitted);
    }
    Ok(url)
}

fn downscale(bytes: &[u8], max_edge: u32) -> Result<AvatarFetch> {
    let Some(format) = sniffed_format(bytes) else {
        return Ok(AvatarFetch::Unavailable(AvatarUnavailable::InvalidImage));
    };
    let Ok((width, height)) =
        ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()
    else {
        return Ok(AvatarFetch::Unavailable(AvatarUnavailable::InvalidImage));
    };
    if !(1..=MAX_DIMENSION).contains(&width) || !(1..=MAX_DIMENSION).contains(&height) {
        return Ok(AvatarFetch::Unavailable(AvatarUnavailable::InvalidImage));
    }
    let Ok(decoded) = ImageReader::with_format(Cursor::new(bytes), format).decode() else {
        return Ok(AvatarFetch::Unavailable(AvatarUnavailable::InvalidImage));
    };
    let fitted = if decoded.width().max(decoded.height()) > max_edge {
        decoded.thumbnail(max_edge, max_edge)
    } else {
        decoded
    };
    let rgba = fitted.to_rgba8();
    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(rgba.as_raw(), rgba.width(), rgba.height(), ExtendedColorType::Rgba8)
        .map_err(|_| failure("avatar encoding failed"))?;
    Ok(AvatarFetch::Image(AvatarImage { png_bytes }))
}

fn sniffed_format(bytes: &[u8]) -> Option<ImageFormat> {
    match image::guess_format(bytes) {
        Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) => Some(format),
        Ok(_) | Err(_) => None,
    }
}

fn failure(detail: &str) -> Error {
    Error::Provider { provider: AVATAR_PROVIDER.to_owned(), detail: detail.to_owned() }
}

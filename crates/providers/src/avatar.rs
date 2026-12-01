use image::{ImageFormat, ImageReader};
use reqwest::{Client, StatusCode, Url, header::CONTENT_TYPE, redirect::Policy};
use shared_errors::{Error, Result};
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::Semaphore;

const AVATAR_PROVIDER: &str = "avatar";
const GITHUB_INSTANCE_HOST: &str = "github.com";
const GITHUB_AVATAR_HOST: &str = "avatars.githubusercontent.com";
const HTTPS_SCHEME: &str = "https";
const PNG_CONTENT_TYPE: &str = "image/png";
const JPEG_CONTENT_TYPE: &str = "image/jpeg";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_URL_BYTES: usize = 2048;
const MAX_IMAGE_BYTES: usize = 512 * 1024;
const MAX_DIMENSION: u32 = 1024;
const MAX_CACHE_ENTRIES: usize = 256;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_CONCURRENT_FETCHES: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarFormat {
    Png,
    Jpeg,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AvatarImage {
    pub format: AvatarFormat,
    pub bytes: Vec<u8>,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Arc<AvatarImage>>,
    order: VecDeque<String>,
    bytes: usize,
}

impl Cache {
    fn insert(&mut self, key: String, image: Arc<AvatarImage>) {
        if self.entries.contains_key(&key) {
            return;
        }
        self.bytes += image.bytes.len();
        self.order.push_back(key.clone());
        self.entries.insert(key, image);
        while self.entries.len() > MAX_CACHE_ENTRIES || self.bytes > MAX_CACHE_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes -= evicted.bytes.len();
            }
        }
    }
}

pub struct AvatarFetcher {
    client: Client,
    permits: Semaphore,
    cache: Mutex<Cache>,
}

impl AvatarFetcher {
    pub fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| failure("avatar client unavailable"))?;
        Ok(Self {
            client,
            permits: Semaphore::new(MAX_CONCURRENT_FETCHES),
            cache: Mutex::new(Cache::default()),
        })
    }

    pub async fn fetch(&self, url: &str, instance_host: &str) -> Result<Arc<AvatarImage>> {
        let url = permitted_url(url, instance_host)?;
        let key = url.as_str().to_owned();
        if let Some(hit) = self.lock()?.entries.get(&key) {
            return Ok(Arc::clone(hit));
        }
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| failure("avatar request capacity unavailable"))?;
        let image = Arc::new(self.download(url).await?);
        self.lock()?.insert(key, Arc::clone(&image));
        Ok(image)
    }

    async fn download(&self, url: Url) -> Result<AvatarImage> {
        let mut response =
            self.client.get(url).send().await.map_err(|_| failure("could not fetch avatar"))?;
        if response.status() != StatusCode::OK {
            return Err(failure("avatar request was refused"));
        }
        let format = declared_format(&response)?;
        if response.content_length().is_some_and(|length| length > MAX_IMAGE_BYTES as u64) {
            return Err(failure("avatar exceeds byte limit"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| failure("avatar body failed"))? {
            if chunk.len() > MAX_IMAGE_BYTES - bytes.len() {
                return Err(failure("avatar exceeds byte limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        validate(&bytes, format)?;
        Ok(AvatarImage { format, bytes })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Cache>> {
        self.cache.lock().map_err(|_| failure("avatar cache unavailable"))
    }
}

pub fn instance_host(web_url: &str) -> Option<String> {
    let url = Url::parse(web_url).ok()?;
    if url.scheme() != HTTPS_SCHEME {
        return None;
    }
    url.host_str().map(str::to_ascii_lowercase)
}

fn permitted_url(raw: &str, instance_host: &str) -> Result<Url> {
    if raw.len() > MAX_URL_BYTES {
        return Err(failure("avatar URL exceeds length limit"));
    }
    let url = Url::parse(raw).map_err(|_| failure("avatar URL invalid"))?;
    let host = url.host_str().ok_or_else(|| failure("avatar URL has no host"))?;
    let permitted = host.eq_ignore_ascii_case(instance_host)
        || (instance_host.eq_ignore_ascii_case(GITHUB_INSTANCE_HOST)
            && host.eq_ignore_ascii_case(GITHUB_AVATAR_HOST));
    if url.scheme() != HTTPS_SCHEME
        || !permitted
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(failure("avatar URL is not permitted"));
    }
    Ok(url)
}

fn declared_format(response: &reqwest::Response) -> Result<AvatarFormat> {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .ok_or_else(|| failure("avatar content type missing"))?
        .to_str()
        .map_err(|_| failure("avatar content type invalid"))?;
    match content_type.split(';').next().map(str::trim) {
        Some(PNG_CONTENT_TYPE) => Ok(AvatarFormat::Png),
        Some(JPEG_CONTENT_TYPE) => Ok(AvatarFormat::Jpeg),
        _ => Err(failure("avatar format is not permitted")),
    }
}

fn validate(bytes: &[u8], declared: AvatarFormat) -> Result<()> {
    let format = match declared {
        AvatarFormat::Png => ImageFormat::Png,
        AvatarFormat::Jpeg => ImageFormat::Jpeg,
    };
    if image::guess_format(bytes).map_err(|_| failure("avatar signature invalid"))? != format {
        return Err(failure("avatar format mismatch"));
    }
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| failure("avatar encoding invalid"))?;
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(failure("avatar dimensions are not permitted"));
    }
    Ok(())
}

fn failure(detail: &str) -> Error {
    Error::Provider { provider: AVATAR_PROVIDER.to_owned(), detail: detail.to_owned() }
}

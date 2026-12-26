use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::header::ACCEPT;
use reqwest::{Client, StatusCode, redirect::Policy};
use serde::Deserialize;
use shared_errors::{Error, JobCancellationCause, Result};

use crate::transport::bounded::read_capped;

pub const APP_RELEASES_URL: &str =
    "https://api.github.com/repos/exploshot/gitvane/releases?per_page=100";
pub const APP_RELEASES_USER_AGENT: &str = "GitVane (version check)";
const APP_RELEASES_ACCEPT: &str = "application/vnd.github+json";
const PROVIDER: &str = "GitHub releases";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const UNREACHABLE: &str = "the release list could not be reached";
const INTERRUPTED: &str = "the release list was interrupted";
const TOO_LARGE: &str = "the release list is larger than allowed";
const UNREADABLE: &str = "the release list could not be read";
const CLIENT: &str = "the HTTPS client could not be created";
const RELEASE_DOWNLOADS: &str = "https://github.com/exploshot/gitvane/releases/download";
const DOWNLOAD_HOSTS: [&str; 3] =
    ["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
const MAX_REDIRECTS: usize = 5;
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
const PARTIAL_EXTENSION: &str = "part";
const DOWNLOAD_FAILED: &str = "the release file could not be downloaded";
const DOWNLOAD_REDIRECT: &str = "the release download pointed to another server";
const DOWNLOAD_TOO_LARGE: &str = "the release file is larger than allowed";
const DOWNLOAD_NOT_SAVED: &str = "the release file could not be saved";
const DOWNLOAD_QUERY: &str = "app_update_download";
const DOWNLOAD_CANCELLED: &str = "the download was cancelled";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AppReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AppRelease {
    pub tag_name: String,
    pub draft: bool,
    pub prerelease: bool,
    pub body: Option<String>,
    pub html_url: String,
    pub assets: Vec<AppReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppReleaseList {
    NotPublished,
    Listed(Vec<AppRelease>),
}

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.to_owned(), detail: detail.to_owned() }
}

pub async fn list_app_releases() -> Result<AppReleaseList> {
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(APP_RELEASES_USER_AGENT)
        .build()
        .map_err(|_| failure(CLIENT))?;
    let mut response = client
        .get(APP_RELEASES_URL)
        .header(ACCEPT, APP_RELEASES_ACCEPT)
        .send()
        .await
        .map_err(|_| failure(UNREACHABLE))?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(AppReleaseList::NotPublished),
        status if !status.is_success() => {
            return Err(failure(&format!("the release list answered {status}")));
        }
        _ => {}
    }
    let bytes = read_capped(
        &mut response,
        MAX_RESPONSE_BYTES,
        |_| failure(INTERRUPTED),
        || failure(TOO_LARGE),
    )
    .await?;
    serde_json::from_slice(&bytes).map(AppReleaseList::Listed).map_err(|_| failure(UNREADABLE))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSource {
    pub base: String,
    pub hosts: Vec<String>,
    pub https_only: bool,
}

impl ReleaseSource {
    pub fn github() -> Self {
        Self {
            base: RELEASE_DOWNLOADS.to_owned(),
            hosts: DOWNLOAD_HOSTS.map(str::to_owned).to_vec(),
            https_only: true,
        }
    }
}

fn download_client(source: &ReleaseSource) -> Result<Client> {
    let hosts = source.hosts.clone();
    let redirects = Policy::custom(move |attempt| {
        let trusted = attempt.previous().len() <= MAX_REDIRECTS
            && attempt.url().host_str().is_some_and(|host| hosts.iter().any(|one| one == host));
        match trusted {
            true => attempt.follow(),
            false => attempt.error(DOWNLOAD_REDIRECT),
        }
    });
    Client::builder()
        .https_only(source.https_only)
        .redirect(redirects)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(STALL_TIMEOUT)
        .user_agent(APP_RELEASES_USER_AGENT)
        .build()
        .map_err(|_| failure(CLIENT))
}

pub async fn download_release_file(
    source: &ReleaseSource,
    tag: &str,
    name: &str,
    destination: &Path,
    limit: u64,
    cancelled: &AtomicBool,
) -> Result<()> {
    let partial = destination.with_extension(PARTIAL_EXTENSION);
    let url = format!("{}/{tag}/{name}", source.base);
    let fetched = fetch_into(download_client(source)?, &url, &partial, limit, cancelled).await;
    let saved = fetched
        .and_then(|()| fs::rename(&partial, destination).map_err(|_| failure(DOWNLOAD_NOT_SAVED)));
    if saved.is_err() && partial.exists() {
        fs::remove_file(&partial).map_err(|_| failure(DOWNLOAD_NOT_SAVED))?;
    }
    saved
}

async fn fetch_into(
    client: Client,
    url: &str,
    partial: &Path,
    limit: u64,
    cancelled: &AtomicBool,
) -> Result<()> {
    let mut response = client.get(url).send().await.map_err(|_| failure(DOWNLOAD_FAILED))?;
    if !response.status().is_success() {
        return Err(failure(DOWNLOAD_FAILED));
    }
    let mut file = File::create(partial).map_err(|_| failure(DOWNLOAD_NOT_SAVED))?;
    let mut written = 0_u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| failure(DOWNLOAD_FAILED))? {
        if cancelled.load(Ordering::SeqCst) {
            return Err(Error::JobCancelled {
                query_key: DOWNLOAD_QUERY.to_owned(),
                sequence: 0,
                reason: DOWNLOAD_CANCELLED.to_owned(),
                cause: JobCancellationCause::RequestedByUser,
            });
        }
        written = written.saturating_add(chunk.len() as u64);
        if written > limit {
            return Err(failure(DOWNLOAD_TOO_LARGE));
        }
        file.write_all(&chunk).map_err(|_| failure(DOWNLOAD_NOT_SAVED))?;
    }
    file.sync_all().map_err(|_| failure(DOWNLOAD_NOT_SAVED))
}

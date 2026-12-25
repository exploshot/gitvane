use std::time::Duration;

use reqwest::header::ACCEPT;
use reqwest::{Client, StatusCode, redirect::Policy};
use serde::Deserialize;
use shared_errors::{Error, Result};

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

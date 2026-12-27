use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use providers::app_releases::{AppRelease, AppReleaseList, list_app_releases};
use semver::Version;
use shared_errors::{Error, Result};
use shared_types::app_update::{AppUpdatePreferences, UpdateChannel, VersionCheckSettings};
use store::{SqlStore, get_app_settings, get_app_update_preferences, put_app_update_preferences};
use url::Url;
use workspace_runtime::operational_settings::update_app_settings;

pub const RELEASE_TAG: Option<&str> = option_env!("GITVANE_RELEASE_TAG");
pub const NIX_RUNNABLE_UPDATES: [(&str, &str); 2] = [
    ("With nix run", "nix run --refresh github:exploshot/gitvane#gitvane-gpui"),
    ("With nix profile", "nix profile upgrade gitvane-gpui"),
];
pub const NIX_FLAKE_INPUT_UPDATE: (&str, &str) =
    ("As a flake input", "nix flake update <name of your GitVane input>");
const TAG_PREFIX: char = 'v';
const RELEASE_HOST: &str = "github.com";
const RELEASE_PATH_PREFIX: &str = "/exploshot/gitvane/";
const HTTPS_SCHEME: &str = "https";
const NIX_STORE: &str = "/nix/store";
const PACKAGE_PROGRAMS: &str = "/usr/bin";
const DISK_IMAGE_SUFFIX: &str = ".dmg";
const DEBIAN_SUFFIX: &str = ".deb";
const MAX_NOTE_CHARS: usize = 32 * 1024;
const TAG_INVALID: &str = "the release tag of this build is not a version";
const EXECUTABLE_UNKNOWN: &str = "the location of this program is unknown";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") { Self::MacOs } else { Self::Linux }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub platform: Platform,
    pub executable: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateWay {
    DiskImage(String),
    DebianPackage(String),
    ReleasePage(String),
    NixStore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub notes: String,
    pub way: UpdateWay,
    pub prerelease: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    NotPublished,
    UpToDate,
    Available(AvailableUpdate),
}

pub fn check_due(last_attempt: Option<SystemTime>, now: SystemTime, interval: Duration) -> bool {
    match last_attempt.map(|last| now.duration_since(last)) {
        Some(Ok(elapsed)) => elapsed >= interval,
        Some(Err(_)) | None => true,
    }
}

pub fn tag_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix(TAG_PREFIX)?).ok()
}

pub fn release_address(candidate: &str) -> Option<String> {
    let url = Url::parse(candidate).ok()?;
    let trusted = url.scheme() == HTTPS_SCHEME
        && url.host_str() == Some(RELEASE_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().starts_with(RELEASE_PATH_PREFIX);
    trusted.then(|| url.into())
}

fn runs_prerelease(tag: &str) -> bool {
    tag_version(tag).is_some_and(|own| !own.pre.is_empty())
}

pub fn update_channel(saved: Option<UpdateChannel>, tag: &str) -> UpdateChannel {
    match saved {
        Some(channel) => channel,
        None if runs_prerelease(tag) => UpdateChannel::Beta,
        None => UpdateChannel::Stable,
    }
}

pub fn awaits_stable(channel: UpdateChannel, tag: &str) -> bool {
    channel == UpdateChannel::Stable && runs_prerelease(tag)
}

pub fn fits_channel(update: &AvailableUpdate, channel: UpdateChannel) -> bool {
    channel == UpdateChannel::Beta || !update.prerelease
}

pub fn saved_update_preferences(store: &SqlStore) -> Result<AppUpdatePreferences> {
    let Some(saved) = get_app_update_preferences(store)? else {
        return Ok(AppUpdatePreferences::default());
    };
    Ok(saved)
}

pub fn change_update_preferences(
    store: &SqlStore,
    change: impl FnOnce(&mut AppUpdatePreferences),
) -> Result<AppUpdatePreferences> {
    let mut preferences = saved_update_preferences(store)?;
    change(&mut preferences);
    put_app_update_preferences(store, &preferences)?;
    Ok(preferences)
}

pub fn automatic_check(store: &SqlStore) -> Result<bool> {
    Ok(match get_app_settings(store)? {
        Some(settings) => settings.version_check.automatic,
        None => VersionCheckSettings::default().automatic,
    })
}

pub fn set_automatic_check(store: &SqlStore, automatic: bool) -> Result<bool> {
    let settings = update_app_settings(store, |settings| {
        settings.version_check.automatic = automatic;
        Ok(())
    })?;
    Ok(settings.version_check.automatic)
}

fn asset_address(release: &AppRelease, suffix: &str) -> Option<String> {
    release
        .assets
        .iter()
        .filter(|asset| asset.name.ends_with(suffix))
        .find_map(|asset| release_address(&asset.browser_download_url))
}

fn update_way(release: &AppRelease, installation: &Installation) -> Option<UpdateWay> {
    if installation.executable.starts_with(Path::new(NIX_STORE)) {
        return Some(UpdateWay::NixStore);
    }
    let download = match installation.platform {
        Platform::MacOs => asset_address(release, DISK_IMAGE_SUFFIX).map(UpdateWay::DiskImage),
        Platform::Linux
            if installation.executable.parent() == Some(Path::new(PACKAGE_PROGRAMS)) =>
        {
            asset_address(release, DEBIAN_SUFFIX).map(UpdateWay::DebianPackage)
        }
        Platform::Linux => None,
    };
    download.or_else(|| release_address(&release.html_url).map(UpdateWay::ReleasePage))
}

pub fn choose_update(
    own: &Version,
    channel: UpdateChannel,
    releases: &[AppRelease],
    installation: &Installation,
) -> UpdateCheck {
    let newest = releases
        .iter()
        .filter(|release| !release.draft)
        .filter_map(|release| Some((tag_version(&release.tag_name)?, release)))
        .map(|(version, release)| {
            let prerelease = release.prerelease || !version.pre.is_empty();
            (version, release, prerelease)
        })
        .filter(|(_, _, prerelease)| channel == UpdateChannel::Beta || !prerelease)
        .filter(|(version, _, _)| version > own)
        .filter_map(|(version, release, prerelease)| {
            Some((version, release, prerelease, update_way(release, installation)?))
        })
        .max_by(|left, right| left.0.cmp(&right.0));
    match newest {
        Some((version, release, prerelease, way)) => UpdateCheck::Available(AvailableUpdate {
            version: version.to_string(),
            notes: release.body.iter().flat_map(|body| body.chars()).take(MAX_NOTE_CHARS).collect(),
            way,
            prerelease,
        }),
        None => UpdateCheck::UpToDate,
    }
}

pub async fn check_for_update(tag: &str, channel: UpdateChannel) -> Result<UpdateCheck> {
    let own =
        tag_version(tag).ok_or_else(|| Error::Validation { reason: TAG_INVALID.to_owned() })?;
    let installation = Installation {
        platform: Platform::current(),
        executable: std::env::current_exe()
            .map_err(|_| Error::Validation { reason: EXECUTABLE_UNKNOWN.to_owned() })?,
    };
    Ok(match list_app_releases().await? {
        AppReleaseList::NotPublished => UpdateCheck::NotPublished,
        AppReleaseList::Listed(releases) => choose_update(&own, channel, &releases, &installation),
    })
}

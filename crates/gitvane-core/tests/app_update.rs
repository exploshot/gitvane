use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gitvane_core::app_update::{
    Installation, Platform, UpdateCheck, UpdateWay, check_due, choose_update, release_address,
    tag_version, update_channel,
};
use providers::app_releases::{AppRelease, AppReleaseAsset};
use shared_types::app_update::UpdateChannel;

const BASE: &str = "https://github.com/exploshot/gitvane/releases";

fn release(tag: &str, prerelease: bool, draft: bool) -> AppRelease {
    let asset = |name: &str| AppReleaseAsset {
        name: name.to_owned(),
        browser_download_url: format!("{BASE}/download/{tag}/{name}"),
    };
    AppRelease {
        tag_name: tag.to_owned(),
        draft,
        prerelease,
        body: Some(format!("notes {tag}")),
        html_url: format!("{BASE}/tag/{tag}"),
        assets: vec![asset("GitVane.dmg"), asset("gitvane_0.1.0_amd64.deb")],
    }
}

fn installation(platform: Platform, executable: &str) -> Installation {
    Installation { platform, executable: PathBuf::from(executable) }
}

fn chosen(own: &str, releases: &[AppRelease]) -> Result<Option<String>, String> {
    offered(None, own, releases)
}

fn offered(
    saved: Option<UpdateChannel>,
    own: &str,
    releases: &[AppRelease],
) -> Result<Option<String>, String> {
    let channel = update_channel(saved, own);
    let own = tag_version(own).ok_or("own tag")?;
    let mac = installation(Platform::MacOs, "/Applications/GitVane.app/gv");
    Ok(match choose_update(&own, channel, releases, &mac) {
        UpdateCheck::Available(update) => Some(update.version),
        UpdateCheck::UpToDate | UpdateCheck::NotPublished => None,
    })
}

#[test]
fn the_newest_release_is_chosen_by_semver_order_and_drafts_never() -> Result<(), String> {
    let releases = [
        release("v0.1.0-beta.9", true, false),
        release("v0.1.0-beta.10", true, false),
        release("v0.1.0-beta.11", true, true),
        release("nightly", false, false),
    ];
    assert_eq!(chosen("v0.1.0-beta.3", &releases)?, Some("0.1.0-beta.10".to_owned()));
    assert_eq!(chosen("v0.1.0-beta.10", &releases)?, None);
    assert_eq!(chosen("v0.1.0", &releases)?, None);
    Ok(())
}

#[test]
fn a_final_version_follows_final_releases_only() -> Result<(), String> {
    let releases = [
        release("v0.2.0-beta.1", true, false),
        release("v0.1.2", true, false),
        release("v0.1.1", false, false),
    ];
    assert_eq!(chosen("v0.1.0", &releases)?, Some("0.1.1".to_owned()));
    assert_eq!(chosen("v0.1.0-beta.1", &releases)?, Some("0.2.0-beta.1".to_owned()));
    Ok(())
}

#[test]
fn a_chosen_channel_replaces_the_build_and_never_goes_back() -> Result<(), String> {
    let releases = [release("v0.2.0-beta.1", true, false), release("v0.1.1", false, false)];
    let stable = Some(UpdateChannel::Stable);
    let beta = Some(UpdateChannel::Beta);
    assert_eq!(offered(beta, "v0.1.0", &releases)?, Some("0.2.0-beta.1".to_owned()));
    assert_eq!(offered(stable, "v0.1.0-beta.1", &releases)?, Some("0.1.1".to_owned()));
    assert_eq!(offered(stable, "v0.2.0-beta.1", &releases)?, None);
    let newer_stable = [release("v0.2.0-beta.2", true, false), release("v0.2.0", false, false)];
    assert_eq!(offered(beta, "v0.2.0-beta.1", &newer_stable)?, Some("0.2.0".to_owned()));
    Ok(())
}

#[test]
fn only_addresses_below_the_repository_are_accepted() {
    let accepted = format!("{BASE}/tag/v0.1.0");
    assert_eq!(release_address(&accepted), Some(accepted.clone()));
    let refused = [
        "http://github.com/exploshot/gitvane/releases",
        "https://github.com.example.org/exploshot/gitvane/releases",
        "https://github.com/exploshot/gitvane-other/releases",
        "https://github.com/exploshot/gitvane/../other/releases",
        "https://github.com/exploshot/gitvane/%2e%2e/other",
        "https://user@github.com/exploshot/gitvane/releases",
        "https://github.com:444/exploshot/gitvane/releases",
        "file:///exploshot/gitvane/releases",
    ];
    assert!(refused.len() >= 8);
    for address in refused {
        assert_eq!(release_address(address), None, "{address}");
    }
}

#[test]
fn the_way_to_get_it_follows_the_installation() -> Result<(), String> {
    let own = tag_version("v0.1.0-beta.1").ok_or("own tag")?;
    let releases = [release("v0.1.0-beta.2", true, false)];
    let way = |platform, executable: &str| match choose_update(
        &own,
        UpdateChannel::Beta,
        &releases,
        &installation(platform, executable),
    ) {
        UpdateCheck::Available(update) => Some(update.way),
        UpdateCheck::UpToDate | UpdateCheck::NotPublished => None,
    };
    let download = format!("{BASE}/download/v0.1.0-beta.2");
    assert_eq!(
        way(Platform::MacOs, "/Applications/gv"),
        Some(UpdateWay::DiskImage(format!("{download}/GitVane.dmg")))
    );
    assert_eq!(
        way(Platform::Linux, "/usr/bin/gitvane-gpui"),
        Some(UpdateWay::DebianPackage(format!("{download}/gitvane_0.1.0_amd64.deb")))
    );
    assert_eq!(way(Platform::Linux, "/nix/store/abc/bin/gv"), Some(UpdateWay::NixStore));
    for unpacked in ["/usr/local/bin/gv", "/home/someone/.local/bin/gitvane-gpui"] {
        assert_eq!(
            way(Platform::Linux, unpacked),
            Some(UpdateWay::ReleasePage(format!("{BASE}/tag/v0.1.0-beta.2")))
        );
    }
    Ok(())
}

#[test]
fn a_release_with_only_foreign_addresses_is_not_offered() -> Result<(), String> {
    let mut foreign = release("v0.1.0-beta.2", true, false);
    foreign.html_url = "https://example.org/release".to_owned();
    foreign.assets.clear();
    assert_eq!(chosen("v0.1.0-beta.1", &[foreign])?, None);
    Ok(())
}

#[test]
fn a_check_is_due_after_the_interval_or_when_the_clock_was_set_back() {
    let day = Duration::from_secs(24 * 60 * 60);
    let now = SystemTime::UNIX_EPOCH + day * 10;
    assert!(check_due(None, now, day));
    assert!(!check_due(Some(now - day / 2), now, day));
    assert!(check_due(Some(now - day), now, day));
    assert!(check_due(Some(now + day), now, day));
}

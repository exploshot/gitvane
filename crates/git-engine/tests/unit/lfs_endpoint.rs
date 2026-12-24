use shared_errors::{Error, LfsDownloadRefusal};

use crate::GitEnvironmentPolicy;

use super::lfs_endpoint_source;

fn repo_path(repo: &git2::Repository) -> String {
    repo.workdir().unwrap().to_str().unwrap().to_owned()
}

#[test]
fn default_remote_fetch_url_becomes_the_info_lfs_address() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    let source =
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited)
            .unwrap();
    assert_eq!(source.url(), "https://forge.example.test/owner/name.git/info/lfs");
    assert_eq!(source.remote().host(), "forge.example.test");
}

#[test]
fn a_remote_lfsurl_config_wins_over_the_default() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    repo.config()
        .unwrap()
        .set_str("remote.origin.lfsurl", "https://lfs.example.test/custom")
        .unwrap();
    let source =
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited)
            .unwrap();
    assert_eq!(source.url(), "https://lfs.example.test/custom");
}

#[test]
fn an_http_lfsurl_is_refused() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    repo.config().unwrap().set_str("lfs.url", "http://lfs.example.test/custom").unwrap();
    let error =
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited)
            .err()
            .expect("the endpoint is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::EndpointNotHttps, .. }
    ));
}

#[test]
fn an_ssh_default_remote_needs_an_account() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "git@forge.example.test:owner/name.git").unwrap();
    let error =
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited)
            .err()
            .expect("the endpoint is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::SshNeedsAccount, .. }
    ));
}

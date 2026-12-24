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
fn a_backslash_before_the_real_host_is_refused_not_smuggled() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    repo.config()
        .unwrap()
        .set_str("lfs.url", "https://evil.example.test\\@forge.example.test/custom")
        .unwrap();
    let error =
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited)
            .err()
            .expect("a backslash-smuggled host is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::EndpointInvalid, .. }
    ));
}

#[test]
fn a_backslash_before_the_real_host_with_an_explicit_port_is_refused() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    repo.config()
        .unwrap()
        .set_str("lfs.url", "https://evil.example.test:9443\\@forge.example.test/custom")
        .unwrap();
    let error =
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited)
            .err()
            .expect("a backslash-smuggled host with an explicit port is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::EndpointInvalid, .. }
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

#[test]
fn a_tracked_lfsconfig_may_change_the_path_but_not_the_server() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    let endpoint =
        || lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited);
    let tracked = repo.workdir().unwrap().join(".lfsconfig");

    std::fs::write(&tracked, "[lfs]\n\turl = https://forge.example.test/other/lfs\n").unwrap();
    assert_eq!(endpoint().unwrap().url(), "https://forge.example.test/other/lfs");

    std::fs::write(&tracked, "[lfs]\n\turl = https://elsewhere.example.test/lfs\n").unwrap();
    let Err(Error::LfsDownload { host, reason }) = endpoint() else {
        panic!("a server named by a tracked file is refused");
    };
    assert_eq!(host.as_deref(), Some("elsewhere.example.test"));
    assert!(matches!(reason, LfsDownloadRefusal::RepositoryNamesOtherServer));

    repo.config().unwrap().set_str("lfs.url", "https://lfs.example.test/own").unwrap();
    assert_eq!(endpoint().unwrap().url(), "https://lfs.example.test/own");
}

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
fn a_tracked_lfsconfig_may_only_repeat_the_address_of_the_remote() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    let endpoint =
        || lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited);
    let tracked = repo.workdir().unwrap().join(".lfsconfig");

    let default_url = "https://forge.example.test/owner/name.git/info/lfs";
    std::fs::write(&tracked, format!("[lfs]\n\turl = {default_url}\n")).unwrap();
    assert_eq!(endpoint().unwrap().url(), default_url);

    for other in ["forge.example.test", "elsewhere.example.test"] {
        std::fs::write(&tracked, format!("[lfs]\n\turl = https://{other}/other/lfs\n")).unwrap();
        let Err(Error::LfsDownload { host, reason }) = endpoint() else {
            panic!("an address named by a tracked file is refused");
        };
        assert_eq!(host.as_deref(), Some(other));
        assert!(matches!(reason, LfsDownloadRefusal::RepositoryNamesOtherServer));
    }

    let included = repo.workdir().unwrap().join("more");
    std::fs::write(included, "[lfs]\n\turl = https://elsewhere.example.test/\n").unwrap();
    std::fs::write(&tracked, "[include]\n\tpath = more\n").unwrap();
    assert_eq!(endpoint().unwrap().url(), default_url);

    repo.config().unwrap().set_str("lfs.url", "https://lfs.example.test/own").unwrap();
    assert_eq!(endpoint().unwrap().url(), "https://lfs.example.test/own");
}

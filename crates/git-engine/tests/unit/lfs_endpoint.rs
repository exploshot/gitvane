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
    let source = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        None,
    )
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
    let source = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        None,
    )
    .unwrap();
    assert_eq!(source.url(), "https://lfs.example.test/custom");
}

#[test]
fn an_http_lfsurl_is_refused() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    repo.config().unwrap().set_str("lfs.url", "http://lfs.example.test/custom").unwrap();
    let error = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        None,
    )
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
    let error = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        None,
    )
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
    let error = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        None,
    )
    .err()
    .expect("a backslash-smuggled host with an explicit port is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::EndpointInvalid, .. }
    ));
}

#[test]
fn an_ssh_remote_is_asked_over_https_and_needs_an_account() {
    test_support::isolate_ambient_git_config();
    for url in [
        "git@forge.example.test:owner/name.git",
        "ssh://git@forge.example.test:2222/owner/name.git",
        "ssh://git@forge.example.test/owner/name/",
    ] {
        let (_directory, repo) = test_support::repository();
        repo.remote("origin", url).unwrap();
        let source = lfs_endpoint_source(
            &repo_path(&repo),
            "origin",
            GitEnvironmentPolicy::ScrubInherited,
            None,
        )
        .unwrap();
        assert_eq!(source.url(), "https://forge.example.test/owner/name.git/info/lfs", "{url}");
        assert!(source.needs_account() && !source.is_foreign(), "{url}");
    }
}

#[test]
fn an_ssh_remote_with_an_unclear_path_is_refused() {
    test_support::isolate_ambient_git_config();
    for url in [
        "git@forge.example.test:~owner/name.git",
        "git@forge.example.test:../name.git",
        "ssh://git@forge.example.test/owner//name.git",
        "ssh://git@forge.example.test",
        "git@forge.example.test:owner/name.git?x=1",
    ] {
        let (_directory, repo) = test_support::repository();
        repo.remote("origin", url).unwrap();
        let error = lfs_endpoint_source(
            &repo_path(&repo),
            "origin",
            GitEnvironmentPolicy::ScrubInherited,
            None,
        )
        .err()
        .expect(url);
        assert!(
            matches!(error, Error::LfsDownload { reason: LfsDownloadRefusal::EndpointInvalid, .. }),
            "{url}"
        );
    }
}

#[test]
fn a_tracked_lfsconfig_may_only_repeat_the_address_of_the_remote() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    let endpoint = || {
        lfs_endpoint_source(&repo_path(&repo), "origin", GitEnvironmentPolicy::ScrubInherited, None)
    };

    let default_url = "https://forge.example.test/owner/name.git/info/lfs";
    test_support::commit_file_at(&repo, ".lfsconfig", &format!("[lfs]\n\turl = {default_url}\n"));
    assert_eq!(endpoint().unwrap().url(), default_url);

    for other in ["forge.example.test", "elsewhere.example.test"] {
        test_support::commit_file_at(
            &repo,
            ".lfsconfig",
            &format!("[lfs]\n\turl = https://{other}/other/lfs\n"),
        );
        let Err(Error::LfsDownload { host, reason }) = endpoint() else {
            panic!("an address named by a tracked file is refused");
        };
        assert_eq!(host.as_deref(), Some(other));
        assert!(matches!(reason, LfsDownloadRefusal::RepositoryNamesOtherServer));
    }

    let included = repo.workdir().unwrap().join("more");
    std::fs::write(included, "[lfs]\n\turl = https://elsewhere.example.test/\n").unwrap();
    test_support::commit_file_at(&repo, ".lfsconfig", "[include]\n\tpath = more\n");
    assert_eq!(endpoint().unwrap().url(), default_url);

    repo.config().unwrap().set_str("lfs.url", "https://lfs.example.test/own").unwrap();
    assert_eq!(endpoint().unwrap().url(), "https://lfs.example.test/own");
}

#[test]
fn server_acceptance_is_compared_to_a_fresh_committed_blob() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    test_support::commit_file_at(
        &repo,
        ".lfsconfig",
        "[lfs]\nurl = https://files.example.test/lfs\n",
    );
    let accepted = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        Some("files.example.test"),
    )
    .unwrap();
    assert!(accepted.is_foreign());
    assert_eq!(accepted.url(), "https://files.example.test/lfs");
    test_support::commit_file_at(
        &repo,
        ".lfsconfig",
        "[lfs]\nurl = https://changed.example.test/lfs\n",
    );
    let error = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        Some("files.example.test"),
    )
    .err()
    .unwrap();
    assert!(matches!(error, Error::LfsDownload {
        host: Some(host), reason: LfsDownloadRefusal::RepositoryNamesOtherServer,
    } if host == "changed.example.test"));
}

#[test]
fn uncommitted_lfsconfig_is_not_an_endpoint_source() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    std::fs::write(
        repo.workdir().unwrap().join(".lfsconfig"),
        "[lfs]\nurl = https://untrusted.example.test/lfs\n",
    )
    .unwrap();
    let source = lfs_endpoint_source(
        &repo_path(&repo),
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        Some("untrusted.example.test"),
    )
    .unwrap();
    assert!(!source.is_foreign());
    assert_eq!(source.remote().host(), "forge.example.test");
}

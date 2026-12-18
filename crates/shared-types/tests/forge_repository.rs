use shared_errors::{Error, RemoteCloneRefusal};
use shared_types::forge_repository::*;
use shared_types::provider::ProviderKind;
use shared_types::remote_clone::CloneUrl;

const SELF_HOSTED_GITLAB: &str = "git.corp.example";

fn configured() -> Vec<ConfiguredForgeHost> {
    vec![ConfiguredForgeHost { host: SELF_HOSTED_GITLAB.to_owned(), kind: ProviderKind::GitLab }]
}

fn detect(url: &str) -> shared_errors::Result<ForgeCloneTarget> {
    detect_forge(&CloneUrl::try_from(url.to_owned())?, &configured())
}

#[test]
fn detection_table_maps_clone_urls_to_forge_and_repository_name() {
    let cases = [
        ("https://github.com/owner/repo.git", ForgeKind::GitHub, "owner", "repo"),
        ("https://github.com/owner/repo", ForgeKind::GitHub, "owner", "repo"),
        ("git@github.com:owner/repo.git", ForgeKind::GitHub, "owner", "repo"),
        ("ssh://git@github.com/owner/repo.git", ForgeKind::GitHub, "owner", "repo"),
        ("https://GitHub.com/owner/repo.git", ForgeKind::GitHub, "owner", "repo"),
        ("https://gitlab.com/group/sub/repo.git", ForgeKind::GitLab, "group/sub", "repo"),
        ("git@gitlab.com:group/repo.git", ForgeKind::GitLab, "group", "repo"),
        ("https://git.corp.example/team/repo.git", ForgeKind::GitLab, "team", "repo"),
        ("git@git.corp.example:team/inner/repo", ForgeKind::GitLab, "team/inner", "repo"),
        ("https://forge.example.org/o/r.git", ForgeKind::Unknown, "o", "r"),
    ];
    assert!(!cases.is_empty());
    for (url, kind, owner, name) in cases {
        let target = detect(url).unwrap();
        assert_eq!(target.kind, kind, "{url}");
        assert_eq!(target.owner_path, owner, "{url}");
        assert_eq!(target.repository_name, name, "{url}");
    }
}

#[test]
fn detection_rejects_malformed_clone_urls_with_a_typed_error() {
    let cases = [
        "https://github.com/owner",
        "https://github.com/",
        "https://github.com/a/b/c.git",
        "https://user:secret@github.com/owner/repo.git",
        "https://github.com/../owner/repo.git",
        "https://github.com/owner/repo;rm",
        "ftp://github.com/owner/repo.git",
        "not a url",
        "",
    ];
    assert!(!cases.is_empty());
    for url in cases {
        assert!(
            matches!(
                detect(url),
                Err(Error::RemoteClone {
                    reason: RemoteCloneRefusal::InvalidUrl
                        | RemoteCloneRefusal::EmbeddedCredentials
                        | RemoteCloneRefusal::UnsupportedTransport
                })
            ),
            "{url}"
        );
    }
}

#[test]
fn remote_identities_match_across_https_and_scp_forms() {
    let forms = [
        "https://github.com/Owner/Repo.git",
        "git@github.com:owner/repo.git",
        "ssh://git@github.com:22/owner/repo",
        "https://github.com/owner/repo/",
    ];
    let identities: Vec<_> = forms.iter().map(|form| normalized_remote_identity(form)).collect();
    assert_eq!(identities.len(), forms.len());
    assert!(identities.iter().all(|identity| identity.as_deref() == Some("github.com/owner/repo")));
    assert_eq!(normalized_remote_identity("/local/path"), None);
}

#[test]
fn query_validation_trims_and_bounds_every_field() {
    let query =
        ForgeRepositoryQuery::new(Some("  tool  ".to_owned()), Some("my-org/sub".to_owned()), 2)
            .unwrap();
    assert_eq!(query.search(), Some("tool"));
    assert_eq!(query.owner(), Some("my-org/sub"));
    assert_eq!(query.page(), 2);
    let blank = ForgeRepositoryQuery::new(Some("   ".to_owned()), None, 1).unwrap();
    assert_eq!(blank.search(), None);
    let refused = [
        (None, Some("../etc".to_owned()), 1),
        (None, Some("a b".to_owned()), 1),
        (None, Some("/lead".to_owned()), 1),
        (Some("bad\u{7}".to_owned()), None, 1),
        (Some("x".repeat(257)), None, 1),
        (None, None, 0),
    ];
    assert!(!refused.is_empty());
    for (search, owner, page) in refused {
        assert!(ForgeRepositoryQuery::new(search, owner, page).is_err());
    }
}

use std::collections::HashSet;

use providers::parse_remote_repository_identity;
use shared_errors::Error;

struct Case {
    url: &'static str,
    host: &'static str,
    owner: &'static str,
    name: &'static str,
}

const OK_CASES: [Case; 10] = [
    Case { url: "git@github.com:owner/repo.git", host: "github.com", owner: "owner", name: "repo" },
    Case { url: "git@github.com:owner/repo", host: "github.com", owner: "owner", name: "repo" },
    Case { url: "gitlab.com:owner/repo.git", host: "gitlab.com", owner: "owner", name: "repo" },
    Case { url: "github.com:owner/repo.git", host: "github.com", owner: "owner", name: "repo" },
    Case {
        url: "https://github.com/owner/repo.git",
        host: "github.com",
        owner: "owner",
        name: "repo",
    },
    Case { url: "https://github.com/owner/repo", host: "github.com", owner: "owner", name: "repo" },
    Case { url: "ssh://git@host:2222/owner/repo.git", host: "host", owner: "owner", name: "repo" },
    Case { url: "ssh://git@host:2222/owner/repo", host: "host", owner: "owner", name: "repo" },
    Case {
        url: "https://host/gitlab/owner/repo.git",
        host: "host",
        owner: "gitlab/owner",
        name: "repo",
    },
    Case {
        url: "https://host/gitlab/owner/repo",
        host: "host",
        owner: "gitlab/owner",
        name: "repo",
    },
];

#[test]
fn parses_supported_remote_url_shapes() {
    let distinct_hosts: HashSet<&str> = OK_CASES.iter().map(|case| case.host).collect();
    let distinct_owners: HashSet<&str> = OK_CASES.iter().map(|case| case.owner).collect();
    assert!(distinct_hosts.len() >= 2, "success table must exercise more than one host shape");
    assert!(
        distinct_owners.iter().any(|owner| owner.contains('/')),
        "success table must exercise a folded multi-segment owner"
    );
    for case in OK_CASES {
        let identity = match parse_remote_repository_identity(case.url) {
            Ok(identity) => identity,
            Err(error) => panic!("expected {} to parse, got {error:?}", case.url),
        };
        assert_eq!(identity.host(), case.host, "host mismatch for {}", case.url);
        assert_eq!(
            identity.full_path(),
            format!("{}/{}", case.owner, case.name),
            "full path mismatch for {}",
            case.url
        );
    }
}

const PERCENT_TRAVERSAL_URLS: [&str; 3] =
    ["https://host/%2e%2e/repo", "https://host/%2E%2e/repo", "https://host/%252e%252e/repo"];

#[test]
fn rejects_percent_encoded_traversal_segments_as_a_traversal_error() {
    let distinct_encodings: HashSet<&str> = PERCENT_TRAVERSAL_URLS.iter().copied().collect();
    assert_eq!(
        distinct_encodings.len(),
        PERCENT_TRAVERSAL_URLS.len(),
        "the traversal table must not repeat a url"
    );
    assert!(
        PERCENT_TRAVERSAL_URLS.iter().any(|url| url.contains("%2e%2e")),
        "table must exercise the lowercase percent-encoded form"
    );
    assert!(
        PERCENT_TRAVERSAL_URLS.iter().any(|url| url.contains("%2E")),
        "table must exercise a mixed-case percent-encoded form"
    );
    assert!(
        PERCENT_TRAVERSAL_URLS.iter().any(|url| url.contains("%25")),
        "table must exercise the double-encoded form"
    );
    for url in PERCENT_TRAVERSAL_URLS {
        match parse_remote_repository_identity(url) {
            Err(Error::Validation { reason }) => {
                assert!(
                    reason.contains("traversal"),
                    "expected {url} to fail as a traversal segment, got reason: {reason}"
                );
            }
            other => panic!("expected {url} to be rejected as a traversal segment, got {other:?}"),
        }
    }
}

#[test]
fn github_remote_forms_agree_on_host_and_case_folded_path() {
    const FORMS: [&str; 8] = [
        "git@github.com:Octo/Widgets.git",
        "git@github.com:octo/widgets",
        "ssh://git@github.com/Octo/Widgets.git",
        "ssh://git@github.com/octo/widgets",
        "https://github.com/Octo/Widgets.git",
        "https://github.com/OCTO/WIDGETS",
        "https://GITHUB.COM/octo/widgets.git",
        "git@GitHub.com:Octo/Widgets",
    ];
    let mut agreed = std::collections::BTreeSet::new();
    for url in FORMS {
        match parse_remote_repository_identity(url) {
            Ok(identity) => {
                agreed.insert((identity.host().to_owned(), identity.full_path().to_lowercase()));
            }
            Err(error) => panic!("expected {url} to parse, got {error:?}"),
        }
    }
    let expected =
        std::collections::BTreeSet::from([("github.com".to_owned(), "octo/widgets".to_owned())]);
    assert_eq!(agreed, expected);
}

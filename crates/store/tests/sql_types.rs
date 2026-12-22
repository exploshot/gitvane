use shared_errors::Error;
use store::{
    CredentialReference, LocalDirectoryPath, MAX_PATH_BYTES, MAX_PROVIDER_HOST_BYTES, ProviderHost,
    RepoRelativePath,
};
const PADDING_CHARACTER: &str = "a";
const OVERSIZE_MARGIN: usize = 1;

fn assert_validation(outcome: Result<impl std::fmt::Debug, Error>, subject: &str) {
    match outcome {
        Ok(accepted) => panic!("{subject} was accepted: {accepted:?}"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("{subject} produced the wrong variant: {other:?}"),
    }
}

#[test]
fn credential_reference_rejects_foreign_schemes_and_unsafe_handles() {
    let rejected = [
        String::new(),
        "github.com/ngg".to_string(),
        "env:TOKEN".to_string(),
        "keychain:".to_string(),
        "keychain:ngg token".to_string(),
        format!("keychain:{}", PADDING_CHARACTER.repeat(1_024)),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(CredentialReference::parse(candidate), "credential reference");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(CredentialReference::parse("keychain:github.com/ngg").is_ok());
}

#[test]
fn repo_relative_path_rejects_traversal_absolutes_and_git_metadata() {
    let rejected = [
        String::new(),
        "/etc/passwd".to_string(),
        "C:\\windows\\system32".to_string(),
        "crates\\store\\src".to_string(),
        "../../etc/passwd".to_string(),
        "crates/./store".to_string(),
        "crates//store".to_string(),
        ".git/config".to_string(),
        "crates/.GIT/config".to_string(),
        PADDING_CHARACTER.repeat(MAX_PATH_BYTES + OVERSIZE_MARGIN),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(RepoRelativePath::parse(candidate), "repo relative path");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(RepoRelativePath::parse("crates/store/src/sql/store.rs").is_ok());
}

#[test]
fn local_directory_path_rejects_relative_and_traversing_paths() {
    let rejected = [
        String::new(),
        "workspace/ngg".to_string(),
        "C:workspace".to_string(),
        "/workspace/../etc".to_string(),
        "/workspace/./ngg".to_string(),
        PADDING_CHARACTER.repeat(MAX_PATH_BYTES + OVERSIZE_MARGIN),
    ];
    assert!(!rejected.is_empty());
    let mut refused = 0usize;
    for candidate in &rejected {
        assert_validation(LocalDirectoryPath::parse(candidate), "local directory path");
        refused += 1;
    }
    assert_eq!(refused, rejected.len());
    assert!(LocalDirectoryPath::parse("/workspace/ngg/.git").is_ok());
}

const REJECTED_HOSTS: [&str; 17] = [
    "",
    "https://github.com",
    "github.com/api",
    "github.com?query=1",
    "github.com:8443",
    "github.com:443",
    "GITHUB.COM:443",
    "user@github.com",
    "-github.com",
    "github-.com",
    "git hub.com",
    "github\u{7f}.com",
    "[fd00::1",
    "fd00::1]",
    "[not-an-address]",
    "gitlab.corp..",
    ".",
];

#[test]
fn provider_host_rejects_anything_that_is_not_a_bare_dns_name_or_address_literal() {
    let distinct: std::collections::HashSet<&str> = REJECTED_HOSTS.iter().copied().collect();
    assert_eq!(distinct.len(), REJECTED_HOSTS.len(), "the rejection table must not repeat a case");
    assert!(
        REJECTED_HOSTS.iter().any(|raw| raw.contains(':')),
        "the rejection table must exercise a port suffix"
    );
    assert!(
        REJECTED_HOSTS.iter().any(|raw| raw.chars().any(char::is_control)),
        "the rejection table must exercise a control character"
    );
    let mut refused = 0usize;
    for raw in REJECTED_HOSTS {
        assert_validation(ProviderHost::parse(raw), &format!("provider host {raw:?}"));
        refused += 1;
    }
    assert_eq!(refused, REJECTED_HOSTS.len());
    let oversize = PADDING_CHARACTER.repeat(MAX_PROVIDER_HOST_BYTES + OVERSIZE_MARGIN);
    assert_validation(ProviderHost::parse(&oversize), "an oversize provider host");
}

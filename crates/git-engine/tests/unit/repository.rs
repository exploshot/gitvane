#[cfg(target_os = "macos")]
use super::pinned_repository_config_after_pin;
use super::{
    across_filesystem_enabled, observed_ref_target, repository_directories,
    subprocess_git_directory, with_repository_binding,
};
use shared_errors::Error;

const DIRECT_REF: &str = "refs/heads/direct";
const SYMBOLIC_REF: &str = "refs/heads/symbolic";
const MISSING_REF: &str = "refs/heads/missing";
const OPERATION: &str = "test_observe_ref";
#[cfg(target_os = "macos")]
const PINNED_REMOTE_URL: &str = "https://example.test/admitted.git";
#[cfg(target_os = "macos")]
const REPLACEMENT_REMOTE_URL: &str = "https://example.test/replacement.git";
#[cfg(target_os = "macos")]
const PINNED_REMOTE_URL_KEY: &str = "remote.origin.url";

#[test]
fn discovery_across_filesystem_accepts_git_boolean_values() {
    for value in ["1", "true", "yes", "on", "TRUE", "Yes", "ON"] {
        assert!(across_filesystem_enabled(value), "{value}");
    }
    for value in ["0", "false", "no", "off", "unknown"] {
        assert!(!across_filesystem_enabled(value), "{value}");
    }
}

#[test]
fn observed_ref_target_preserves_direct_symbolic_missing_and_error_results() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let oid = repository.blob(b"target").expect("blob");
    repository.reference(DIRECT_REF, oid, false, "test").expect("direct reference");
    repository
        .reference_symbolic(SYMBOLIC_REF, DIRECT_REF, false, "test")
        .expect("symbolic reference");

    assert_eq!(
        observed_ref_target(&repository, DIRECT_REF, OPERATION).expect("direct"),
        Some(oid.to_string())
    );
    assert_eq!(observed_ref_target(&repository, SYMBOLIC_REF, OPERATION).expect("symbolic"), None);
    assert_eq!(observed_ref_target(&repository, MISSING_REF, OPERATION).expect("missing"), None);
    let error =
        observed_ref_target(&repository, "invalid ref", OPERATION).expect_err("invalid reference");
    assert!(matches!(error, Error::Git { operation, .. } if operation == OPERATION));
}

#[cfg(unix)]
#[test]
fn bound_subprocess_refuses_replaced_git_directory_at_same_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let old_gitdir = root.path().join("old.git");
    std::fs::rename(checkout.join(".git"), &old_gitdir).expect("move admitted gitdir");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).expect("replacement repository");
    std::fs::rename(replacement.join(".git"), checkout.join(".git"))
        .expect("replace gitdir at same path");
    assert_eq!(admitted.gitdir(), checkout.join(".git").canonicalize().unwrap());
    let result =
        with_repository_binding(&checkout, &admitted, || subprocess_git_directory(&original));
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_config_keeps_admitted_git_directory_after_path_swap() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("admitted repository");
    original.remote("origin", PINNED_REMOTE_URL).expect("admitted remote");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let directory = std::fs::File::open(&checkout).expect("pinned checkout");

    let observed = with_repository_binding(&checkout, &admitted, || {
        pinned_repository_config_after_pin(
            &directory,
            || {
                std::fs::rename(checkout.join(".git"), root.path().join("admitted.git"))
                    .expect("move admitted Git directory");
                let replacement =
                    git2::Repository::init(&checkout).expect("replacement repository");
                replacement.remote("origin", REPLACEMENT_REMOTE_URL).expect("replacement remote");
                Ok(())
            },
            |config| Ok(config.get_string(PINNED_REMOTE_URL_KEY).expect("pinned remote URL")),
        )
    })
    .expect("pinned configuration");
    assert_eq!(observed, PINNED_REMOTE_URL);
}

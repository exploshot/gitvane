use super::{across_filesystem_enabled, observed_ref_target};
use shared_errors::Error;

const DIRECT_REF: &str = "refs/heads/direct";
const SYMBOLIC_REF: &str = "refs/heads/symbolic";
const MISSING_REF: &str = "refs/heads/missing";
const OPERATION: &str = "test_observe_ref";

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

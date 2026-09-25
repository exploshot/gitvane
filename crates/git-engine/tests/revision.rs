use git_engine::resolve_revision;
use shared_errors::Error;
use std::collections::HashMap;

#[test]
fn missing_and_ambiguous_revisions_have_typed_errors() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let path = directory.path().to_str().unwrap();
    let missing = resolve_revision(path, "missing-revision").unwrap_err();
    assert!(matches!(missing, Error::RevisionNotFound { .. }));

    let mut seen = HashMap::new();
    let mut collision = None;
    for number in 0..5000 {
        let oid = repo.blob(format!("collision candidate {number}").as_bytes()).unwrap();
        let prefix = oid.to_string()[..4].to_string();
        if let Some(previous) = seen.insert(prefix.clone(), oid) {
            if previous != oid {
                collision = Some(prefix);
                break;
            }
        }
    }
    assert!(!seen.is_empty());
    let prefix = collision.expect("fixture must contain an ambiguous prefix");
    let ambiguous = resolve_revision(path, &prefix).unwrap_err();
    assert!(matches!(ambiguous, Error::RevisionAmbiguous { .. }), "{ambiguous}");
}

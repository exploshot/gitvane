use super::*;

fn entry(path: &Path) -> ScopeEntry {
    ScopeEntry {
        endpoint: parse_repository_endpoint(path.to_str().unwrap()).unwrap(),
        canonical: path.to_path_buf(),
        granted: GrantSource::UserDialog,
    }
}

#[test]
fn a_live_pin_prevents_deleted_directory_inode_reuse_and_fresh_grants_still_work() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    std::fs::create_dir(&path).unwrap();
    let original = repository_identity_from_directory(&path).unwrap();
    let scope = RepositoryScope::default();
    scope.insert(original.clone(), entry(&path)).unwrap();
    std::fs::remove_dir(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let replacement = repository_identity_from_directory(&path).unwrap();
    assert_ne!(original, replacement, "the live directory descriptor prevents inode reuse");
    assert!(scope.authorization(&replacement).unwrap().is_none());
    assert_eq!(scope.list().unwrap().len(), 1);
    assert!(scope.remove(&original).unwrap().is_some());
    scope.insert(replacement.clone(), entry(&path)).unwrap();
    assert!(scope.authorization(&replacement).unwrap().is_some());
}

#[test]
fn an_authorization_snapshot_keeps_its_pin_alive_after_scope_revocation() {
    let root = tempfile::tempdir().unwrap();
    let identity = repository_identity_from_directory(root.path()).unwrap();
    let scope = RepositoryScope::default();
    scope.insert(identity.clone(), entry(root.path())).unwrap();
    let authorization = scope.authorization(&identity).unwrap().unwrap();
    let pin = std::sync::Arc::downgrade(&authorization.pin);
    assert!(scope.remove(&identity).unwrap().is_some());
    scope.insert(identity.clone(), entry(root.path())).unwrap();
    let fresh = scope.authorization(&identity).unwrap().unwrap();
    assert_ne!(authorization, fresh, "valid old descriptor cannot revive the revoked generation");
    drop(scope);
    assert!(pin.upgrade().is_some(), "queued authorization still owns the original pin");
    drop(authorization);
    assert!(pin.upgrade().is_none(), "no global descriptor leaks after admission and scope drop");
}

#[test]
fn stale_identity_cannot_be_pinned_using_a_different_canonical_directory_or_file() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let scope = RepositoryScope::default();
    let first_identity = repository_identity_from_directory(&first).unwrap();
    assert!(matches!(
        scope.insert(first_identity.clone(), entry(&second)),
        Err(shared_errors::Error::RepositoryNotInSession { .. })
    ));
    let file = root.path().join("file");
    std::fs::write(&file, "not a directory").unwrap();
    assert!(scope.insert(first_identity, entry(&file)).is_err());
    assert_eq!(scope.list().unwrap().len(), 0);
}

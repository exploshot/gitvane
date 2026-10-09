use super::*;
use std::cell::Cell;

#[test]
fn admission_preserves_repository_metadata_permission_error() {
    let root = tempfile::tempdir().expect("temporary root");
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).expect("checkout");
    let identity = repository_identity_from_directory(&checkout).expect("worktree identity");
    let scope = RepositoryScope::default();
    scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("repository grant");
    let calls = Cell::new(0);
    let permission = std::io::Error::from(std::io::ErrorKind::PermissionDenied);

    let admission = scope.admit_with_metadata(&checkout, |_| {
        calls.set(calls.get() + 1);
        Err(shared_errors::Error::Repo {
            operation: "repository_metadata",
            path: Some(checkout.join(GIT_DIRECTORY)),
            detail: permission.to_string(),
        })
    });

    assert_eq!(calls.get(), 1);
    assert!(matches!(
        admission,
        Err(shared_errors::Error::Repo {
            operation: "repository_metadata",
            path: Some(path),
            detail,
        }) if path == checkout.join(GIT_DIRECTORY) && detail == permission.to_string()
    ));
}

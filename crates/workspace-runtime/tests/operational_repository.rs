use workspace_runtime::operational_repository::{list_repository_grants, open_repository};
use workspace_runtime::repository_scope::RepositoryScope;
#[cfg(target_os = "macos")]
use workspace_runtime::repository_scope::repository_identity_from_directory;

#[test]
fn failed_open_does_not_persist_a_grant_for_a_directory_that_later_becomes_a_repository() {
    let root = tempfile::tempdir().expect("root");
    let directory = root.path().join("repository");
    std::fs::create_dir(&directory).expect("directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let scope = RepositoryScope::default();

    let failure = open_repository(&store, &scope, &directory).expect_err("not a repository");
    assert!(shared_errors::is_repository_unavailable_code(failure.code()));
    let grants = list_repository_grants(&store, &scope).expect("grants");
    assert_eq!(grants.grants.len(), 0);
    assert_eq!(grants.unreadable_count, 0);
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close owner");

    let _repository = git2::Repository::init(&directory).expect("initialize repository");
    let reopened = store::open_app_sql_store(root.path()).expect("reopen store");
    let restored_scope = RepositoryScope::default();
    let grants = list_repository_grants(&reopened, &restored_scope).expect("restored grants");
    assert_eq!(grants.grants.len(), 0);
    assert_eq!(grants.unreadable_count, 0);

    let canonical = open_repository(&reopened, &restored_scope, &directory).expect("valid open");
    assert_eq!(canonical, directory);
    let grants = list_repository_grants(&reopened, &restored_scope).expect("valid grants");
    assert_eq!(grants.grants.len(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn failed_explicit_regrant_keeps_the_old_row_and_removes_the_live_scope_grant() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let canonical = repository.canonicalize().expect("canonical");
    let current = repository_identity_from_directory(&canonical).expect("current identity");
    let legacy =
        format!("directory:{}:{}", u64::MAX, canonical.metadata().expect("metadata").ino());
    let store = store::open_app_sql_store(root.path()).expect("store");
    let path = canonical.to_str().expect("UTF-8 path");
    store::record_authorized_repository(&store, store::DurableGrantee::Gui, &legacy, path)
        .expect("old row");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        current.as_str(),
        "/other",
    )
    .expect("collision row");
    let scope = RepositoryScope::default();

    assert!(open_repository(&store, &scope, &canonical).is_err());
    assert!(scope.granted_repository_identities().expect("scope").is_empty());
    let grants = store::load_authorized_repositories(&store, store::DurableGrantee::Gui)
        .expect("rows")
        .grants;
    assert_eq!(grants.len(), 2);
    assert!(grants.iter().any(|grant| grant.identity == legacy && grant.canonical_path == path));
    let listed = list_repository_grants(&store, &scope).expect("listed grants");
    assert!(listed.grants.iter().any(|grant| grant.identity == legacy && grant.identity_changed));
    assert!(
        grants
            .iter()
            .any(|grant| grant.identity == current.as_str() && grant.canonical_path == "/other")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn legacy_grant_with_different_inode_requires_explicit_regrant() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let canonical = repository.canonicalize().expect("canonical");
    let inode = canonical.metadata().expect("metadata").ino();
    let legacy = format!("directory:{}:{}", u64::MAX, inode + 1);
    let store = store::open_app_sql_store(root.path()).expect("store");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        &legacy,
        canonical.to_str().expect("path"),
    )
    .expect("legacy row");
    let scope = RepositoryScope::default();

    assert_eq!(
        workspace_runtime::operational_repository::restore_repository_grant_with_store(
            &store, &scope, &legacy, &canonical
        )
        .expect("restore"),
        workspace_runtime::repository_scope::RestoredGrant::IdentityMismatch
    );
    assert!(scope.granted_repository_identities().expect("scope").is_empty());
    let grants = store::load_authorized_repositories(&store, store::DurableGrantee::Gui)
        .expect("rows")
        .grants;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].identity, legacy);
}

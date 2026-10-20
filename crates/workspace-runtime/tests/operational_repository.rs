use workspace_runtime::operational_repository::{
    list_repository_grants, open_repository, record_repository_grant,
};
use workspace_runtime::repository_scope::{RepositoryScope, repository_identity_from_directory};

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

#[test]
fn rejected_scope_admission_does_not_persist_a_gui_grant() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    let unrelated = root.path().join("unrelated");
    git2::Repository::init(&repository).expect("repository");
    std::fs::create_dir(&unrelated).expect("unrelated directory");
    let identity = repository_identity_from_directory(&unrelated).expect("unrelated identity");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let scope = RepositoryScope::default();

    let failure = record_repository_grant(&store, &scope, identity.clone(), &repository)
        .expect_err("mismatched directory identity");
    assert!(matches!(failure, shared_errors::Error::RepositoryNotInSession { .. }));
    assert!(scope.lookup(&identity).expect("scope lookup").is_none());
    let grants = list_repository_grants(&store, &scope).expect("grants");
    assert_eq!(grants.grants.len(), 0);
    assert_eq!(grants.unreadable_count, 0);
}

#[test]
fn reopening_the_same_repository_keeps_existing_admissions_valid() {
    let root = tempfile::tempdir().expect("root");
    let directory = root.path().join("repository");
    git2::Repository::init(&directory).expect("repository");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let scope = RepositoryScope::default();

    let first = open_repository(&store, &scope, &directory).expect("first open");
    let admission = scope.admit(&first).expect("first admission");
    let second = open_repository(&store, &scope, &directory).expect("second open");

    assert_eq!(second, first);
    scope.validate_repository_admission(&admission).expect("admission survives reopen");
    let current = scope.admit(&second).expect("current admission");
    assert!(admission.same_grant(&current));
    let grants = list_repository_grants(&store, &scope).expect("grants");
    assert_eq!(grants.grants.len(), 1);
    assert!(grants.grants[0].active);
}

#[test]
fn failed_durable_write_removes_the_new_scope_grant() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository\ninvalid");
    git2::Repository::init(&repository).expect("repository");
    let identity = repository_identity_from_directory(&repository).expect("repository identity");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let scope = RepositoryScope::default();

    let failure = record_repository_grant(&store, &scope, identity.clone(), &repository)
        .expect_err("durable paths reject control characters");
    assert!(matches!(failure, shared_errors::Error::Store { .. }));
    assert!(scope.lookup(&identity).expect("scope lookup").is_none());
    let grants = list_repository_grants(&store, &scope).expect("grants");
    assert_eq!(grants.grants.len(), 0);
    assert_eq!(grants.unreadable_count, 0);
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

#[cfg(target_os = "macos")]
#[test]
fn legacy_grant_at_a_noncanonical_path_requires_explicit_regrant() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let canonical = repository.canonicalize().expect("canonical");
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&canonical, &alias).expect("alias");
    let inode = canonical.metadata().expect("metadata").ino();
    let legacy = format!("directory:{}:{inode}", u64::MAX);
    let store = store::open_app_sql_store(root.path()).expect("store");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        &legacy,
        alias.to_str().expect("path"),
    )
    .expect("legacy row");
    let scope = RepositoryScope::default();

    assert_eq!(
        workspace_runtime::operational_repository::restore_repository_grant_with_store(
            &store, &scope, &legacy, &alias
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

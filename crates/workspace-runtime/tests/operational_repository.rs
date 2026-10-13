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
    drop(store);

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

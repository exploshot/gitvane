use workspace_runtime::operational_repository::{list_repository_grants, open_repository};
use workspace_runtime::repository_scope::RepositoryScope;

#[test]
fn failed_open_does_not_persist_a_grant_for_a_directory_that_later_becomes_a_repository() {
    let root = tempfile::tempdir().expect("root");
    let directory = root.path().join("repository");
    std::fs::create_dir(&directory).expect("directory");
    let store = store::open_app_sql_store(root.path()).expect("store");
    let scope = RepositoryScope::default();

    let failure = open_repository(&store, &scope, &directory).expect_err("not a repository");
    assert!(matches!(failure, shared_errors::Error::Repo { .. }));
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

use git_engine::{jujutsu_manages, require_without_jujutsu};
use shared_errors::{Error, ForeignRepositoryKind};

#[test]
fn a_jujutsu_store_beside_git_marks_the_repository_and_its_linked_worktrees() {
    let (directory, repo) = test_support::repository();
    let root = directory.path();
    let linked = tempfile::tempdir().unwrap();
    assert!(!jujutsu_manages(root, repo.commondir()).unwrap());
    require_without_jujutsu(root, repo.commondir()).unwrap();

    std::fs::create_dir_all(root.join(".jj").join("repo")).unwrap();

    assert!(jujutsu_manages(root, repo.commondir()).unwrap());
    assert!(jujutsu_manages(linked.path(), repo.commondir()).unwrap());
    assert!(matches!(
        require_without_jujutsu(root, repo.commondir()),
        Err(Error::JujutsuRepository)
    ));
}

#[test]
fn a_tracked_jujutsu_folder_locks_nothing_unless_a_real_store_is_there_too() {
    let (directory, repo) = test_support::repository();
    let root = directory.path();
    test_support::write_and_stage(&repo, ".jj/repo/store/type", "git");

    assert!(!jujutsu_manages(root, repo.commondir()).unwrap());
    require_without_jujutsu(root, repo.commondir()).unwrap();

    test_support::write_file(root, ".jj/repo/op_heads/heads/0a1b", "");

    assert!(jujutsu_manages(root, repo.commondir()).unwrap());
}

#[test]
fn a_jujutsu_folder_without_git_is_named_instead_of_reported_as_missing() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().canonicalize().unwrap();
    std::fs::create_dir(workspace.join(".jj")).unwrap();

    let missing = Error::RepositoryNotFound { path: workspace.clone() };

    assert!(matches!(
        git_engine::explain_missing_repository(missing),
        Error::UnsupportedRepository { path, kind: ForeignRepositoryKind::Jujutsu }
            if path == workspace
    ));
}

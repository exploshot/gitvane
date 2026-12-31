use git_engine::{jujutsu_manages, require_without_jujutsu};
use shared_errors::Error;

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

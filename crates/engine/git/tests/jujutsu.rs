use engine_git::tracked_jujutsu_paths;
use engine_shared::{jujutsu_manages, require_without_jujutsu};
use shared_errors::Error;

#[test]
fn a_jujutsu_store_beside_git_marks_the_repository_and_its_linked_worktrees() {
    let (directory, repo) = test_support::repository();
    let root = directory.path();
    let linked = tempfile::tempdir().unwrap();
    assert!(!jujutsu_manages(root, repo.commondir(), tracked_jujutsu_paths).unwrap());
    require_without_jujutsu(root, repo.commondir(), tracked_jujutsu_paths).unwrap();

    std::fs::create_dir_all(root.join(".jj").join("repo")).unwrap();

    assert!(jujutsu_manages(root, repo.commondir(), tracked_jujutsu_paths).unwrap());
    assert!(jujutsu_manages(linked.path(), repo.commondir(), tracked_jujutsu_paths).unwrap());
    assert!(matches!(
        require_without_jujutsu(root, repo.commondir(), tracked_jujutsu_paths),
        Err(Error::JujutsuRepository)
    ));
}

#[test]
fn a_tracked_jujutsu_folder_locks_nothing_unless_a_real_store_is_there_too() {
    let (directory, repo) = test_support::repository();
    let root = directory.path();
    test_support::write_and_stage(&repo, ".jj/repo/store/type", "git");

    assert!(!jujutsu_manages(root, repo.commondir(), tracked_jujutsu_paths).unwrap());
    require_without_jujutsu(root, repo.commondir(), tracked_jujutsu_paths).unwrap();

    test_support::write_file(root, ".jj/repo/op_heads/heads/0a1b", "");

    assert!(jujutsu_manages(root, repo.commondir(), tracked_jujutsu_paths).unwrap());
}

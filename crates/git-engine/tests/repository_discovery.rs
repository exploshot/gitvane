#[test]
fn git_dir_without_work_tree_discovers_the_invocation_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let repository_path = fixture.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let invocation = fixture.path().join("invocation");
    std::fs::create_dir(&invocation).unwrap();
    std::env::set_var("GIT_DIR", repository.path());
    std::env::remove_var("GIT_WORK_TREE");
    let discovered = git_engine::discover_repository_root(&invocation, true).unwrap();
    assert_eq!(discovered, invocation.canonicalize().unwrap());
}

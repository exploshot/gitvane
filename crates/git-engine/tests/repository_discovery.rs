#[test]
fn git_dir_without_work_tree_discovers_the_invocation_directory() {
    const ISOLATED: &str = "GITVANE_REPOSITORY_DISCOVERY_ISOLATED";
    if std::env::var_os(ISOLATED).is_none() {
        let before_git_dir = std::env::var_os("GIT_DIR");
        let before_work_tree = std::env::var_os("GIT_WORK_TREE");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "repository_discovery::git_dir_without_work_tree_discovers_the_invocation_directory",
                "--nocapture",
            ])
            .env(ISOLATED, "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
        assert_eq!(std::env::var_os("GIT_DIR"), before_git_dir);
        assert_eq!(std::env::var_os("GIT_WORK_TREE"), before_work_tree);
        return;
    }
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

#[test]
fn git_dir_discovery_does_not_pollute_the_shared_test_process() {
    let before_git_dir = std::env::var_os("GIT_DIR");
    let before_work_tree = std::env::var_os("GIT_WORK_TREE");
    git_dir_without_work_tree_discovers_the_invocation_directory();
    assert_eq!(std::env::var_os("GIT_DIR"), before_git_dir);
    assert_eq!(std::env::var_os("GIT_WORK_TREE"), before_work_tree);
}

#[test]
fn bare_repository_discovers_its_git_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("bare.git");
    git2::Repository::init_bare(&path).unwrap();
    let discovered = git_engine::discover_repository_root(&path, false).unwrap();
    assert_eq!(discovered, path.canonicalize().unwrap());
}

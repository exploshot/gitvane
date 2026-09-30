#[test]
fn removed_repository_path_is_reported_as_missing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("repository");
    std::fs::create_dir(&path).unwrap();
    let path = path.to_string_lossy().into_owned();

    assert!(workspace_runtime::path_probe::repository_path_exists(&path).unwrap());
    std::fs::remove_dir(&path).unwrap();
    assert!(!workspace_runtime::path_probe::repository_path_exists(&path).unwrap());
}

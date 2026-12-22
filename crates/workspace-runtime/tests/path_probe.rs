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

#[test]
fn picked_file_is_refused_as_clone_parent() {
    let file = tempfile::NamedTempFile::new().expect("selected file");
    let error = workspace_runtime::path_probe::canonicalize_picked_directory(file.path())
        .expect_err("clone parent must be a directory");
    assert_eq!(error.code(), "validation");
}

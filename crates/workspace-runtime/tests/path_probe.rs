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
fn canonical_path_resolves_segments_and_missing_path_reports_error() {
    let directory = tempfile::tempdir().expect("test directory");
    let repository = directory.path().join("repository");
    std::fs::create_dir(&repository).expect("repository directory");
    let selected = repository.canonicalize().expect("canonical path");
    let requested = directory.path().join(".").join("repository");
    let canonical = workspace_runtime::path_probe::canonicalize_repository_path(
        requested.to_str().expect("requested path"),
    )
    .expect("resolved path");
    assert_eq!(canonical, selected.to_str().expect("canonical path text"));

    let missing = directory.path().join("missing");
    let error = workspace_runtime::path_probe::canonicalize_repository_path(
        missing.to_str().expect("missing path"),
    )
    .expect_err("missing path must fail");
    assert_eq!(error.code(), "repo");
}

#[test]
fn picked_plain_directory_is_canonical_without_repository_admission() {
    let directory = tempfile::tempdir().expect("clone parent");
    let requested = directory.path().join(".");
    let canonical = workspace_runtime::path_probe::canonicalize_picked_directory(&requested)
        .expect("plain directory is selectable");
    assert_eq!(
        canonical,
        directory.path().canonicalize().expect("canonical parent").to_str().expect("UTF-8 parent")
    );
}

#[test]
fn picked_file_is_refused_as_clone_parent() {
    let file = tempfile::NamedTempFile::new().expect("selected file");
    let error = workspace_runtime::path_probe::canonicalize_picked_directory(file.path())
        .expect_err("clone parent must be a directory");
    assert_eq!(error.code(), "validation");
}

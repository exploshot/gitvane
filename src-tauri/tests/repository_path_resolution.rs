#[cfg(unix)]
#[tokio::test]
async fn resolves_symlink_and_parent_segments_to_the_selected_directory() {
    let directory = tempfile::tempdir().expect("test directory");
    let repository = directory.path().join("repository");
    let nested = directory.path().join("nested");
    let alias = directory.path().join("alias");
    std::fs::create_dir(&repository).expect("repository directory");
    std::fs::create_dir(&nested).expect("nested directory");
    std::os::unix::fs::symlink(&repository, &alias).expect("repository symlink");
    let selected = repository
        .canonicalize()
        .expect("selected repository path")
        .to_string_lossy()
        .into_owned();

    for expected in [alias, nested.join("..").join("repository")] {
        let resolved =
            ngg::ipc::canonicalize_repository_path(expected.to_string_lossy().into_owned())
                .await
                .expect("canonical repository path");
        assert_eq!(resolved, selected);
    }
}

use ngg::{
    error::IpcErrorCode,
    ipc::{get_repository_status, list_branches},
};

#[tokio::test]
async fn rejects_a_missing_directory_with_a_typed_error() {
    let root = tempfile::tempdir().expect("temporary directory");
    assert!(root.path().is_dir());
    let missing = root.path().join("missing");
    let path = missing.to_str().expect("UTF-8 path").to_string();

    let error = list_branches(path).await.expect_err("missing directory must fail");

    assert!(matches!(error.code, IpcErrorCode::Repo));
}

#[tokio::test]
async fn rejects_a_file_with_a_typed_validation_error() {
    let file = tempfile::NamedTempFile::new().expect("temporary file");
    assert!(file.path().is_file());
    let path = file.path().to_str().expect("UTF-8 path").to_string();

    let error = get_repository_status(path).await.expect_err("a file cannot be a repository");

    assert!(matches!(error.code, IpcErrorCode::Validation));
}

#[tokio::test]
async fn rejects_an_existing_directory_without_a_git_repository() {
    let root = tempfile::tempdir().expect("temporary directory");
    assert!(root.path().is_dir());
    let path = root.path().to_str().expect("UTF-8 path").to_string();

    let error = list_branches(path).await.expect_err("a directory without Git must fail");

    assert!(matches!(error.code, IpcErrorCode::Repo));
}

#[tokio::test]
async fn rejects_an_empty_path_without_using_the_current_directory() {
    let error = get_repository_status(String::new()).await.expect_err("empty path must fail");

    assert!(matches!(error.code, IpcErrorCode::Repo));
}

use ngg::{
    error::{IpcError, IpcErrorCode},
    ipc::dispatch::run_repository_read,
};
use shared_types::{BranchRef, RepositoryStatus};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};

async fn read(repo_path: String, operation: ReadOperation) -> Result<ReadResult, IpcError> {
    run_repository_read(None, repo_path, operation, ReadServices::default(), None).await
}

async fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    Ok(read(repo_path, ReadOperation::Branches {}).await?.into_branches()?)
}

async fn get_repository_status(repo_path: String) -> Result<RepositoryStatus, IpcError> {
    Ok(read(repo_path, ReadOperation::Status {}).await?.into_status()?)
}

fn opaque_refusal() -> IpcError {
    IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None })
}

#[tokio::test]
async fn a_missing_directory_is_refused_by_the_dispatch_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    assert!(root.path().is_dir());
    let missing = root.path().join("missing");
    let path = missing.to_str().expect("UTF-8 path").to_string();

    let error = list_branches(path).await.expect_err("missing directory must fail");

    assert_eq!(error.code, IpcErrorCode::RepositoryPathUnavailable);
    assert!(error.message.contains(&missing.display().to_string()));
}

#[tokio::test]
async fn a_regular_file_is_refused_by_the_dispatch_path() {
    let file = tempfile::NamedTempFile::new().expect("temporary file");
    assert!(file.path().is_file());
    let path = file.path().to_str().expect("UTF-8 path").to_string();

    let error = get_repository_status(path).await.expect_err("a file cannot be a repository");

    assert_eq!(error, opaque_refusal());
}

#[tokio::test]
async fn an_unenrolled_directory_is_refused_by_the_dispatch_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    assert!(root.path().is_dir());
    let path = root.path().to_str().expect("UTF-8 path").to_string();

    let error = list_branches(path).await.expect_err("an unenrolled directory must fail");

    assert_eq!(error, opaque_refusal());
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    assert!(error.message.contains("not open in this session"));
    assert!(!error.message.contains("No such file or directory"));
}

#[tokio::test]
async fn an_empty_path_is_refused_before_the_filesystem_is_touched() {
    let error = get_repository_status(String::new()).await.expect_err("empty path must fail");

    assert!(matches!(error.code, IpcErrorCode::RepositoryUriInvalid));
}

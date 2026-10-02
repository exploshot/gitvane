use crate::common;
use ngg::error::IpcError;
use ngg::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, repository_identity_from_directory,
    run_repository_mutation,
};
use workspace_runtime::mutations::MutationOperation;

async fn stage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    let operation = MutationOperation::StageFile { path };
    let staged = run_repository_mutation(None, repo_path, operation, None).await?;
    Ok(staged.into_stage_file()?)
}

const ISOLATED_TEST: &str =
    "desktop_workers_uninitialized::ordinary_mutation_requires_explicit_owner_initialization";

#[tokio::test]
async fn ordinary_mutation_requires_explicit_owner_initialization() {
    if common::delegated_to_isolated_process(ISOLATED_TEST) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("git").arg("init").arg(root.path()).output().unwrap();
    assert!(output.status.success());
    std::fs::write(root.path().join("file.txt"), "fixture\n").unwrap();
    grant_repository_to_scope(
        repository_identity_from_directory(root.path()).unwrap(),
        root.path(),
        GrantSource::UserDialog,
    )
    .unwrap();
    let error =
        stage_file(root.path().to_str().unwrap().into(), "file.txt".into()).await.unwrap_err();
    assert_eq!(
        error,
        ngg::error::IpcError::from(shared_errors::Error::Validation {
            reason: "desktop worker authority is not initialized".into()
        })
    );
    assert!(!root.path().join(".git/index").exists());
    let owner = ngg::desktop_workers::initialize().unwrap();
    let leases = owner.leases();
    assert!(ngg::desktop_workers::initialize().is_err());
    assert!(std::sync::Arc::ptr_eq(&leases, &owner.leases()));
    stage_file(root.path().to_str().unwrap().into(), "file.txt".into()).await.unwrap();
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root.path())
        .args(["ls-files"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "file.txt\n");
}

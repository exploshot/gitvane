mod common;
use std::process::Command;

use ngg::ipc::{
    amend_commit, create_branch, create_commit, delete_branch, list_remotes, stage_file,
};
use shared_types::{BranchCreateRequest, BranchDeleteRequest, CommitRequest, Signature};

fn git(path: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn enroll(path: &std::path::Path) {
    common::initialize_desktop_workers();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(path).unwrap();
    ngg::ipc::dispatch::grant_repository_identity(
        identity,
        path,
        ngg::ipc::dispatch::GrantSource::UserDialog,
    )
    .unwrap();
}

#[tokio::test]
async fn desktop_commands_stage_commit_amend_and_manage_a_branch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_owned();
    std::fs::write(path.join("file.txt"), "first\n").unwrap();
    stage_file(repo_path.clone(), "file.txt".into()).await.unwrap();
    let request = CommitRequest {
        message: "desktop commit".into(),
        author: Signature {
            name: "Reviewer".into(),
            email: "review@example.test".into(),
            timestamp: 1_700_000_000,
            offset_minutes: 0,
        },
    };
    let committed = create_commit(repo_path.clone(), request.clone()).await.unwrap();
    assert_eq!(git(path, &["rev-parse", "HEAD"]), committed.commit_oid);
    std::fs::write(path.join("file.txt"), "second\n").unwrap();
    stage_file(repo_path.clone(), "file.txt".into()).await.unwrap();
    let amended = amend_commit(repo_path.clone(), request).await.unwrap();
    assert_ne!(committed.commit_oid, amended.commit_oid);
    assert_eq!(git(path, &["show", "HEAD:file.txt"]), "second");
    create_branch(
        repo_path.clone(),
        BranchCreateRequest {
            branch_name: "topic".into(),
            start_point: amended.commit_oid.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(git(path, &["rev-parse", "refs/heads/topic"]), amended.commit_oid);
    delete_branch(repo_path.clone(), BranchDeleteRequest { branch_name: "topic".into() })
        .await
        .unwrap();
    assert_eq!(git(path, &["branch", "--list", "topic"]), "");
    git(path, &["remote", "add", "origin", "https://example.test/team/repo.git"]);
    let remotes = list_remotes(repo_path).await.unwrap();
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, "origin");
}

#[tokio::test]
async fn invalid_repository_and_unsafe_branch_input_return_typed_errors() {
    let error = create_branch(
        String::new(),
        BranchCreateRequest { branch_name: "bad".into(), start_point: "HEAD".into() },
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, ngg::error::IpcErrorCode::RepositoryUriInvalid));
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init", "-b", "main"]);
    enroll(directory.path());
    let error = delete_branch(
        directory.path().to_str().unwrap().into(),
        BranchDeleteRequest { branch_name: "../HEAD".into() },
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, ngg::error::IpcErrorCode::Validation));
}

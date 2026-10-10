use crate::common;
use std::process::Command;

use ngg::error::IpcError;
use ngg::ipc::dispatch::{run_repository_mutation, run_repository_read};
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, CommitOutcome, CommitRequest, MessageAvailability,
    MessageUnavailableReason, RemoteEntry, Signature,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadServices};

#[test]
fn message_insights_missing_repository_is_typed_unavailable() {
    let error = IpcError::repository_path_unavailable("repository missing");
    let report = ngg::ipc::unavailable_message_insights(error).expect("unavailable report");
    assert_eq!(report.availability, MessageAvailability::Unavailable);
    assert_eq!(report.unavailable_reason, Some(MessageUnavailableReason::Repository));
    assert_eq!(report.sampled_commits, 0);
    assert_eq!(report.suggested_type, None);
}

async fn mutate(
    repo_path: String,
    operation: MutationOperation,
) -> Result<MutationResult, IpcError> {
    run_repository_mutation(None, repo_path, operation, None).await
}

async fn stage_file(repo_path: String, path: String) -> Result<(), IpcError> {
    let operation = MutationOperation::StageFile { path };
    Ok(mutate(repo_path, operation).await?.into_stage_file()?)
}

async fn create_commit(
    repo_path: String,
    request: CommitRequest,
) -> Result<CommitOutcome, IpcError> {
    let operation = MutationOperation::CreateCommit { request };
    Ok(mutate(repo_path, operation).await?.into_create_commit()?)
}

async fn amend_commit(
    repo_path: String,
    request: CommitRequest,
) -> Result<CommitOutcome, IpcError> {
    let operation = MutationOperation::AmendCommit { request };
    Ok(mutate(repo_path, operation).await?.into_amend_commit()?)
}

async fn create_branch(repo_path: String, request: BranchCreateRequest) -> Result<(), IpcError> {
    let operation = MutationOperation::CreateBranch { request };
    Ok(mutate(repo_path, operation).await?.into_create_branch()?)
}

async fn delete_branch(repo_path: String, request: BranchDeleteRequest) -> Result<(), IpcError> {
    let operation = MutationOperation::DeleteBranch { request };
    Ok(mutate(repo_path, operation).await?.into_delete_branch()?)
}

#[tokio::test]
async fn context_menu_delete_uses_inspected_merge_state_and_existing_ipc_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    git(path, &["init", "-b", "main"]);
    git(path, &["config", "user.name", "Fixture"]);
    git(path, &["config", "user.email", "fixture@example.test"]);
    std::fs::write(path.join("file.txt"), "initial\n").unwrap();
    git(path, &["add", "file.txt"]);
    git(path, &["commit", "-m", "initial"]);
    git(path, &["branch", "merged"]);
    git(path, &["checkout", "-b", "topic"]);
    std::fs::write(path.join("file.txt"), "topic\n").unwrap();
    git(path, &["commit", "-am", "topic"]);
    let topic_oid = git(path, &["rev-parse", "HEAD"]);
    git(path, &["checkout", "main"]);
    enroll(path);
    let repo_path = path.to_str().unwrap().to_owned();
    let read = run_repository_read(
        None,
        repo_path.clone(),
        ReadOperation::ContextTarget {
            commit_oid: topic_oid.clone(),
            branch_name: Some("topic".into()),
        },
        ReadServices::default(),
        None,
    )
    .await
    .unwrap()
    .into_context_target()
    .unwrap();
    assert_eq!(read.branch_merged, Some(false));
    assert_eq!(read.branch_checked_out, Some(false));
    assert!(!read.rewrite_reachable);
    let refused = delete_branch(
        repo_path.clone(),
        BranchDeleteRequest { branch_name: "topic".into(), force: false, expected_tip_oid: None },
    )
    .await;
    assert!(refused.is_err());
    assert_eq!(git(path, &["rev-parse", "refs/heads/topic"]), topic_oid);
    delete_branch(
        repo_path.clone(),
        BranchDeleteRequest { branch_name: "topic".into(), force: true, expected_tip_oid: None },
    )
    .await
    .unwrap();
    assert!(
        git2::Repository::open(path)
            .unwrap()
            .find_branch("topic", git2::BranchType::Local)
            .is_err()
    );
    let merged_oid = git(path, &["rev-parse", "refs/heads/merged"]);
    let merged = run_repository_read(
        None,
        repo_path.clone(),
        ReadOperation::ContextTarget { commit_oid: merged_oid, branch_name: Some("merged".into()) },
        ReadServices::default(),
        None,
    )
    .await
    .unwrap()
    .into_context_target()
    .unwrap();
    assert_eq!(merged.branch_merged, Some(true));
    delete_branch(
        repo_path,
        BranchDeleteRequest { branch_name: "merged".into(), force: false, expected_tip_oid: None },
    )
    .await
    .unwrap();
}

async fn list_remotes(repo_path: String) -> Result<Vec<RemoteEntry>, IpcError> {
    let operation = ReadOperation::Remotes {};
    let read = run_repository_read(None, repo_path, operation, ReadServices::default(), None);
    Ok(read.await?.into_list_remotes()?)
}

fn git(path: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn enroll(path: &std::path::Path) {
    common::initialize_desktop_workers();
    let identity = ngg::ipc::dispatch::repository_identity_from_directory(path).unwrap();
    ngg::ipc::dispatch::grant_repository_to_scope(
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
        author_date: None,
        committer_date: None,
        no_verify: false,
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
    delete_branch(
        repo_path.clone(),
        BranchDeleteRequest { branch_name: "topic".into(), force: false, expected_tip_oid: None },
    )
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
        BranchDeleteRequest { branch_name: "../HEAD".into(), force: false, expected_tip_oid: None },
    )
    .await
    .unwrap_err();
    assert!(matches!(error.code, ngg::error::IpcErrorCode::Validation));
}

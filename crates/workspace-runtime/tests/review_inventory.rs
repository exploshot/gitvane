use git_engine::{CredentialRequest, CredentialSource, GitCredential, missing_review_commits};
use git_fixtures::commit_worktree as commit;
use git2::Repository;
use shared_errors::{Error, ReviewCaptureRejection};
use std::fs;
use workspace_runtime::review_inventory::{
    ReviewCommitFetchOutcome, ReviewInventoryFence, ReviewInventorySelection,
    ReviewInventorySnapshot, fetch_review_commits_from, select_review_inventory,
};

const CHANGE_REQUEST_HEAD_REF: &str = "refs/pull/7/head";
const INVENTORY_FILE_COUNT: usize = 3_145;

struct DenyCredentials;

impl CredentialSource for DenyCredentials {
    fn credential(&self, _request: &CredentialRequest) -> shared_errors::Result<GitCredential> {
        Err(Error::Validation { reason: "local fixture must not ask for credentials".to_owned() })
    }
}

fn fixture(file_count: usize) -> (tempfile::TempDir, ReviewInventoryFence) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = Repository::init(directory.path()).expect("repository");
    for index in 0..file_count {
        fs::write(directory.path().join(format!("file-{index:04}.txt")), "before\n")
            .expect("write base file");
    }
    let base = commit(&repository, "base");
    for index in 0..file_count {
        fs::write(directory.path().join(format!("file-{index:04}.txt")), "after\n")
            .expect("write head file");
    }
    let head = commit(&repository, "head");
    let snapshot = ReviewInventorySnapshot {
        repository_id: "42".to_owned(),
        target_ref: "main".to_owned(),
        target_tip: base.clone(),
        head_oid: head,
    };
    let fence = ReviewInventoryFence {
        base_oid: base,
        before: snapshot.clone(),
        after: snapshot,
        provider_complete: false,
    };
    (directory, fence)
}

#[test]
fn linked_repository_completes_a_github_ceiling_inventory() {
    let (directory, fence) = fixture(INVENTORY_FILE_COUNT);
    let path = directory.path().to_str().expect("path is UTF-8");
    let selected = select_review_inventory(&fence, Some(path)).expect("local inventory");
    assert_eq!(selected, ReviewInventorySelection::Local);
}

#[test]
fn incomplete_provider_inventory_requires_a_linked_repository() {
    let (_directory, fence) = fixture(1);
    assert!(matches!(
        select_review_inventory(&fence, None),
        Err(Error::ReviewCapture { reason: ReviewCaptureRejection::LocalRepositoryRequired })
    ));
}

#[test]
fn complete_provider_inventory_survives_an_unavailable_linked_repository() {
    let (_directory, mut fence) = fixture(1);
    fence.provider_complete = true;
    assert_eq!(
        select_review_inventory(&fence, Some("/missing-linked-repository"))
            .expect("complete provider inventory"),
        ReviewInventorySelection::Provider
    );
}

#[test]
fn complete_provider_inventory_rejects_a_malformed_commit_pair() {
    let (_directory, mut fence) = fixture(1);
    fence.provider_complete = true;
    fence.base_oid = "invalid".to_owned();
    assert!(matches!(
        select_review_inventory(&fence, Some("/missing-linked-repository")),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn review_start_fetches_a_remote_only_head_then_diffs_locally() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let source_path = directory.path().join("source");
    let linked_path = directory.path().join("linked");
    let source = Repository::init(&source_path).expect("source repository");
    fs::write(source_path.join("file.txt"), "before\n").expect("base file");
    let base = commit(&source, "base");
    let linked = Repository::clone(source_path.to_str().expect("source path"), &linked_path)
        .expect("linked repository");
    fs::write(source_path.join("file.txt"), "after\n").expect("head file");
    let head = commit(&source, "head");
    let source_ref = CHANGE_REQUEST_HEAD_REF.to_owned();
    source
        .reference(
            &source_ref,
            git2::Oid::from_str(&head).expect("head oid"),
            true,
            "change request head",
        )
        .expect("change request head ref");
    let path = linked.workdir().expect("linked workdir").to_str().expect("linked path");
    let snapshot = ReviewInventorySnapshot {
        repository_id: "42".to_owned(),
        target_ref: source_ref.clone(),
        target_tip: base.clone(),
        head_oid: head.clone(),
    };
    let fence = ReviewInventoryFence {
        base_oid: base.clone(),
        before: snapshot.clone(),
        after: snapshot,
        provider_complete: true,
    };
    assert_eq!(
        select_review_inventory(&fence, Some(path)).expect("provider before fetch"),
        ReviewInventorySelection::Provider
    );
    let outcome =
        fetch_review_commits_from(path, "origin", &[(source_ref, head.clone())], &DenyCredentials)
            .expect("fetch remote-only head");
    assert_eq!(outcome, ReviewCommitFetchOutcome::Fetched);
    assert!(missing_review_commits(path, &[head]).expect("probe").is_empty());
    assert_eq!(
        select_review_inventory(&fence, Some(path)).expect("local inventory"),
        ReviewInventorySelection::Local
    );
}

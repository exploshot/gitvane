use std::fs;

use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, ReviewCommitFetch,
    fetch_missing_review_commits, missing_review_commits,
};
use git2::{IndexAddOption, Repository, Signature};
use shared_errors::{Error, ReviewCaptureRejection};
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

fn commit(repository: &Repository, message: &str) -> String {
    let mut index = repository.index().expect("open index");
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage files");
    index.write().expect("write index");
    let tree = repository.find_tree(index.write_tree().expect("write tree")).expect("find tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.target())
        .map(|oid| repository.find_commit(oid).expect("parent"));
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &parents)
        .expect("commit")
        .to_string()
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
    crate::pr_flow_insights::assert_merged_closed_and_open_prs_have_distinct_duration_and_size_samples();
    crate::pr_flow_insights::assert_missing_review_and_size_facts_do_not_become_zero_measurements();
    crate::pr_flow_insights::assert_oversized_diff_is_counted_as_large_without_line_totals();
}

#[test]
fn unreadable_linked_base_requests_complete_provider_inventory() {
    let (directory, mut fence) = fixture(1);
    let path = directory.path().to_str().expect("linked path");
    let (prefix, suffix) = fence.base_oid.split_at(2);
    let object = directory.path().join(".git/objects").join(prefix).join(suffix);
    assert!(object.is_file());
    fs::remove_file(&object).expect("remove linked base object");
    fs::write(object, b"invalid commit object").expect("corrupt linked base");
    assert!(
        git_engine::RevisionBlobSource::open(path)
            .and_then(|source| source.has_commit(&fence.before.head_oid))
            .expect("linked head remains readable")
    );
    assert!(matches!(
        select_review_inventory(&fence, Some(path)),
        Err(Error::ReviewCapture { reason: ReviewCaptureRejection::LocalComparisonUnavailable })
    ));
    fence.provider_complete = true;
    assert_eq!(
        select_review_inventory(&fence, Some(path)).expect("complete provider inventory"),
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
fn moving_comparison_fence_is_refused() {
    let (directory, mut fence) = fixture(1);
    fence.after.head_oid = fence.before.target_tip.clone();
    assert!(matches!(
        select_review_inventory(&fence, directory.path().to_str()),
        Err(Error::ReviewCapture { reason: ReviewCaptureRejection::FenceChangedDuringCapture })
    ));
}

#[test]
fn missing_linked_head_can_be_fetched_before_local_inventory_selection() {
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
    let source_ref = source.head().expect("source head").name().expect("source ref").to_owned();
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
        provider_complete: false,
    };
    assert_eq!(
        missing_review_commits(path, &[base.clone(), head.clone()]).expect("probe"),
        vec![head.clone()]
    );
    assert!(matches!(
        select_review_inventory(&fence, Some(path)),
        Err(Error::ReviewCapture { reason: ReviewCaptureRejection::LocalComparisonUnavailable })
    ));
    let outstanding = fetch_missing_review_commits(
        path,
        &ReviewCommitFetch {
            remote_name: "origin".to_owned(),
            source_ref,
            commit_oids: vec![base, head],
        },
        &DenyCredentials,
    )
    .expect("fetch missing head");
    assert!(outstanding.is_empty());
    assert_eq!(
        select_review_inventory(&fence, Some(path)).expect("complete local inventory"),
        ReviewInventorySelection::Local
    );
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

#[test]
fn review_start_fetches_a_missing_base_outside_the_head_history() {
    for head_already_local in [false, true] {
        let directory = tempfile::tempdir().expect("fixture directory");
        let source_path = directory.path().join("source");
        let linked_path = directory.path().join("linked");
        let source = Repository::init(&source_path).expect("source repository");
        fs::write(source_path.join("file.txt"), "before\n").expect("initial file");
        let ancestor = commit(&source, "ancestor");
        let linked = Repository::clone(source_path.to_str().expect("source path"), &linked_path)
            .expect("linked repository");
        fs::write(source_path.join("file.txt"), "head\n").expect("head file");
        let head = commit(&source, "head");
        source
            .reference(
                CHANGE_REQUEST_HEAD_REF,
                git2::Oid::from_str(&head).expect("head oid"),
                false,
                "review head",
            )
            .expect("review head ref");
        let path = linked.workdir().expect("linked workdir").to_str().expect("linked path");
        if head_already_local {
            fetch_missing_review_commits(
                path,
                &ReviewCommitFetch {
                    remote_name: "origin".to_owned(),
                    source_ref: CHANGE_REQUEST_HEAD_REF.to_owned(),
                    commit_oids: vec![head.clone()],
                },
                &DenyCredentials,
            )
            .expect("preload linked head");
            source
                .find_reference(CHANGE_REQUEST_HEAD_REF)
                .expect("head ref")
                .delete()
                .expect("delete head ref");
        }
        source
            .set_head_detached(git2::Oid::from_str(&ancestor).expect("ancestor oid"))
            .expect("diverge base history");
        fs::write(source_path.join("file.txt"), "base\n").expect("base file");
        let base = commit(&source, "base");
        let base_ref = "refs/heads/review-base";
        source
            .reference(base_ref, git2::Oid::from_str(&base).expect("base oid"), false, "base")
            .expect("base ref");
        let commits = [head, base];
        let expected_missing = if head_already_local { &commits[1..] } else { &commits[..] };
        assert_eq!(
            missing_review_commits(path, &commits).expect("missing commits"),
            expected_missing
        );
        assert_eq!(
            fetch_review_commits_from(
                path,
                "origin",
                &[
                    (CHANGE_REQUEST_HEAD_REF.to_owned(), commits[0].clone()),
                    (base_ref.to_owned(), commits[1].clone()),
                ],
                &DenyCredentials,
            )
            .expect("head and divergent base fetched"),
            ReviewCommitFetchOutcome::Fetched
        );
        let files =
            workspace_runtime::review_inventory::local_review_files(path, &commits[1], &commits[0])
                .expect("local file inventory");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "file.txt");
    }
}

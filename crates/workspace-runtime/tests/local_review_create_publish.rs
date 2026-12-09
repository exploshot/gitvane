use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use shared_errors::Error;
use shared_types::{
    CreateLocalPullRequestRequest, LocalCommitOid, LocalPullRequestCreateOutcome,
    LocalPullRequestId, LocalPullRequestProjection, LocalPullRequestRevisionOid,
    LocalPullRequestSource,
};
use workspace_runtime::local_review_quality::create_with_publish;

struct Fixture {
    root: tempfile::TempDir,
    base: String,
    head: String,
}

fn commit_file(repository: &git2::Repository, name: &str, parents: &[&git2::Commit]) -> git2::Oid {
    std::fs::write(repository.workdir().expect("workdir").join(name), name).expect("file written");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new(name)).expect("staged");
    index.write().expect("index written");
    let tree = repository.find_tree(index.write_tree().expect("tree")).expect("tree found");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    repository.commit(Some("HEAD"), &signature, &signature, name, &tree, parents).expect("commit")
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("fixture directory");
    let repository = git2::Repository::init(root.path()).expect("repository");
    let base = commit_file(&repository, "base", &[]);
    let base_commit = repository.find_commit(base).expect("base commit");
    let head = commit_file(&repository, "head", &[&base_commit]);
    Fixture { root, base: base.to_string(), head: head.to_string() }
}

fn request(fixture: &Fixture) -> CreateLocalPullRequestRequest {
    CreateLocalPullRequestRequest {
        repository_path: fixture.root.path().to_str().expect("UTF-8 path").to_owned(),
        id: LocalPullRequestId::new("review-1"),
        title: "Review".to_owned(),
        base: LocalPullRequestSource::Commit { oid: LocalCommitOid::new(fixture.base.clone()) },
        head: LocalPullRequestSource::Commit { oid: LocalCommitOid::new(fixture.head.clone()) },
    }
}

#[tokio::test]
async fn create_reports_the_projection_returned_by_the_publish_step() {
    let fixture = fixture();
    let published = AtomicUsize::new(0);
    let pending = LocalPullRequestProjection::RebuildPending {
        authoritative_revision_oid: LocalPullRequestRevisionOid::new("authoritative"),
    };
    let outcome = create_with_publish(
        fixture.root.path(),
        request(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |record| {
            published.fetch_add(1, Ordering::SeqCst);
            assert_eq!(record.base_oid.as_str(), fixture.base);
            assert_eq!(record.head_oid.as_str(), fixture.head);
            let projection = pending.clone();
            async move { Ok(projection) }
        },
    )
    .await
    .expect("create succeeds");
    let LocalPullRequestCreateOutcome::Created { record, projection } = outcome else {
        panic!("pull request was refused");
    };
    assert_eq!(published.load(Ordering::SeqCst), 1);
    assert_eq!(projection, pending);
    assert_eq!(record.id.as_str(), "review-1");
}

#[tokio::test]
async fn create_surfaces_a_publish_failure_after_the_reference_is_written() {
    let fixture = fixture();
    let outcome = create_with_publish(
        fixture.root.path(),
        request(&fixture),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |_| async { Err(Error::Validation { reason: "publish refused".to_owned() }) },
    )
    .await;
    assert!(matches!(outcome, Err(Error::Validation { .. })));
    let repository = git2::Repository::open(fixture.root.path()).expect("repository reopened");
    let reference = format!("{}review-1", git_engine::LOCAL_PULL_REQUEST_REF_PREFIX);
    assert!(repository.find_reference(&reference).is_ok());
}

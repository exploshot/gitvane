use shared_errors::Error;
use shared_types::{
    CreateLocalPullRequestRequest, LocalCommitOid, LocalPullRequestId, LocalPullRequestSource,
};
use workspace_runtime::local_review_quality::create_with_publish;

struct Fixture {
    root: tempfile::TempDir,
    base: String,
    head: String,
}

fn commit_file(repository: &git2::Repository, name: &str, parents: &[&git2::Commit]) -> git2::Oid {
    git_fixtures::write_and_stage(repository, name, name);
    let signature = git_fixtures::signature("fixture", "fixture@example.test");
    let parents: Vec<_> = parents.iter().map(|parent| parent.id()).collect();
    git_fixtures::commit_staged_to(repository, Some("HEAD"), &parents, name, &signature)
}

fn fixture() -> Fixture {
    let (root, repository) = git_fixtures::repository();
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

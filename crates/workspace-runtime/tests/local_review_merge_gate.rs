use std::cell::Cell;

use git2::{Oid, Repository, Signature, Time};
use shared_types::{
    CreateLocalReviewThreadRequest, DiffSide, LocalCheckResult, LocalCheckRun, LocalCheckStatus,
    LocalCheckVerdict, LocalCommitOid, LocalMergeRefusal, LocalMergeStrategy,
    LocalPullRequestId as SharedLocalPullRequestId, LocalPullRequestRevisionOid,
    LocalRepositoryIdentity, LocalReviewAuthor, MergeLocalPullRequestOutcome,
    MergeLocalPullRequestRequest,
};
use tempfile::TempDir;
use workspace_runtime::local_review_threads::ReviewThreads;

const FILE: &str = "fixture.txt";
const MODE: i32 = 0o100644;
const ID: &str = "review-1";
const TARGET: &str = "refs/heads/main";
const THREAD_ID: &str = "late-thread";
const COMMENT_ID: &str = "late-comment";

struct Fixture {
    _directory: TempDir,
    path: String,
    store: store::SqlStore,
    base: Oid,
    head: Oid,
    revision_oid: String,
}

fn commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    let blob = repository.blob(content.as_bytes()).expect("blob");
    let mut builder = repository.treebuilder(None).expect("builder");
    builder.insert(FILE, blob, MODE).expect("entry");
    let tree = repository.find_tree(builder.write().expect("tree id")).expect("tree");
    let parents =
        parent.map(|oid| vec![repository.find_commit(oid).expect("parent")]).unwrap_or_default();
    let references = parents.iter().collect::<Vec<_>>();
    let signature =
        Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).expect("signature");
    repository.commit(None, &signature, &signature, "fixture", &tree, &references).expect("commit")
}

async fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("directory");
    let repository_path = directory.path().join("repository");
    let repository = Repository::init(&repository_path).expect("repository");
    let base = commit(&repository, None, "keep\nold\nbase-tail\n");
    let head = commit(&repository, Some(base), "keep\nnew\nhead-tail\n");
    repository.reference(TARGET, base, true, "target").expect("target");
    repository.set_head_detached(base).expect("detach");
    let path = repository_path.to_str().expect("path").to_owned();
    let created = git_engine::create_local_pull_request(
        &path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(ID).expect("id"),
            title: "review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create");
    let git_engine::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("local PR refused");
    };
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let common = git_engine::repository_identity(&path).expect("common");
    store
        .record_local_check_run(
            LocalRepositoryIdentity::new(common.to_str().expect("common path")),
            SharedLocalPullRequestId::new(ID),
            LocalCheckRun {
                head_oid: LocalCommitOid::new(head.to_string()),
                started_at: 3,
                finished_at: 4,
                checks: vec![LocalCheckResult {
                    name: "unit".to_owned(),
                    status: LocalCheckStatus::Passed,
                    output_excerpt: String::new(),
                }],
                verdict: LocalCheckVerdict::Green,
            },
        )
        .await
        .expect("checks");
    Fixture { _directory: directory, path, store, base, head, revision_oid: record.revision_oid }
}

fn open_thread(fixture: &Fixture) {
    let id = git_engine::LocalPullRequestId::parse(ID).expect("id");
    let outcome = ReviewThreads::open(&fixture.store, &fixture.path, &id)
        .expect("open")
        .create(&CreateLocalReviewThreadRequest {
            repository_path: fixture.path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(fixture.revision_oid.clone()),
            thread_id: THREAD_ID.to_owned(),
            comment_id: COMMENT_ID.to_owned(),
            author: LocalReviewAuthor::Human,
            body: "late".to_owned(),
            created_at: 5,
            file_path: FILE.to_owned(),
            side: DiffSide::New,
            line: 2,
        })
        .expect("create");
    assert!(matches!(outcome, shared_types::LocalReviewThreadMutationOutcome::Updated { .. }));
}

async fn merge_opening_thread_at(
    fixture: &Fixture,
    opening_call: usize,
) -> MergeLocalPullRequestOutcome {
    let common = git_engine::repository_identity(&fixture.path).expect("common");
    let calls = Cell::new(0);
    workspace_runtime::local_review_quality::merge_on_target_with_checkpoint(
        std::path::Path::new(&fixture.path),
        &common,
        &fixture.store,
        MergeLocalPullRequestRequest {
            repository_path: fixture.path.clone(),
            id: SharedLocalPullRequestId::new(ID),
            strategy: LocalMergeStrategy::Merge,
            expected_head_oid: LocalCommitOid::new(fixture.head.to_string()),
            expected_base_oid: LocalCommitOid::new(fixture.base.to_string()),
            target_branch: TARGET.to_owned(),
            squash_message: None,
        },
        &fixture.base.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || {
            calls.set(calls.get() + 1);
            if calls.get() == opening_call {
                open_thread(fixture);
            }
            Ok(())
        },
    )
    .await
    .expect("merge")
}

async fn assert_refused_without_moving_target(fixture: &Fixture, opening_call: usize) {
    let outcome = merge_opening_thread_at(fixture, opening_call).await;
    assert!(matches!(
        outcome,
        MergeLocalPullRequestOutcome::Refused {
            reason: LocalMergeRefusal::UnresolvedThreads { count: 1 }
        }
    ));
    let repository = Repository::open(&fixture.path).expect("repository");
    assert_eq!(repository.refname_to_id(TARGET).expect("target"), fixture.base);
}

#[tokio::test]
async fn thread_created_after_the_gate_read_refuses_the_merge() {
    let fixture = fixture().await;
    assert_refused_without_moving_target(&fixture, 1).await;
}

#[tokio::test]
async fn thread_created_after_the_engine_prepared_the_merge_refuses_it() {
    let fixture = fixture().await;
    assert_refused_without_moving_target(&fixture, 2).await;
}

#[tokio::test]
async fn merge_without_a_late_thread_still_lands() {
    let fixture = fixture().await;
    let outcome = merge_opening_thread_at(&fixture, usize::MAX).await;
    assert!(matches!(outcome, MergeLocalPullRequestOutcome::Merged { .. }));
}

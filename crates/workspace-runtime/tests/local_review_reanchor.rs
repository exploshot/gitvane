use git2::{Oid, Repository, Signature, Time};
use shared_types::{
    CreateLocalReviewThreadRequest, DiffSide, LocalPullRequestId as SharedLocalPullRequestId,
    LocalPullRequestRevisionOid, LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewThread,
};
use tempfile::TempDir;
use workspace_runtime::local_review_threads::ReviewThreads;

const FILE: &str = "fixture.txt";
const MODE: i32 = 0o100644;
const ID: &str = "review-1";
const THREAD_ID: &str = "thread";
const COMMENT_ID: &str = "comment";
const BASE_CONTENT: &str = "base\n";
const FIRST_CONTENT: &str = "a\nb\nc\nd\n";
const THREAD_LINE: u32 = 3;

struct Fixture {
    _directory: TempDir,
    path: String,
    store: store::SqlStore,
    repository: Repository,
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

fn engine_id() -> git_engine::LocalPullRequestId {
    git_engine::LocalPullRequestId::parse(ID).expect("id")
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("directory");
    let repository_path = directory.path().join("repository");
    let repository = Repository::init(&repository_path).expect("repository");
    let base = commit(&repository, None, BASE_CONTENT);
    let head = commit(&repository, Some(base), FIRST_CONTENT);
    repository.set_head_detached(base).expect("detach");
    let path = repository_path.to_str().expect("path").to_owned();
    let created = git_engine::create_local_pull_request(
        &path,
        &git_engine::CreateLocalPullRequestRequest {
            id: engine_id(),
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
    Fixture {
        _directory: directory,
        path,
        store,
        repository,
        head,
        revision_oid: record.revision_oid,
    }
}

fn open(fixture: &Fixture) -> ReviewThreads<'_> {
    ReviewThreads::open(&fixture.store, &fixture.path, &engine_id()).expect("open")
}

fn open_thread(fixture: &Fixture) {
    let outcome = open(fixture)
        .create(&CreateLocalReviewThreadRequest {
            repository_path: fixture.path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(fixture.revision_oid.clone()),
            thread_id: THREAD_ID.to_owned(),
            comment_id: COMMENT_ID.to_owned(),
            author: LocalReviewAuthor::Human,
            body: "note".to_owned(),
            created_at: 5,
            file_path: FILE.to_owned(),
            side: DiffSide::New,
            line: THREAD_LINE,
        })
        .expect("create");
    assert!(matches!(outcome, shared_types::LocalReviewThreadMutationOutcome::Updated { .. }));
}

fn advance(fixture: &mut Fixture, content: &str) {
    let next = commit(&fixture.repository, Some(fixture.head), content);
    let advanced = git_engine::advance_local_pull_request_head(
        &fixture.path,
        &git_engine::AdvanceLocalPullRequestHeadRequest {
            id: engine_id(),
            expected_revision_oid: fixture.revision_oid.clone(),
            head: next.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance");
    let git_engine::AdvanceLocalPullRequestHeadOutcome::Advanced(record) = advanced else {
        panic!("advance refused");
    };
    fixture.head = next;
    fixture.revision_oid = record.revision_oid;
}

fn only_thread(fixture: &Fixture) -> LocalReviewThread {
    let mut threads = open(fixture).threads().expect("threads");
    assert_eq!(threads.len(), 1);
    threads.remove(0)
}

#[test]
fn newest_predecessor_anchor_is_the_reconcile_source() {
    let mut fixture = fixture();
    open_thread(&fixture);
    advance(&mut fixture, "z\na\nb\nc\nd\n");
    assert_eq!(only_thread(&fixture).anchor.line_start, THREAD_LINE + 1);
    advance(&mut fixture, "y\nz\na\nb\nc\nd\n");
    let thread = only_thread(&fixture);
    assert_eq!(thread.anchor.line_start, THREAD_LINE + 2);
    assert!(matches!(
        thread.anchor_outcome,
        LocalReviewAnchorOutcome::Moved { ref previous } if previous.line_start == THREAD_LINE + 1
    ));
}

#[test]
fn an_orphaned_predecessor_anchor_is_not_reattached_from_an_older_kept_one() {
    let mut fixture = fixture();
    open_thread(&fixture);
    advance(&mut fixture, "a\nb\nd\n");
    assert!(matches!(
        only_thread(&fixture).anchor_outcome,
        LocalReviewAnchorOutcome::Orphaned { .. }
    ));
    advance(&mut fixture, FIRST_CONTENT);
    assert!(matches!(
        only_thread(&fixture).anchor_outcome,
        LocalReviewAnchorOutcome::Orphaned { .. }
    ));
}

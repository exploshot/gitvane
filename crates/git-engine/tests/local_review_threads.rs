use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, CreateLocalReviewThreadRequest,
    LOCAL_PULL_REQUEST_REF_PREFIX, ListLocalReviewThreadsOutcome, LocalPullRequest,
    LocalPullRequestId, LocalReviewAnchorOutcome, LocalReviewAuthor,
    LocalReviewThreadMutationOutcome, LocalReviewThreadRefusal,
    MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES, MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD,
    MAX_LOCAL_REVIEW_THREADS, ReplyLocalReviewThreadRequest, SetLocalReviewThreadResolutionRequest,
    advance_local_pull_request_head, create_local_pull_request, create_local_review_thread,
    list_local_review_threads, reply_local_review_thread, set_local_review_thread_resolution,
};
use git2::{Oid, Repository, Signature, Time};
use shared_types::DiffSide;

const FILE_NAME: &str = "fixture.txt";
const FILE_MODE: i32 = 0o100644;
const ID: &str = "review-threads";
const METADATA_AUTHOR: &str = "GitVane";
const METADATA_EMAIL: &str = "local-pr@gitvane.invalid";
const METADATA_MESSAGE: &str = "GitVane Local PR metadata";

struct Fixture {
    _directory: tempfile::TempDir,
    repository: Repository,
    path: String,
    base: Oid,
    head: Oid,
}

impl Fixture {
    fn new() -> Self {
        Self::with_content("keep\nold\n", "keep\nnew\n")
    }

    fn with_content(base_content: &str, head_content: &str) -> Self {
        let directory = tempfile::tempdir().expect("directory");
        let repository = Repository::init(directory.path()).expect("repository");
        let base = commit(&repository, None, base_content, "base");
        let head = commit(&repository, Some(base), head_content, "head");
        let path = directory.path().to_str().expect("path").to_string();
        Self { _directory: directory, repository, path, base, head }
    }

    fn create(&self) -> LocalPullRequest {
        match create_local_pull_request(
            &self.path,
            &CreateLocalPullRequestRequest {
                id: LocalPullRequestId::parse(ID).expect("id"),
                title: "Thread fixture".to_string(),
                base: self.base.to_string(),
                head: self.head.to_string(),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("create")
        {
            CreateLocalPullRequestOutcome::Created(record) => record,
            other => panic!("expected created, got {other:?}"),
        }
    }
}

fn commit(repository: &Repository, parent: Option<Oid>, content: &str, message: &str) -> Oid {
    let blob = repository.blob(content.as_bytes()).expect("blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(FILE_NAME, blob, FILE_MODE).expect("tree entry");
    let tree = repository.find_tree(builder.write().expect("tree write")).expect("tree");
    let parents =
        parent.map(|oid| vec![repository.find_commit(oid).expect("parent")]).unwrap_or_default();
    let parent_refs = parents.iter().collect::<Vec<_>>();
    let signature =
        Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).expect("signature");
    repository.commit(None, &signature, &signature, message, &tree, &parent_refs).expect("commit")
}

fn create_thread(
    fixture: &Fixture,
    revision_oid: &str,
    thread_id: &str,
    line: u32,
) -> (LocalPullRequest, git_engine::LocalReviewThread) {
    let request = CreateLocalReviewThreadRequest {
        id: LocalPullRequestId::parse(ID).expect("id"),
        expected_revision_oid: revision_oid.to_string(),
        thread_id: thread_id.to_string(),
        comment_id: format!("comment-{thread_id}"),
        author: LocalReviewAuthor::Human,
        body: "review body".to_string(),
        created_at: 1,
        file_path: FILE_NAME.to_string(),
        side: DiffSide::New,
        line,
    };
    match create_local_review_thread(
        &fixture.path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create thread")
    {
        LocalReviewThreadMutationOutcome::Updated { pull_request, thread } => {
            (pull_request, *thread)
        }
        other => panic!("expected updated, got {other:?}"),
    }
}

fn install_schema_one_manifest(fixture: &Fixture) -> Oid {
    let manifest = format!(
        "{{\"schema_version\":1,\"id\":\"{ID}\",\"title\":\"Thread fixture\",\"state\":\"open\",\"base_oid\":\"{}\",\"head_oid\":\"{}\",\"revision\":0}}",
        fixture.base, fixture.head
    );
    let blob = fixture.repository.blob(manifest.as_bytes()).expect("manifest blob");
    let mut builder = fixture.repository.treebuilder(None).expect("metadata tree builder");
    builder.insert("manifest.json", blob, FILE_MODE).expect("manifest entry");
    let tree = fixture
        .repository
        .find_tree(builder.write().expect("metadata tree write"))
        .expect("metadata tree");
    let base = fixture.repository.find_commit(fixture.base).expect("base");
    let head = fixture.repository.find_commit(fixture.head).expect("head");
    let signature = Signature::new(METADATA_AUTHOR, METADATA_EMAIL, &Time::new(0, 0))
        .expect("metadata signature");
    let oid = fixture
        .repository
        .commit(None, &signature, &signature, METADATA_MESSAGE, &tree, &[&base, &head])
        .expect("metadata commit");
    fixture
        .repository
        .reference(
            &format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{ID}"),
            oid,
            false,
            "schema one fixture",
        )
        .expect("metadata ref");
    oid
}

#[test]
fn create_reply_resolve_and_list_round_trip_through_the_metadata_ref() {
    let fixture = Fixture::new();
    let initial = fixture.create();
    let (created, thread) = create_thread(&fixture, &initial.revision_oid, "thread-one", 2);
    assert_eq!(created.revision, initial.revision + 1);
    assert_eq!(thread.comments.len(), 1);

    let replied = match reply_local_review_thread(
        &fixture.path,
        &ReplyLocalReviewThreadRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            expected_revision_oid: created.revision_oid.clone(),
            thread_id: thread.id.clone(),
            comment_id: "comment-reply".to_string(),
            author: LocalReviewAuthor::Agent { name: "reviewer".to_string() },
            body: "reply".to_string(),
            created_at: 2,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("reply")
    {
        LocalReviewThreadMutationOutcome::Updated { pull_request, thread } => {
            assert_eq!(thread.comments.len(), 2);
            pull_request
        }
        other => panic!("expected reply, got {other:?}"),
    };
    let resolved = match set_local_review_thread_resolution(
        &fixture.path,
        &SetLocalReviewThreadResolutionRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            expected_revision_oid: replied.revision_oid,
            thread_id: thread.id,
            resolved: true,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("resolve")
    {
        LocalReviewThreadMutationOutcome::Updated { pull_request, thread } => {
            assert!(thread.resolved);
            pull_request
        }
        other => panic!("expected resolve, got {other:?}"),
    };
    match list_local_review_threads(
        &fixture.path,
        &LocalPullRequestId::parse(ID).expect("id"),
        &resolved.revision_oid,
    )
    .expect("list")
    {
        ListLocalReviewThreadsOutcome::Listed { threads, .. } => {
            assert_eq!(threads.len(), 1);
            assert_eq!(threads[0].comments.len(), 2);
            assert!(threads[0].resolved);
        }
        other => panic!("expected list, got {other:?}"),
    }
}

#[test]
fn stale_revision_and_body_bound_refuse_without_replacing_the_ref() {
    let fixture = Fixture::new();
    let initial = fixture.create();
    let ref_name = format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{ID}");
    let before = fixture.repository.refname_to_id(&ref_name).expect("before");
    let stale = CreateLocalReviewThreadRequest {
        id: LocalPullRequestId::parse(ID).expect("id"),
        expected_revision_oid: "1".repeat(40),
        thread_id: "stale-thread".to_string(),
        comment_id: "stale-comment".to_string(),
        author: LocalReviewAuthor::Human,
        body: "body".to_string(),
        created_at: 1,
        file_path: FILE_NAME.to_string(),
        side: DiffSide::New,
        line: 2,
    };
    assert!(matches!(
        create_local_review_thread(
            &fixture.path,
            &stale,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .expect("stale"),
        LocalReviewThreadMutationOutcome::Refused(LocalReviewThreadRefusal::Changed { .. })
    ));
    assert_eq!(fixture.repository.refname_to_id(&ref_name).expect("after stale"), before);

    let oversized = CreateLocalReviewThreadRequest {
        expected_revision_oid: initial.revision_oid,
        body: "x".repeat(MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES + 1),
        ..stale
    };
    assert!(matches!(
        create_local_review_thread(
            &fixture.path,
            &oversized,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .expect("oversized"),
        LocalReviewThreadMutationOutcome::Refused(LocalReviewThreadRefusal::BodyTooLarge { .. })
    ));
    assert_eq!(fixture.repository.refname_to_id(&ref_name).expect("after bound"), before);
}

#[test]
fn advancing_the_head_keeps_and_orphans_thread_anchors() {
    let fixture = Fixture::with_content(
        "old\none\ntwo\nthree\nfour\nfive\nsix\nold-eight\n",
        "keep\none\ntwo\nthree\nfour\nfive\nsix\nnew-eight\n",
    );
    let initial = fixture.create();
    let (first, _) = create_thread(&fixture, &initial.revision_oid, "thread-keep", 1);
    let (second, _) = create_thread(&fixture, &first.revision_oid, "thread-orphan", 8);
    let next_head = commit(
        &fixture.repository,
        Some(fixture.head),
        "keep\none\ntwo\nthree\nfour\nfive\nsix\nchanged-eight\n",
        "next",
    );
    let advanced = match advance_local_pull_request_head(
        &fixture.path,
        &AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            expected_revision_oid: second.revision_oid,
            head: next_head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance")
    {
        AdvanceLocalPullRequestHeadOutcome::Advanced(record) => record,
        other => panic!("expected advanced, got {other:?}"),
    };
    let threads = match list_local_review_threads(
        &fixture.path,
        &LocalPullRequestId::parse(ID).expect("id"),
        &advanced.revision_oid,
    )
    .expect("list")
    {
        ListLocalReviewThreadsOutcome::Listed { threads, .. } => threads,
        other => panic!("expected list, got {other:?}"),
    };
    assert_eq!(threads.len(), 2);
    assert!(matches!(threads[0].anchor_outcome, LocalReviewAnchorOutcome::Kept));
    assert!(matches!(threads[1].anchor_outcome, LocalReviewAnchorOutcome::Orphaned { .. }));
}

#[test]
fn schema_one_manifest_opens_with_an_empty_thread_listing() {
    let fixture = Fixture::new();
    let revision = install_schema_one_manifest(&fixture);
    match list_local_review_threads(
        &fixture.path,
        &LocalPullRequestId::parse(ID).expect("id"),
        &revision.to_string(),
    )
    .expect("list schema one")
    {
        ListLocalReviewThreadsOutcome::Listed { threads, .. } => {
            assert_eq!(threads.len(), 0);
        }
        other => panic!("expected schema one listing, got {other:?}"),
    }
}

#[test]
fn thread_and_comment_count_bounds_refuse_the_next_write() {
    let thread_fixture = Fixture::new();
    let mut revision = thread_fixture.create().revision_oid;
    let mut created_threads = 0;
    for index in 0..MAX_LOCAL_REVIEW_THREADS {
        let (updated, _) = create_thread(&thread_fixture, &revision, &format!("thread-{index}"), 2);
        revision = updated.revision_oid;
        created_threads += 1;
    }
    assert_eq!(created_threads, MAX_LOCAL_REVIEW_THREADS);
    let overflow = CreateLocalReviewThreadRequest {
        id: LocalPullRequestId::parse(ID).expect("id"),
        expected_revision_oid: revision,
        thread_id: "thread-overflow".to_string(),
        comment_id: "comment-overflow".to_string(),
        author: LocalReviewAuthor::Human,
        body: "body".to_string(),
        created_at: 1,
        file_path: FILE_NAME.to_string(),
        side: DiffSide::New,
        line: 2,
    };
    assert!(matches!(
        create_local_review_thread(
            &thread_fixture.path,
            &overflow,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .expect("thread overflow"),
        LocalReviewThreadMutationOutcome::Refused(LocalReviewThreadRefusal::ThreadLimit { .. })
    ));

    let comment_fixture = Fixture::new();
    let initial = comment_fixture.create();
    let (mut current, thread) =
        create_thread(&comment_fixture, &initial.revision_oid, "comment-bound", 2);
    let mut replies = 1;
    for index in 1..MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD {
        let outcome = reply_local_review_thread(
            &comment_fixture.path,
            &ReplyLocalReviewThreadRequest {
                id: LocalPullRequestId::parse(ID).expect("id"),
                expected_revision_oid: current.revision_oid,
                thread_id: thread.id.clone(),
                comment_id: format!("reply-{index}"),
                author: LocalReviewAuthor::Human,
                body: "reply".to_string(),
                created_at: index as i64,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("bounded reply");
        current = match outcome {
            LocalReviewThreadMutationOutcome::Updated { pull_request, .. } => pull_request,
            other => panic!("expected bounded reply, got {other:?}"),
        };
        replies += 1;
    }
    assert_eq!(replies, MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD);
    let overflow = reply_local_review_thread(
        &comment_fixture.path,
        &ReplyLocalReviewThreadRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            expected_revision_oid: current.revision_oid,
            thread_id: thread.id,
            comment_id: "reply-overflow".to_string(),
            author: LocalReviewAuthor::Human,
            body: "reply".to_string(),
            created_at: MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD as i64,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("comment overflow");
    assert!(matches!(
        overflow,
        LocalReviewThreadMutationOutcome::Refused(LocalReviewThreadRefusal::CommentLimit { .. })
    ));
}

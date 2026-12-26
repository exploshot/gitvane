#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gitvane_core::cli_provider::{
    require_draft_comment_for_checkout_impl, require_draft_for_checkout_impl,
};
use gitvane_core::provider_adapter::{ReviewPresence, ReviewSubmission};
use gitvane_core::review_drafts::{
    AnchorBase, ConnectedAccountIdentity, DraftChange, DraftLines, DraftPlace,
    REVIEW_DRAFT_BASE_UNFETCHED, REVIEW_DRAFT_COMMIT_GONE, REVIEW_DRAFT_STALE_UNDECIDED,
    ReviewDraftProvider, ReviewProviderFuture, change_review_draft_impl, load_review_draft_impl,
    reconcile_review_draft_submission_impl, save_review_draft_impl, settle_review_draft,
    submit_review_draft_impl, submit_review_draft_on_file,
};
use providers::contract::time::{Clock, SystemClock};
use shared_errors::{DispatchPhase, Error, RateLimitKind, Result, TransportCause};
use shared_types::provider::{ProviderRepository, ProviderReviewReceipt};
use shared_types::review_draft_ipc::{
    AnchorStateDto, DraftCommentDto, ReviewDraftReconciliationStatus, ReviewDraftVerdictDto,
    SaveReviewDraftRequest, SubmitReviewDraftRequest,
};
use store::{
    CommitOid, CredentialReference, DiffSide, DraftCommentRecord, LocalDirectoryPath, OutboxState,
    ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, PullRequestRecord,
    PullRequestState, RecordId, RepoRelativePath, RepositoryRecord, ReviewDraftRecord,
    ReviewDraftVerdict, StoredDeployment, StoredProviderKind,
};

const ORIGIN: &str = "https://github.com";
const HOST: &str = "github.com";
const ACCOUNT_ID: &str = "1050";
const CONNECTION_ID: &str = "connection-1050";
const REMOTE_REPOSITORY_ID: &str = "repository-1050";
const SECOND_REMOTE_PULL_REQUEST_ID: &str = "request-1051";
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CREDENTIAL: &str = "keychain:github.com/1050";
const INITIAL_BODY: &str = "initial review";
const UPDATED_BODY: &str = "updated review";
const INITIAL_COMMENT: &str = "initial comment";
const UPDATED_COMMENT: &str = "updated comment";
const REVIEW_PATH: &str = "src/review.rs";
const NOW: i64 = 1_700_000_000;
const PULL_REQUEST_NUMBER: u64 = 7;
const SECOND_PULL_REQUEST_NUMBER: i32 = 8;
const COMMENT_LINE: i32 = 5;
const MIN_COMMENTS: usize = 1;
const PULL_REQUEST_CONFLICT: &str = "review draft pull request cannot change after creation";

struct SavingClock {
    store: Arc<store::SqlStore>,
    draft: ReviewDraftRecord,
    comment: DraftCommentRecord,
    calls: AtomicUsize,
}

impl Clock for SavingClock {
    fn unix_seconds(&self) -> Result<i64> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let store = Arc::clone(&self.store);
            let draft = self.draft.clone();
            let comment = self.comment.clone();
            std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .expect("clock runtime")
                            .block_on(async {
                                let id = draft.id.clone();
                                let read = store.find_review_draft(id.clone()).await?;
                                let comments = store.list_draft_comments(id).await?;
                                let revision = store::review_draft_revision(
                                    &read.expect("draft was read"),
                                    &comments,
                                )?;
                                store.save_review_draft(draft, vec![comment], Some(revision)).await
                            })
                    })
                    .join()
                    .expect("clock thread")
            })?;
        }
        Ok(NOW)
    }
}

struct CapturingProvider {
    holds_inline: Option<usize>,
    error: Option<Error>,
    submission: Mutex<Option<ReviewSubmission>>,
}

impl ReviewDraftProvider for CapturingProvider {
    fn connected_account_identity<'a>(
        &'a self,
        connection_id: &'a str,
    ) -> ReviewProviderFuture<'a, ConnectedAccountIdentity> {
        Box::pin(async move {
            assert_eq!(connection_id, CONNECTION_ID);
            Ok(ConnectedAccountIdentity {
                provider_kind: StoredProviderKind::GitHub,
                deployment: StoredDeployment::Cloud,
                host: ProviderHost::parse(HOST)?,
                origin: providers::transport::origin::InstanceOrigin::parse(ORIGIN)?,
                remote_account_id: ACCOUNT_ID.to_owned(),
            })
        })
    }

    fn submit_review(
        &self,
        _repository: ProviderRepository,
        submission: ReviewSubmission,
    ) -> ReviewProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(async move {
            *self.submission.lock().expect("submission lock") = Some(submission);
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            Ok(ProviderReviewReceipt {
                confirmed: true,
                receipt_id: Some("review-1050".to_owned()),
                detail: "confirmed".to_owned(),
            })
        })
    }

    fn server_clock_seconds(
        &self,
        _repository: ProviderRepository,
    ) -> ReviewProviderFuture<'_, Option<i64>> {
        Box::pin(async move { Ok(None) })
    }

    fn reconcile_review(
        &self,
        _repository: ProviderRepository,
        submission: ReviewSubmission,
        _server_started_at: Option<i64>,
    ) -> ReviewProviderFuture<'_, ReviewPresence> {
        let expected = submission.comments.len();
        let presence = match self.holds_inline {
            Some(held) if held == expected => ReviewPresence::Posted { expected },
            Some(_) => ReviewPresence::NotPosted { expected },
            None => ReviewPresence::Undetermined { expected: 0 },
        };
        Box::pin(async move { Ok(presence) })
    }
}

#[tokio::test]
async fn submission_uses_the_draft_and_comments_saved_immediately_before_the_transition() {
    submission_snapshot(None).await;
}

#[tokio::test]
async fn only_what_surely_wrote_nothing_returns_the_submission_to_queued() {
    let provider = || "GitHub".to_owned();
    let answered = |status_code| Error::ProviderResponse {
        provider: provider(),
        status_code,
        detail: "answer".into(),
    };
    let denied = || Error::ProviderPermissionDenied { provider: provider() };
    let after = |error: Error| error.with_dispatch_phase(DispatchPhase::PostSend);
    let limited = Error::RateLimited {
        provider: provider(),
        kind: RateLimitKind::Primary,
        detail: "limit".into(),
        reset_at: None,
    };
    let offline = Error::Transport {
        host: HOST.to_owned(),
        username: None,
        cause: TransportCause::Unreachable,
    };
    let cases = [
        (Error::ReviewHeadChanged { reason: "head moved".into() }, OutboxState::Queued),
        (Error::ProviderAccountNotConnected, OutboxState::Queued),
        (after(denied()), OutboxState::Queued),
        (after(answered(401)), OutboxState::Queued),
        (after(limited), OutboxState::Queued),
        (
            after(Error::ProviderSignOnRequired { provider: provider(), url: None }),
            OutboxState::Queued,
        ),
        (offline.with_dispatch_phase(DispatchPhase::PreSend), OutboxState::Queued),
        (answered(401), OutboxState::Queued),
        (after(answered(502)), OutboxState::Uncertain),
        (after(answered(408)), OutboxState::Uncertain),
        (after(Error::Validation { reason: "read back".into() }), OutboxState::Uncertain),
        (Error::ReviewPartiallySubmitted { source: Box::new(denied()) }, OutboxState::Uncertain),
    ];
    assert!(cases.iter().any(|(_, state)| *state == OutboxState::Queued));
    assert!(cases.iter().any(|(_, state)| *state == OutboxState::Uncertain));
    for (error, state) in cases {
        submission_snapshot(Some((error, state))).await;
    }
}

async fn seed_pull_request(
    sql: &store::SqlStore,
    directory: &Path,
    head: &str,
    base: Option<&str>,
) -> (RecordId, RecordId) {
    let local_repository_id = RecordId::generate().expect("local repository id");
    sql.seed_repository(RepositoryRecord {
        id: local_repository_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(directory.to_str().expect("fixture path"))
            .expect("local repository path"),
        display_name: "repository".to_owned(),
        last_opened_at: NOW,
        pinned_rank: None,
    })
    .await
    .expect("local repository stored");

    let account_id = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(HOST).expect("provider host"),
        origin: providers::transport::origin::InstanceOrigin::parse(ORIGIN)
            .expect("provider origin")
            .canonical(),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
        login: Some("reviewer".to_owned()),
    })
    .await
    .expect("provider account stored");
    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.seed_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: REMOTE_REPOSITORY_ID.to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");

    let pull_request_id = RecordId::generate().expect("pull request id");
    sql.upsert_pull_request(PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "request-1050".to_owned(),
        number: i32::try_from(PULL_REQUEST_NUMBER).expect("pull request number"),
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(head).expect("head oid"),
        fetched_at: NOW,
        base_oid: base.map(|oid| CommitOid::parse(oid).expect("base oid")),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),

        display: Default::default(),
    })
    .await
    .expect("pull request stored");

    (local_repository_id, pull_request_id)
}

async fn submission_snapshot(refusal: Option<(Error, OutboxState)>) {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("fixture store"));
    let (local_repository_id, pull_request_id) =
        seed_pull_request(&sql, directory.path(), HEAD_OID, None).await;
    let draft_id = RecordId::generate().expect("draft id");
    let draft = ReviewDraftRecord {
        id: draft_id.clone(),
        pull_request_id,
        local_repository_id,
        worktree_id: None,
        base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        state: OutboxState::Queued,
        verdict: ReviewDraftVerdict::Commented,
        body: INITIAL_BODY.to_owned(),
        updated_at: NOW,
    };
    let comment = DraftCommentRecord {
        id: RecordId::generate().expect("comment id"),
        review_draft_id: draft_id.clone(),
        path: RepoRelativePath::parse(REVIEW_PATH).expect("comment path"),
        side: DiffSide::Modified,
        line_start: COMMENT_LINE,
        line_end: COMMENT_LINE,
        context_hash: "context".to_owned(),
        body: INITIAL_COMMENT.to_owned(),
        anchor_head_oid: CommitOid::parse(HEAD_OID).expect("anchor head"),
        updated_at: NOW,
    };
    sql.save_review_draft(draft.clone(), vec![comment.clone()], None)
        .await
        .expect("initial draft stored");

    let owned_draft = require_draft_for_checkout_impl(&sql, directory.path(), draft_id.as_str())
        .await
        .expect("draft owned by checkout");
    assert_eq!(owned_draft.id, draft_id);
    let owned_comment = require_draft_comment_for_checkout_impl(
        &sql,
        directory.path(),
        draft_id.as_str(),
        comment.id.as_str(),
    )
    .await
    .expect("comment belongs to draft");
    assert_eq!(owned_comment.comment.id, comment.id);
    let unknown_comment = RecordId::generate().expect("unknown comment id");
    assert!(matches!(
        require_draft_comment_for_checkout_impl(
            &sql,
            directory.path(),
            draft_id.as_str(),
            unknown_comment.as_str(),
        )
        .await,
        Err(Error::RecordNotFound { .. })
    ));
    let other_directory = tempfile::tempdir().expect("other checkout");
    let other_repository_id = RecordId::generate().expect("other repository id");
    sql.seed_repository(RepositoryRecord {
        id: other_repository_id,
        canonical_git_dir: LocalDirectoryPath::parse(
            other_directory.path().to_str().expect("other checkout path"),
        )
        .expect("other local repository path"),
        display_name: "other repository".to_owned(),
        last_opened_at: NOW,
        pinned_rank: None,
    })
    .await
    .expect("other repository stored");
    assert!(matches!(
        require_draft_for_checkout_impl(&sql, other_directory.path(), draft_id.as_str()).await,
        Err(Error::Validation { .. })
    ));

    let mut updated_draft = draft;
    updated_draft.body = UPDATED_BODY.to_owned();
    let mut updated_comment = comment;
    updated_comment.body = UPDATED_COMMENT.to_owned();
    let clock = SavingClock {
        store: Arc::clone(&sql),
        draft: updated_draft,
        comment: updated_comment,
        calls: AtomicUsize::new(0),
    };
    let request = SubmitReviewDraftRequest {
        review_draft_id: draft_id.as_str().to_owned(),
        repository: ProviderRepository {
            connection_id: CONNECTION_ID.to_owned(),
            remote_id: REMOTE_REPOSITORY_ID.to_owned(),
            full_path: "group/repository".to_owned(),
            web_url: ORIGIN.to_owned(),
            can_write: true,
        },
        number: PULL_REQUEST_NUMBER,
    };
    let provider = CapturingProvider {
        submission: Mutex::new(None),
        error: refusal.as_ref().map(|(error, _)| error.clone()),
        holds_inline: None,
    };
    let result = submit_review_draft_impl(&sql, &provider, &clock, request).await;
    if let Some((error, state)) = refusal {
        assert_eq!(result.unwrap_err().code(), error.code());
        let persisted = sql.find_review_draft(draft_id).await.unwrap().unwrap();
        assert_eq!(persisted.state, state, "{error:?}");
        return;
    }
    let receipt = result.expect("draft submitted");

    assert!(receipt.confirmed);
    let submission =
        provider.submission.lock().expect("submission lock").take().expect("provider call");
    let persisted =
        sql.find_review_draft(draft_id.clone()).await.expect("draft lookup").expect("draft");
    let persisted_comments = sql.list_draft_comments(draft_id).await.expect("comments lookup");
    assert!(persisted_comments.len() >= MIN_COMMENTS);
    assert_eq!(persisted.state, OutboxState::Sent);
    assert_eq!(persisted.body, UPDATED_BODY);
    assert_eq!(submission.body, persisted.body);
    assert_eq!(submission.comments.len(), persisted_comments.len());
    assert_eq!(submission.comments[0].body, UPDATED_COMMENT);
    assert_eq!(submission.comments[0].body, persisted_comments[0].comment.body);
}

#[tokio::test]
async fn saving_a_draft_cannot_rebind_its_verdict_and_comments_to_another_pull_request() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let local_repository_id = RecordId::generate().expect("local repository id");
    sql.seed_repository(RepositoryRecord {
        id: local_repository_id.clone(),
        canonical_git_dir: LocalDirectoryPath::parse(
            directory.path().to_str().expect("fixture path"),
        )
        .expect("local repository path"),
        display_name: "repository".to_owned(),
        last_opened_at: NOW,
        pinned_rank: None,
    })
    .await
    .expect("local repository stored");

    let account_id = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(HOST).expect("provider host"),
        origin: providers::transport::origin::InstanceOrigin::parse(ORIGIN)
            .expect("provider origin")
            .canonical(),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: CredentialReference::parse(CREDENTIAL).expect("credential"),
        login: Some("reviewer".to_owned()),
    })
    .await
    .expect("provider account stored");
    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.seed_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: REMOTE_REPOSITORY_ID.to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");

    let pull_request_id = RecordId::generate().expect("pull request id");
    let first_pull_request = PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "request-1050".to_owned(),
        number: i32::try_from(PULL_REQUEST_NUMBER).expect("pull request number"),
        title: "Review".to_owned(),
        state: PullRequestState::Open,
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        fetched_at: NOW,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),

        display: Default::default(),
    };
    sql.upsert_pull_request(first_pull_request.clone()).await.expect("first pull request stored");
    let other_pull_request_id = RecordId::generate().expect("other pull request id");
    let mut second_pull_request = first_pull_request;
    second_pull_request.id = other_pull_request_id.clone();
    second_pull_request.remote_pull_request_id = SECOND_REMOTE_PULL_REQUEST_ID.to_owned();
    second_pull_request.number = SECOND_PULL_REQUEST_NUMBER;
    sql.upsert_pull_request(second_pull_request).await.expect("second pull request stored");

    let draft_id = RecordId::generate().expect("draft id");
    let draft = ReviewDraftRecord {
        id: draft_id.clone(),
        pull_request_id,
        local_repository_id,
        worktree_id: None,
        base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        state: OutboxState::Queued,
        verdict: ReviewDraftVerdict::Commented,
        body: INITIAL_BODY.to_owned(),
        updated_at: NOW,
    };
    let comment = DraftCommentRecord {
        id: RecordId::generate().expect("comment id"),
        review_draft_id: draft_id.clone(),
        path: RepoRelativePath::parse(REVIEW_PATH).expect("comment path"),
        side: DiffSide::Modified,
        line_start: COMMENT_LINE,
        line_end: COMMENT_LINE,
        context_hash: "context".to_owned(),
        body: INITIAL_COMMENT.to_owned(),
        anchor_head_oid: CommitOid::parse(HEAD_OID).expect("anchor head"),
        updated_at: NOW,
    };
    sql.save_review_draft(draft.clone(), vec![comment.clone()], None)
        .await
        .expect("initial draft stored");
    let before_comments = sql.list_draft_comments(draft_id.clone()).await.expect("comments");
    assert!(before_comments.len() >= MIN_COMMENTS);

    let request = SaveReviewDraftRequest {
        id: draft_id.as_str().to_owned(),
        pull_request_id: other_pull_request_id.as_str().to_owned(),
        local_repository_id: draft.local_repository_id.as_str().to_owned(),
        worktree_id: None,
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
        verdict: ReviewDraftVerdictDto::Approved,
        body: UPDATED_BODY.to_owned(),
        updated_at: NOW,
        revision: None,
        comments: vec![DraftCommentDto {
            id: comment.id.as_str().to_owned(),
            review_draft_id: draft_id.as_str().to_owned(),
            path: REVIEW_PATH.to_owned(),
            side: shared_types::DiffSide::New,
            line_start: COMMENT_LINE,
            line_end: COMMENT_LINE,
            context_hash: "context".to_owned(),
            body: UPDATED_COMMENT.to_owned(),
            anchor_head_oid: HEAD_OID.to_owned(),
            anchor_state: AnchorStateDto::Fresh,
            updated_at: NOW,
        }],
    };
    let error = save_review_draft_impl(&sql, request).await.expect_err("rebind refused");
    match error {
        Error::Validation { reason } => assert!(reason.contains(PULL_REQUEST_CONFLICT)),
        other => panic!("unexpected error: {other:?}"),
    }

    let persisted = sql.find_review_draft(draft_id.clone()).await.expect("draft lookup");
    let persisted_comments = sql.list_draft_comments(draft_id).await.expect("comments lookup");
    assert_eq!(persisted.as_ref(), Some(&draft));
    assert!(persisted_comments.len() >= MIN_COMMENTS);
    assert_eq!(persisted_comments, before_comments);

    let moved = CommitOid::parse(BASE_OID).expect("moved head");
    sql.advance_pull_request_head(draft.pull_request_id.clone(), moved, NOW)
        .await
        .expect("sync advances the head");
    let stale = SaveReviewDraftRequest {
        id: draft.id.as_str().to_owned(),
        pull_request_id: draft.pull_request_id.as_str().to_owned(),
        local_repository_id: draft.local_repository_id.as_str().to_owned(),
        worktree_id: None,
        base_oid: BASE_OID.to_owned(),
        head_oid: HEAD_OID.to_owned(),
        verdict: ReviewDraftVerdictDto::Commented,
        body: UPDATED_BODY.to_owned(),
        updated_at: NOW,
        revision: None,
        comments: Vec::new(),
    };
    assert!(matches!(
        save_review_draft_impl(&sql, stale).await,
        Err(Error::ReviewHeadChanged { .. })
    ));
    let kept = sql.list_draft_comments(draft.id.clone()).await.expect("comments kept");
    assert_eq!(kept.len(), before_comments.len());
}

const OTHER_PATH: &str = "src/other.rs";
const OTHER_TEXT: &str = "same\n";
const OTHER_CHANGED_TEXT: &str = "same\nmore\n";
const UNFETCHED_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const REMOVED_TEXT: &str = "keep\nalso\n";
const MERGED_TEXT: &str = "top\nkeep\nalso\n";
const BASE_TEXT: &str = "keep\ngone\nalso\n";
const MOVED_BASE_TEXT: &str = "top\nkeep\ngone\nalso\n";
const OLDER_TEXT: &str = "one\ntwo\nthree\nfour\nfive\nsix\n";
const NEWER_TEXT: &str = "zero\none\ntwo\nthree\nFOUR\nfive\nsix\nfour\n";

fn committed(repo: &git2::Repository, content: &str) -> String {
    test_support::commit_file_at(repo, REVIEW_PATH, content);
    repo.head().expect("head").target().expect("commit").to_string()
}

#[tokio::test]
async fn pending_comments_follow_a_moved_head_and_changed_code_is_not_sent_unasked() {
    let fixture = test_support::init_repo("draft-take-over");
    std::fs::create_dir_all(Path::new(fixture.path()).join("src")).expect("source directory");
    let other = |content: &str| {
        test_support::commit_file_at(&fixture.repo, OTHER_PATH, content);
    };
    other(OTHER_TEXT);
    let base = committed(&fixture.repo, BASE_TEXT);
    other(OTHER_CHANGED_TEXT);
    let older = committed(&fixture.repo, OLDER_TEXT);
    other(OTHER_TEXT);
    let moved_base = committed(&fixture.repo, MOVED_BASE_TEXT);
    let newer = committed(&fixture.repo, NEWER_TEXT);
    let directory = tempfile::tempdir().expect("store directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let (local_repository_id, pull_request_id) =
        seed_pull_request(&sql, Path::new(fixture.path()), &older, Some(&moved_base)).await;
    let add_to = |path: &str, side: shared_types::DiffSide, line: u32| {
        let place = DraftPlace {
            pull_request_id: pull_request_id.as_str().to_owned(),
            local_repository_id: local_repository_id.as_str().to_owned(),
            repo_path: fixture.path().to_owned(),
            base_oid: Some(base.clone()),
            head_oid: older.clone(),
            anchor_base: AnchorBase::Draft,
        };
        let lines = DraftLines { path: path.to_owned(), side, first: line, line };
        change_review_draft_impl(
            &sql,
            &SystemClock,
            place,
            DraftChange::Add(lines, INITIAL_COMMENT.to_owned()),
        )
    };
    let add = |side: shared_types::DiffSide, line: u32| add_to(REVIEW_PATH, side, line);
    let (old, new) = (shared_types::DiffSide::Old, shared_types::DiffSide::New);
    add_to(OTHER_PATH, new, 1).await.expect("comment on a file that leaves the request");
    add(old, 2).await.expect("comment on a removed line");
    add(new, 2).await.expect("comment on an unchanged line");
    add(new, 4).await.expect("comment on a line that changes");
    let draft_id = load_review_draft_impl(&sql, pull_request_id.as_str())
        .await
        .expect("draft read")
        .map(|draft| RecordId::parse(&draft.id).expect("draft id"))
        .expect("draft saved");
    let (queued, sending) = (OutboxState::Queued, OutboxState::Sending);
    sql.transition_review_draft_state(draft_id.clone(), queued, sending, NOW)
        .await
        .expect("send started");
    sql.advance_pull_request_head(
        pull_request_id.clone(),
        CommitOid::parse(&newer).expect("newer head"),
        NOW,
    )
    .await
    .expect("head advanced");
    sql.transition_review_draft_state(draft_id, sending, queued, NOW)
        .await
        .expect("failed send returned to drafting");
    add(new, 5).await.expect("comment typed before the head moved");

    let id = pull_request_id.as_str();
    settle_review_draft(&sql, &SystemClock, fixture.path(), id, Some(&newer))
        .await
        .expect("draft healed");

    let draft = load_review_draft_impl(&sql, pull_request_id.as_str())
        .await
        .expect("draft read")
        .expect("draft kept");
    assert_eq!(draft.head_oid, newer);
    assert_eq!(draft.base_oid, moved_base);
    let mut placed: Vec<_> = draft
        .comments
        .iter()
        .map(|comment| (comment.line_start, comment.anchor_state == AnchorStateDto::Stale))
        .collect();
    placed.sort_unstable();
    assert_eq!(placed, [(1, true), (3, false), (3, false), (4, true), (6, false)]);

    let lost = Error::RecordNotFound { table: "review", detail: "answer lost".to_owned() };
    let provider = CapturingProvider {
        submission: Mutex::new(None),
        error: Some(lost),
        holds_inline: Some(draft.comments.len()),
    };
    let request = SubmitReviewDraftRequest {
        review_draft_id: draft.id.clone(),
        repository: ProviderRepository {
            connection_id: CONNECTION_ID.to_owned(),
            remote_id: REMOTE_REPOSITORY_ID.to_owned(),
            full_path: "group/repository".to_owned(),
            web_url: ORIGIN.to_owned(),
            can_write: true,
        },
        number: PULL_REQUEST_NUMBER,
    };
    let refused = submit_review_draft_impl(&sql, &provider, &SystemClock, request.clone()).await;
    assert!(matches!(
        refused,
        Err(Error::Validation { reason }) if reason.starts_with(REVIEW_DRAFT_STALE_UNDECIDED)
    ));
    assert!(provider.submission.lock().expect("submission lock").is_none());

    let stale: Vec<String> = draft
        .comments
        .iter()
        .filter(|comment| comment.anchor_state == AnchorStateDto::Stale)
        .map(|comment| comment.id.clone())
        .collect();
    submit_review_draft_on_file(&sql, &provider, &SystemClock, request.clone(), None, &stale)
        .await
        .expect_err("the answer is lost");
    let sent = provider.submission.lock().expect("submission lock").take().expect("provider call");
    assert_eq!(sent.comments.len(), draft.comments.len() - stale.len());
    assert_eq!(sent.expected_base.as_deref(), Some(moved_base.as_str()));
    assert!(sent.body.contains(REVIEW_PATH) && sent.body.contains("    four"));
    assert!(sent.body.ends_with(INITIAL_COMMENT));

    let checked = reconcile_review_draft_submission_impl(&sql, &provider, &SystemClock, request)
        .await
        .expect("checked with the provider");
    assert_eq!(checked.status, ReviewDraftReconciliationStatus::Submitted);
}

fn merged_with_target(repo: &git2::Repository, ours: &str, theirs: &str, content: &str) -> String {
    let commit =
        |oid: &str| repo.find_commit(git2::Oid::from_str(oid).expect("oid")).expect("commit");
    let tree = commit(&committed(repo, content)).tree().expect("tree");
    repo.set_head_detached(git2::Oid::from_str(ours).expect("oid")).expect("branch head");
    let signature = test_support::signature("fixture", "fixture@example.test");
    let parents = [&commit(ours), &commit(theirs)];
    repo.commit(Some("HEAD"), &signature, &signature, "merge target", &tree, &parents)
        .expect("merge commit")
        .to_string()
}

async fn record_pair(sql: &store::SqlStore, id: &RecordId, head: &str, base: &str) {
    let record = sql.find_pull_request(id.clone()).await.expect("record read").expect("record");
    sql.upsert_pull_request(PullRequestRecord {
        head_oid: CommitOid::parse(head).expect("head oid"),
        base_oid: Some(CommitOid::parse(base).expect("base oid")),
        ..record
    })
    .await
    .expect("record updated");
}

#[tokio::test]
async fn removed_line_comments_move_only_with_a_matching_base_and_head() {
    let fixture = test_support::init_repo("draft-pair");
    std::fs::create_dir_all(Path::new(fixture.path()).join("src")).expect("source directory");
    let base = committed(&fixture.repo, BASE_TEXT);
    let head = committed(&fixture.repo, REMOVED_TEXT);
    fixture.repo.set_head_detached(git2::Oid::from_str(&base).expect("oid")).expect("target");
    let target = committed(&fixture.repo, MOVED_BASE_TEXT);
    let merged = merged_with_target(&fixture.repo, &head, &target, MERGED_TEXT);
    let directory = tempfile::tempdir().expect("store directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let (local_repository_id, pull_request_id) =
        seed_pull_request(&sql, Path::new(fixture.path()), &head, Some(&base)).await;
    let place = DraftPlace {
        pull_request_id: pull_request_id.as_str().to_owned(),
        local_repository_id: local_repository_id.as_str().to_owned(),
        repo_path: fixture.path().to_owned(),
        base_oid: Some(base.clone()),
        head_oid: head.clone(),
        anchor_base: AnchorBase::Draft,
    };
    let lines = DraftLines {
        path: REVIEW_PATH.to_owned(),
        side: shared_types::DiffSide::Old,
        first: 2,
        line: 2,
    };
    let change = DraftChange::Add(lines, INITIAL_COMMENT.to_owned());
    change_review_draft_impl(&sql, &SystemClock, place, change).await.expect("comment");
    let id = pull_request_id.as_str();

    fixture.repo.set_head_detached(git2::Oid::from_str(&target).expect("oid")).expect("target");
    let advanced = committed(&fixture.repo, MOVED_BASE_TEXT);
    for (recorded_head, recorded_base, line) in
        [(&merged, &target, 3), (&merged, &advanced, 3), (&merged, &base, 2)]
    {
        record_pair(&sql, &pull_request_id, recorded_head, recorded_base).await;
        settle_review_draft(&sql, &SystemClock, fixture.path(), id, Some(&merged))
            .await
            .expect("draft settled");
        let draft =
            load_review_draft_impl(&sql, id).await.expect("draft read").expect("draft kept");
        assert_eq!((&draft.head_oid, &draft.base_oid), (recorded_head, recorded_base));
        let comment = &draft.comments[0];
        assert_eq!((comment.line_start, comment.anchor_state), (line, AnchorStateDto::Fresh));
    }
    record_pair(&sql, &pull_request_id, &merged, UNFETCHED_OID).await;
    let waiting = settle_review_draft(&sql, &SystemClock, fixture.path(), id, Some(&merged)).await;
    assert!(matches!(
        waiting,
        Err(Error::Validation { reason }) if reason == REVIEW_DRAFT_BASE_UNFETCHED
    ));
}

#[tokio::test]
async fn comments_on_a_force_pushed_commit_stay_on_their_file_and_say_so() {
    let fixture = test_support::init_repo("draft-force-push");
    std::fs::create_dir_all(Path::new(fixture.path()).join("src")).expect("source directory");
    let base = committed(&fixture.repo, BASE_TEXT);
    let gone = committed(&fixture.repo, OLDER_TEXT);
    fixture.repo.set_head_detached(git2::Oid::from_str(&base).expect("oid")).expect("rewound");
    let pushed = committed(&fixture.repo, NEWER_TEXT);
    let directory = tempfile::tempdir().expect("store directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let (local_repository_id, pull_request_id) =
        seed_pull_request(&sql, Path::new(fixture.path()), &gone, Some(&base)).await;
    let place = DraftPlace {
        pull_request_id: pull_request_id.as_str().to_owned(),
        local_repository_id: local_repository_id.as_str().to_owned(),
        repo_path: fixture.path().to_owned(),
        base_oid: Some(base.clone()),
        head_oid: gone.clone(),
        anchor_base: AnchorBase::Draft,
    };
    let lines = DraftLines {
        path: REVIEW_PATH.to_owned(),
        side: shared_types::DiffSide::New,
        first: 2,
        line: 2,
    };
    let change = DraftChange::Add(lines, INITIAL_COMMENT.to_owned());
    change_review_draft_impl(&sql, &SystemClock, place, change).await.expect("comment");
    let (folder, file) = gone.split_at(2);
    std::fs::remove_file(fixture.repo.path().join("objects").join(folder).join(file))
        .expect("commit removed");
    record_pair(&sql, &pull_request_id, &pushed, &base).await;

    let id = pull_request_id.as_str();
    let said = settle_review_draft(&sql, &SystemClock, fixture.path(), id, Some(&pushed)).await;
    assert!(matches!(
        said,
        Err(Error::Validation { reason }) if reason == REVIEW_DRAFT_COMMIT_GONE
    ));
    let draft = load_review_draft_impl(&sql, id).await.expect("draft read").expect("draft kept");
    assert_eq!(draft.head_oid, pushed);
    let comment = &draft.comments[0];
    assert_eq!(comment.path, REVIEW_PATH);
    assert_eq!(comment.anchor_state, AnchorStateDto::Stale);
}

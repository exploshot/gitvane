use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::provider_adapter::ReviewSubmission;
use gitvane_core::review_drafts::{
    ConnectedAccountIdentity, ReviewDraftProvider, ReviewProviderFuture, submit_review_draft_impl,
};
use providers::contract::time::Clock;
use shared_errors::Result;
use shared_types::provider::{ProviderRepository, ProviderReviewReceipt};
use shared_types::review_draft_ipc::SubmitReviewDraftRequest;
use store::{
    CommitOid, CredentialReference, DiffSide, DraftCommentRecord, LocalDirectoryPath,
    ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, PullRequestRecord,
    PullRequestState, RecordId, RepoRelativePath, RepositoryRecord, ReviewDraftRecord,
    ReviewDraftState, ReviewDraftVerdict, StoredDeployment, StoredProviderKind,
};

const ORIGIN: &str = "https://github.com";
const HOST: &str = "github.com";
const ACCOUNT_ID: &str = "1050";
const CONNECTION_ID: &str = "connection-1050";
const REMOTE_REPOSITORY_ID: &str = "repository-1050";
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
const COMMENT_LINE: i32 = 5;
const MIN_COMMENTS: usize = 1;

struct SavingClock {
    database_path: PathBuf,
    draft: ReviewDraftRecord,
    comment: DraftCommentRecord,
    calls: AtomicUsize,
}

impl Clock for SavingClock {
    fn unix_seconds(&self) -> Result<i64> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let mut connection = store::open_migrated(&self.database_path)?;
            store::save_review_draft(
                &mut connection,
                &self.draft,
                std::slice::from_ref(&self.comment),
            )?;
        }
        Ok(NOW)
    }
}

struct CapturingProvider {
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
            Ok(ProviderReviewReceipt {
                confirmed: true,
                receipt_id: Some("review-1050".to_owned()),
                detail: "confirmed".to_owned(),
            })
        })
    }
}

#[tokio::test]
async fn submission_uses_the_draft_and_comments_saved_immediately_before_the_transition() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let local_repository_id = RecordId::generate().expect("local repository id");
    sql.upsert_repository(RepositoryRecord {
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
    sql.upsert_provider_repository(ProviderRepositoryRecord {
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
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        fetched_at: NOW,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
    })
    .await
    .expect("pull request stored");

    let draft_id = RecordId::generate().expect("draft id");
    let draft = ReviewDraftRecord {
        id: draft_id.clone(),
        pull_request_id,
        local_repository_id,
        worktree_id: None,
        base_oid: CommitOid::parse(BASE_OID).expect("base oid"),
        head_oid: CommitOid::parse(HEAD_OID).expect("head oid"),
        state: ReviewDraftState::Drafting,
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
    sql.save_review_draft(draft.clone(), vec![comment.clone()])
        .await
        .expect("initial draft stored");

    let mut updated_draft = draft;
    updated_draft.body = UPDATED_BODY.to_owned();
    let mut updated_comment = comment;
    updated_comment.body = UPDATED_COMMENT.to_owned();
    let clock = SavingClock {
        database_path: store::sql_database_path(directory.path()),
        draft: updated_draft,
        comment: updated_comment,
        calls: AtomicUsize::new(0),
    };
    let provider = CapturingProvider { submission: Mutex::new(None) };
    let receipt = submit_review_draft_impl(
        &sql,
        &provider,
        &clock,
        SubmitReviewDraftRequest {
            review_draft_id: draft_id.as_str().to_owned(),
            repository: ProviderRepository {
                connection_id: CONNECTION_ID.to_owned(),
                remote_id: REMOTE_REPOSITORY_ID.to_owned(),
                full_path: "group/repository".to_owned(),
                web_url: ORIGIN.to_owned(),
                can_write: true,
            },
            number: PULL_REQUEST_NUMBER,
        },
    )
    .await
    .expect("draft submitted");

    assert!(receipt.confirmed);
    let submission =
        provider.submission.lock().expect("submission lock").take().expect("provider call");
    let persisted =
        sql.find_review_draft(draft_id.clone()).await.expect("draft lookup").expect("draft");
    let persisted_comments = sql.list_draft_comments(draft_id).await.expect("comments lookup");
    assert!(persisted_comments.len() >= MIN_COMMENTS);
    assert_eq!(persisted.state, ReviewDraftState::Submitted);
    assert_eq!(persisted.body, UPDATED_BODY);
    assert_eq!(submission.body, persisted.body);
    assert_eq!(submission.comments.len(), persisted_comments.len());
    assert_eq!(submission.comments[0].body, UPDATED_COMMENT);
    assert_eq!(submission.comments[0].body, persisted_comments[0].comment.body);
}

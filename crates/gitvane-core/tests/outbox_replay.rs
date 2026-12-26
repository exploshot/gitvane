#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use std::sync::Mutex;

use gitvane_core::outbox_replay::{
    AnchorFate, DeliveryPresence, OutboxProvider, ReviewDelivery, SendOutcome, deliver_review,
    replay_outbox, withdraw_review,
};
use gitvane_core::review_drafts::ReviewProviderFuture;
use providers::contract::time::Clock;
use shared_errors::Result;
use shared_types::outbox::{
    OutboxConflictReason, OutboxEnqueue, OutboxEntry, OutboxOperation, OutboxState,
};
use shared_types::provider::{
    ProviderIssueCommentRequest, ProviderMergeMethod, ProviderPullRequestAction,
    ProviderPullRequestActionRequest, ProviderRepository, ProviderReviewAction,
    ProviderReviewSubmit,
};
use store::{
    CommitOid, CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId, RepositoryRecord,
    ReviewDraftRecord, ReviewDraftVerdict, StoredDeployment, StoredProviderKind,
};

const NOW: i64 = 1_700_000_000;
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const COMMENT_KEY: &str = "comment-key";
const APPROVE_KEY: &str = "approve-key";
const ENQUEUED: usize = 2;

struct FixedClock;

impl Clock for FixedClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(NOW)
    }
}

struct FakeProvider {
    sent: Mutex<Vec<String>>,
    reject: bool,
    stale_approvals: bool,
}

impl OutboxProvider for FakeProvider {
    fn send<'a>(&'a self, entry: &'a OutboxEntry) -> ReviewProviderFuture<'a, SendOutcome> {
        Box::pin(async move {
            self.sent.lock().expect("sent lock").push(entry.idempotency_key.clone());
            Ok(if self.reject {
                SendOutcome::Rejected
            } else if self.stale_approvals && entry.operation.is_approval() {
                SendOutcome::HeadChanged
            } else {
                SendOutcome::Confirmed
            })
        })
    }

    fn delivery<'a>(
        &'a self,
        _entry: &'a OutboxEntry,
    ) -> ReviewProviderFuture<'a, DeliveryPresence> {
        Box::pin(async move { Ok(DeliveryPresence::Undetermined) })
    }

    fn anchor<'a>(
        &'a self,
        _entry: &'a OutboxEntry,
        _current_head: &'a str,
    ) -> ReviewProviderFuture<'a, AnchorFate> {
        Box::pin(async move { Ok(AnchorFate::Unresolvable) })
    }
}

fn repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: "connection".to_owned(),
        remote_id: "1".to_owned(),
        full_path: "group/repository".to_owned(),
        web_url: "https://github.com/group/repository".to_owned(),
        can_write: true,
    }
}

fn enqueue(key: &str, operation: OutboxOperation) -> OutboxEnqueue {
    OutboxEnqueue { idempotency_key: key.to_owned(), expected_head: HEAD.to_owned(), operation }
}

async fn seeded(
    directory: &std::path::Path,
    state: PullRequestState,
    head: &str,
) -> (store::SqlStore, String) {
    let sql = store::open_app_sql_store(directory).expect("fixture store");
    sql.seed_repository(RepositoryRecord {
        id: RecordId::generate().expect("repository id"),
        canonical_git_dir: LocalDirectoryPath::parse(directory.to_str().expect("path"))
            .expect("git dir"),
        display_name: "repository".to_owned(),
        last_opened_at: NOW,
        pinned_rank: None,
    })
    .await
    .expect("repository stored");
    let account_id = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse("github.com").expect("host"),
        origin: providers::transport::origin::InstanceOrigin::parse("https://github.com")
            .expect("origin")
            .canonical(),
        remote_account_id: "1".to_owned(),
        credential_reference: CredentialReference::parse("keychain:github.com/1")
            .expect("credential"),
        login: None,
    })
    .await
    .expect("account stored");
    let provider_repository_id = RecordId::generate().expect("provider repository id");
    sql.seed_provider_repository(ProviderRepositoryRecord {
        id: provider_repository_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "repository-1".to_owned(),
        display_name: "repository".to_owned(),
        full_path: "group/repository".to_owned(),
    })
    .await
    .expect("provider repository stored");
    let pull_request_id = RecordId::generate().expect("pull request id");
    sql.upsert_pull_request(PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id,
        remote_pull_request_id: "request-1".to_owned(),
        number: 7,
        title: "Review".to_owned(),
        state,
        head_oid: CommitOid::parse(head).expect("head"),
        fetched_at: NOW,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    })
    .await
    .expect("pull request stored");
    let key = pull_request_id.as_str().to_owned();
    for (idempotency_key, operation) in [
        (
            COMMENT_KEY,
            OutboxOperation::Comment(ProviderIssueCommentRequest {
                repository: repository(),
                number: 7,
                body: "note".to_owned(),
            }),
        ),
        (
            APPROVE_KEY,
            OutboxOperation::Review(ProviderReviewSubmit {
                repository: repository(),
                number: 7,
                expected_head: HEAD.to_owned(),
                action: ProviderReviewAction::Approve,
                body: String::new(),
            }),
        ),
    ] {
        sql.enqueue_outbox(key.clone(), enqueue(idempotency_key, operation), NOW)
            .await
            .expect("operation queued");
    }
    (sql, key)
}

fn sent(provider: &FakeProvider) -> Vec<String> {
    provider.sent.lock().expect("sent lock").clone()
}

#[tokio::test]
async fn replay_twice_sends_once() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let (sql, key) = seeded(directory.path(), PullRequestState::Open, HEAD).await;
    let provider =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: false };
    let first = replay_outbox(&sql, &provider, &FixedClock, &key).await.expect("first replay");
    let second = replay_outbox(&sql, &provider, &FixedClock, &key).await.expect("second replay");
    assert_eq!(first.sent, [COMMENT_KEY, APPROVE_KEY]);
    assert!(second.sent.is_empty());
    assert_eq!(sent(&provider).len(), ENQUEUED);
    assert!(sql.list_outbox(key).await.expect("outbox").is_empty());
}

#[tokio::test]
async fn replay_requires_live_confirmation_for_merge_scheduling() {
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded(directory.path(), PullRequestState::Open, HEAD).await;
    let provider =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: false };
    let targets = [
        (
            "enable",
            ProviderPullRequestAction::EnableAutoMerge {
                method: Some(ProviderMergeMethod::Squash),
            },
        ),
        ("disable", ProviderPullRequestAction::DisableAutoMerge),
        ("enqueue", ProviderPullRequestAction::Enqueue),
        ("dequeue", ProviderPullRequestAction::Dequeue),
    ];
    let expected = targets.len();
    for (name, action) in targets {
        let operation = OutboxOperation::PullRequestAction(ProviderPullRequestActionRequest {
            repository: repository(),
            number: 7,
            expected_head: HEAD.to_owned(),
            action,
        });
        sql.enqueue_outbox(key.clone(), enqueue(name, operation), NOW).await.unwrap();
    }
    sql.transition_outbox(
        key.clone(),
        "enable".into(),
        OutboxState::Queued,
        OutboxState::Sending,
        NOW,
    )
    .await
    .unwrap();
    let report = replay_outbox(&sql, &provider, &FixedClock, &key).await.unwrap();
    assert_eq!(sent(&provider), [COMMENT_KEY, APPROVE_KEY]);
    assert_eq!(report.conflicts.len(), expected);
    for (_, reason) in report.conflicts {
        assert_eq!(reason, OutboxConflictReason::Validation);
    }
}

#[tokio::test]
async fn force_push_pauses_approve_but_sends_comment() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let (sql, key) = seeded(directory.path(), PullRequestState::Open, MOVED_HEAD).await;
    let provider =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: true };
    let report = replay_outbox(&sql, &provider, &FixedClock, &key).await.expect("replay");
    assert_eq!(sent(&provider), [COMMENT_KEY, APPROVE_KEY]);
    assert_eq!(report.conflicts, [(APPROVE_KEY.to_owned(), OutboxConflictReason::ForcePushed)]);
    let remaining = sql.list_outbox(key).await.expect("outbox");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].state, OutboxState::Conflict(OutboxConflictReason::ForcePushed));
}

#[tokio::test]
async fn after_a_failed_send_one_submit_sends_exactly_one_review() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let (sql, key) = seeded(directory.path(), PullRequestState::Open, HEAD).await;
    let refusing =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: true, stale_approvals: false };
    let delivered =
        deliver_review(&sql, &refusing, &FixedClock, &key, APPROVE_KEY).await.expect("delivery");
    let ReviewDelivery::Returned(returned) = delivered.delivery else {
        panic!("a refused review goes back into the form");
    };
    sql.enqueue_outbox(key.clone(), enqueue("submitted-again", returned.operation), NOW)
        .await
        .expect("queued again");
    let accepting =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: false };
    replay_outbox(&sql, &accepting, &FixedClock, &key).await.expect("replay");
    assert_eq!(sent(&accepting), ["submitted-again"]);
}

#[tokio::test]
async fn a_waiting_review_taken_back_is_not_sent_by_the_replay() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let (sql, key) = seeded(directory.path(), PullRequestState::Open, HEAD).await;
    for (from, to) in [
        (OutboxState::Queued, OutboxState::Sending),
        (OutboxState::Sending, OutboxState::Uncertain),
    ] {
        sql.transition_outbox(key.clone(), APPROVE_KEY.to_owned(), from, to, NOW)
            .await
            .expect("unknown outcome");
    }
    let provider =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: false };
    let delivered =
        deliver_review(&sql, &provider, &FixedClock, &key, APPROVE_KEY).await.expect("delivery");
    assert!(matches!(delivered.delivery, ReviewDelivery::Waiting));
    let taken = withdraw_review(&sql, &FixedClock, &key, APPROVE_KEY).await.expect("withdrawal");
    assert!(taken.is_some());
    replay_outbox(&sql, &provider, &FixedClock, &key).await.expect("replay");
    assert_eq!(sent(&provider), [COMMENT_KEY]);
}

#[tokio::test]
async fn closed_pull_request_drops_approve() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let (sql, key) = seeded(directory.path(), PullRequestState::Merged, HEAD).await;
    let provider =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: false };
    let report = replay_outbox(&sql, &provider, &FixedClock, &key).await.expect("replay");
    assert_eq!(sent(&provider), [COMMENT_KEY]);
    assert_eq!(report.conflicts, [(APPROVE_KEY.to_owned(), OutboxConflictReason::Closed)]);
}

#[tokio::test]
async fn queued_review_draft_is_never_sent() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let (sql, key) = seeded(directory.path(), PullRequestState::Open, HEAD).await;
    let draft_id = RecordId::generate().expect("draft id");
    let local_repository_id = sql.list_repositories().await.expect("repositories").remove(0).id;
    sql.save_review_draft(
        ReviewDraftRecord {
            id: draft_id.clone(),
            pull_request_id: RecordId::parse(&key).expect("pull request id"),
            local_repository_id,
            worktree_id: None,
            base_oid: CommitOid::parse(HEAD).expect("base"),
            head_oid: CommitOid::parse(HEAD).expect("head"),
            state: OutboxState::Queued,
            verdict: ReviewDraftVerdict::Commented,
            body: "draft".to_owned(),
            updated_at: NOW,
        },
        vec![],
        None,
    )
    .await
    .expect("draft queued");
    let provider =
        FakeProvider { sent: Mutex::new(Vec::new()), reject: false, stale_approvals: false };
    replay_outbox(&sql, &provider, &FixedClock, &key).await.expect("replay");
    assert!(!sent(&provider).contains(&draft_id.as_str().to_owned()));
}

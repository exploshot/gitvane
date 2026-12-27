use crate::record_seed::SeedStore;

use std::future::Future;
use std::task::Poll;

use shared_errors::Error;
use shared_types::outbox::{OutboxEnqueue, OutboxOperation};
use shared_types::provider::{ProviderIssueCommentRequest, ProviderRepository};
use shared_types::{
    PullRequestDisplay, PullRequestLabelDisplay, PullRequestMergeability,
    PullRequestReviewerDisplay, PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};
use store::{
    CommitOid, CredentialReference, OutboxState, PULL_REQUEST_LIST_LIMIT,
    ProviderAccountRegistration, PullRequestCacheRegistration, PullRequestRecord, PullRequestState,
    PullRequestSyncScope, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    draft_comment, open_store, provider_account, provider_repository, pull_request, review_draft,
    scratch, seed_chain, seeded_id, seeded_oid,
};

const ACCOUNT_LOGIN: &str = "octocat";
const CONCURRENT_UPSERTS: usize = 256;

fn scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    }
}

async fn seed_provider_repository(store: &SqlStore) {
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store
        .seed_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
}

fn bulk_pull_request(
    head: &CommitOid,
    number: i32,
    state: PullRequestState,
    provider_updated_at: Option<i64>,
) -> PullRequestRecord {
    let mut record = pull_request(head);
    record.id = RecordId::generate().expect("record id");
    record.remote_pull_request_id = format!("pr-{number}");
    record.number = number;
    record.title = format!("Pull Request {number}");
    record.state = state;
    record.provider_updated_at = provider_updated_at;
    record
}

async fn insert_pull_requests(store: &SqlStore, records: &[PullRequestRecord]) {
    assert!(!records.is_empty());
    for chunk in records.chunks(CONCURRENT_UPSERTS) {
        let mut pending: Vec<_> = chunk
            .iter()
            .map(|record| Box::pin(store.upsert_pull_request(record.clone())))
            .collect();
        let mut written = 0;
        std::future::poll_fn(|context| {
            pending.retain_mut(|upsert| match upsert.as_mut().poll(context) {
                Poll::Ready(outcome) => {
                    outcome.expect("pull request written");
                    written += 1;
                    false
                }
                Poll::Pending => true,
            });
            if pending.is_empty() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
        assert_eq!(written, chunk.len());
    }
}

#[tokio::test]
async fn provider_display_survives_cache_reopen() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&store, &head).await;
    let scope = scope();
    let old = store.read_pull_request_cache(scope.clone(), None).await.expect("old cache row");
    assert!(!old.items.is_empty());
    assert_eq!(old.items[0].display, PullRequestDisplay::default());

    let mut record = pull_request(&head);
    record.display = PullRequestDisplay {
        draft: Some(false),
        author_avatar_url: Some("https://example.com/author.png".to_owned()),
        author_is_bot: true,
        head_branch: Some("feature/cache".to_owned()),
        base_branch: Some("main".to_owned()),
        ci_rollup: Some("success".to_owned()),
        ci_success_count: Some(2),
        ci_failure_count: Some(0),
        ci_cancelled_count: Some(1),
        ci_pending_count: Some(1),
        reviewers: Some(vec![PullRequestReviewerDisplay {
            kind: Some(PullRequestReviewerDisplayKind::User),
            login: "reviewer".to_owned(),
            avatar_url: Some("https://example.com/reviewer.png".to_owned()),
            state: Some(PullRequestReviewerDisplayState::ChangesRequested),
        }]),
        assignees: None,
        comment_count: Some(4),
        additions: Some(12),
        deletions: Some(3),
        changed_file_count: Some(2),
        labels: Some(vec![PullRequestLabelDisplay {
            name: "ready".to_owned(),
            color: Some("#abcdef".to_owned()),
        }]),
        description: Some("Review this change".to_owned()),
        stack_position: Some(2),
        stack_size: Some(3),
        stack_name: None,
        created_at: Some(1_700_000_000),
        closed_at: None,
        mergeability: Some(PullRequestMergeability::Mergeable),
    };
    store.upsert_pull_request(record.clone()).await.expect("write display");
    drop(store);
    let reopened = open_store(directory.path());
    let snapshot = reopened.read_pull_request_cache(scope, None).await.expect("reopened cache");
    assert!(!snapshot.items.is_empty());
    let restored = snapshot.items.iter().find(|item| item.id == record.id).expect("record");
    assert_eq!(restored.display, record.display);
}

#[tokio::test]
async fn repository_outbox_replay_resolves_a_pull_request_beyond_the_list_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");
    let repository_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED);
    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit");
    let records: Vec<PullRequestRecord> = (1..=limit + 1)
        .map(|number| {
            bulk_pull_request(
                &head,
                i32::try_from(number).expect("fixture number"),
                PullRequestState::Open,
                None,
            )
        })
        .collect();
    insert_pull_requests(&store, &records).await;
    assert!(records.len() > limit);
    let beyond = records.last().expect("pull request beyond the cap");
    let queued = store
        .enqueue_outbox(
            beyond.id.as_str().to_owned(),
            OutboxEnqueue {
                idempotency_key: "beyond-cap".to_owned(),
                expected_head: head.as_str().to_owned(),
                operation: OutboxOperation::Comment(ProviderIssueCommentRequest {
                    repository: ProviderRepository {
                        connection_id: "connection".to_owned(),
                        remote_id: "1".to_owned(),
                        full_path: "group/repository".to_owned(),
                        web_url: "https://example.test/group/repository".to_owned(),
                        can_write: true,
                    },
                    number: 1,
                    body: "note".to_owned(),
                }),
            },
            BASE_TIMESTAMP,
        )
        .await
        .expect("operation queued");

    let identities =
        store.list_pull_request_identities(repository_id.clone()).await.expect("identities");
    assert_eq!(identities.len(), records.len());
    assert!(identities.contains(&(beyond.id.clone(), beyond.number)));

    let outbox = store.list_repository_outbox(repository_id.clone()).await.expect("outbox");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].0, beyond.number);
    assert_eq!(outbox[0].1.idempotency_key, queued.idempotency_key);

    let by_number = store
        .find_pull_request_by_provider_repository_and_number(repository_id.clone(), beyond.number)
        .await
        .expect("lookup by number")
        .expect("pull request beyond the cap");
    assert_eq!(by_number.id, beyond.id);
    let by_remote = store
        .find_pull_request_by_provider_repository_and_remote_id(
            repository_id,
            beyond.remote_pull_request_id.clone(),
        )
        .await
        .expect("lookup by remote id")
        .expect("pull request beyond the cap");
    assert_eq!(by_remote.id, beyond.id);
}

#[tokio::test]
async fn test_registration_mismatch_is_refused_without_new_account() {
    let dir = scratch();
    let store = open_store(dir.path());

    let base_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "acct-mismatch".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/base").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "repo-mismatch".to_string(),
        display_name: "org/repo".to_string(),
        full_path: "org/repo".to_string(),
    };

    let registered = store.register_pull_request_cache(base_registration.clone()).await.unwrap();
    assert_eq!(registered.account.remote_account_id, "acct-mismatch");

    let mut dep_mismatch = base_registration.clone();
    dep_mismatch.deployment = StoredDeployment::SelfHosted;
    assert!(store.register_pull_request_cache(dep_mismatch).await.is_err());

    let mut cred_mismatch = base_registration.clone();
    cred_mismatch.credential_reference =
        CredentialReference::parse("keychain:github.com/different").unwrap();
    assert!(store.register_pull_request_cache(cred_mismatch).await.is_err());

    let after_accounts = store.list_provider_accounts().await.unwrap();
    assert_eq!(after_accounts.len(), 1);
    assert!(after_accounts.iter().all(|account| account.remote_account_id == "acct-mismatch"));
}

#[tokio::test]
async fn test_rebind_explicit_cas_and_retained_chain() {
    let dir = scratch();
    let store = open_store(dir.path());
    let head = seeded_oid("aa");
    seed_chain(&store, &head).await;

    let original_account = provider_account();
    let original_repo = provider_repository();
    let original_pr = pull_request(&head);
    let draft = review_draft(&head, OutboxState::Queued);
    store.save_review_draft(draft.clone(), Vec::new(), None).await.unwrap();
    let comment = draft_comment(DRAFT_COMMENT_ID_SEED, &head);
    store.append_draft_comment(comment.clone()).await.unwrap();

    let replacement_cred = CredentialReference::parse("keychain:github.com/rebound-token").unwrap();

    let mut stale_expected = original_account.clone();
    stale_expected.credential_reference =
        CredentialReference::parse("keychain:github.com/stale").unwrap();
    let stale_err =
        store.rebind_pull_request_cache_account(stale_expected, replacement_cred.clone()).await;
    assert!(stale_err.is_err());

    let mut wrong_host = original_account.clone();
    wrong_host.host =
        store::ProviderHost::parse("github.enterprise.com").expect("fixture provider host");
    assert!(
        store
            .rebind_pull_request_cache_account(wrong_host, replacement_cred.clone())
            .await
            .is_err()
    );

    let rebound = store
        .rebind_pull_request_cache_account(original_account.clone(), replacement_cred.clone())
        .await
        .unwrap();
    assert_eq!(rebound.id, original_account.id);
    assert_eq!(rebound.credential_reference, replacement_cred);

    let fetched_account =
        store.find_provider_account(original_account.id.clone()).await.unwrap().unwrap();
    assert_eq!(fetched_account.id, original_account.id);
    assert_eq!(fetched_account.credential_reference, replacement_cred);

    let fetched_repo =
        store.find_provider_repository(original_repo.id.clone()).await.unwrap().unwrap();
    assert_eq!(fetched_repo.id, original_repo.id);
    assert_eq!(fetched_repo.provider_account_id, original_account.id);

    let fetched_pr = store.find_pull_request(original_pr.id.clone()).await.unwrap().unwrap();
    assert_eq!(fetched_pr.id, original_pr.id);

    let fetched_draft = store.find_review_draft(draft.id.clone()).await.unwrap().unwrap();
    assert_eq!(fetched_draft.id, draft.id);

    let comments = store.list_draft_comments(draft.id.clone()).await.unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].comment.id, comment.id);

    let registration_after_rebind = PullRequestCacheRegistration {
        provider_kind: original_account.provider_kind,
        deployment: original_account.deployment,
        host: original_account.host.clone(),
        origin: original_account.origin.clone(),
        remote_account_id: original_account.remote_account_id.clone(),
        credential_reference: replacement_cred.clone(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: original_repo.remote_repository_id.clone(),
        display_name: original_repo.display_name.clone(),
        full_path: original_repo.full_path.clone(),
    };
    let post_rebind_result =
        store.register_pull_request_cache(registration_after_rebind).await.unwrap();
    assert_eq!(post_rebind_result.account.id, original_account.id);
    assert_eq!(post_rebind_result.repository.id, original_repo.id);
}

#[tokio::test]
async fn test_snapshot_rejects_cursor_after_upsert_moves_item_across_page_boundary() {
    let dir = scratch();
    let store = open_store(dir.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");

    let scope = scope();
    let expected_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    let records: Vec<PullRequestRecord> = (0..expected_rows)
        .map(|index| {
            bulk_pull_request(
                &head,
                i32::try_from(index + 1).expect("fixture number"),
                PullRequestState::Open,
                Some(BASE_TIMESTAMP),
            )
        })
        .collect();
    insert_pull_requests(&store, &records).await;
    assert_eq!(records.len(), expected_rows);

    let unsynced_page1 = store.read_pull_request_cache(scope.clone(), None).await.unwrap();
    assert_eq!(unsynced_page1.items.len(), expected_rows - 1);
    let unsynced_cursor = unsynced_page1.next_cursor.expect("next page cursor");
    let mut unsynced_moved = unsynced_page1.items.first().expect("first page item").clone();
    unsynced_moved.provider_updated_at = Some(BASE_TIMESTAMP - 1);
    store.upsert_pull_request(unsynced_moved).await.unwrap();
    assert_domain_refusal(
        store.read_pull_request_cache(scope.clone(), Some(unsynced_cursor)).await,
        "cursor revision changed",
    );

    let started = store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();
    assert_eq!(started.revision, 0);

    let page1 = store.read_pull_request_cache(scope.clone(), None).await.unwrap();
    assert_eq!(page1.items.len(), expected_rows - 1);
    let cursor = page1.next_cursor.expect("next page cursor");
    let mut moved = page1.items.first().expect("first page item").clone();
    moved.provider_updated_at = Some(BASE_TIMESTAMP - 2);
    store.upsert_pull_request(moved).await.unwrap();

    let current =
        store.find_pull_request_sync_state(scope.clone()).await.unwrap().expect("sync state");
    assert_eq!(current.revision, started.revision + 1);
    assert_domain_refusal(
        store.read_pull_request_cache(scope, Some(cursor)).await,
        "cursor revision changed",
    );
}

#[tokio::test]
async fn pull_request_cache_filters_state_before_applying_the_window() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");

    let scope = scope();
    let open_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    let mut records: Vec<PullRequestRecord> = (0..open_rows)
        .map(|index| {
            bulk_pull_request(
                &head,
                i32::try_from(index + 1).expect("fixture number"),
                PullRequestState::Open,
                Some(BASE_TIMESTAMP + i64::try_from(index + 1).expect("fixture timestamp")),
            )
        })
        .collect();
    records.push(bulk_pull_request(
        &head,
        i32::try_from(open_rows + 1).expect("fixture number"),
        PullRequestState::Closed,
        Some(BASE_TIMESTAMP),
    ));
    insert_pull_requests(&store, &records).await;

    let population = records.len();
    assert!(population > usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit"));
    let matching_population =
        records.iter().filter(|record| record.state == PullRequestState::Closed).count();
    assert!(matching_population >= 1);

    let snapshot = store
        .read_pull_request_cache_filtered(scope, Some(PullRequestState::Closed), None)
        .await
        .expect("filtered pull request cache");
    assert_eq!(snapshot.items.len(), matching_population);
    assert_eq!(snapshot.items[0].number, i32::try_from(open_rows + 1).expect("fixture number"));
}

fn assert_domain_refusal(outcome: Result<impl std::fmt::Debug, Error>, needle: &str) {
    match outcome {
        Ok(accepted) => panic!("the refusal was accepted: {accepted:?}"),
        Err(Error::Validation { reason }) => {
            assert!(reason.contains(needle), "refusal reason {reason} lacks {needle}")
        }
        Err(other) => panic!("the refusal produced the wrong variant: {other:?}"),
    }
}

#[tokio::test]
async fn an_account_stored_with_the_former_reference_registers_again() {
    let directory = scratch();
    let store = open_store(directory.path());
    let stored = provider_account();
    store.upsert_provider_account(stored.clone()).await.expect("account written");
    let registration = ProviderAccountRegistration {
        provider_kind: stored.provider_kind,
        deployment: stored.deployment,
        host: stored.host.clone(),
        origin: stored.origin.clone(),
        remote_account_id: stored.remote_account_id.clone(),
        credential_reference: CredentialReference::parse("keychain:renamed").expect("reference"),
        login: stored.login.clone(),
    };
    store.register_provider_account(registration.clone()).await.expect_err("still the former one");
    let unrelated = CredentialReference::parse("keychain:unrelated").expect("reference");
    store.adopt_credential_reference(registration.clone(), unrelated).await.expect("no match");
    store.register_provider_account(registration.clone()).await.expect_err("left as it was");
    store
        .adopt_credential_reference(registration.clone(), stored.credential_reference.clone())
        .await
        .expect("adopted");
    let account = store.register_provider_account(registration.clone()).await.expect("registered");
    assert_eq!(account.id, stored.id);
    assert_eq!(account.credential_reference, registration.credential_reference);
}

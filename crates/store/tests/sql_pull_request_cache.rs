// see NGG-226

use std::collections::HashSet;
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
    CommitOid, CredentialReference, OutboxState, PROVIDER_REPOSITORY_LIST_LIMIT,
    PULL_REQUEST_LIST_LIMIT, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestCacheRegistration, PullRequestRecord, PullRequestState, PullRequestSyncScope,
    RecordId, SqlStore, StoredDeployment, StoredProviderKind,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    draft_comment, open_store, provider_account, provider_repository, pull_request, review_draft,
    scratch, seed_chain, seeded_id, seeded_oid,
};

const ACCOUNT_LOGIN: &str = "octocat";
const OTHER_LOGIN: &str = "hubot";
const FLOW_OBSERVATION_STEP_SECONDS: i64 = 10;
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
        .upsert_provider_repository(provider_repository())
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
        head_branch: Some("feature/cache".to_owned()),
        base_branch: Some("main".to_owned()),
        ci_rollup: Some("success".to_owned()),
        ci_success_count: Some(2),
        ci_failure_count: Some(0),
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
async fn invalid_provider_display_counts_and_colors_are_rejected_before_cache_write() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid("aa");
    seed_chain(&store, &head).await;
    let mut record = pull_request(&head);
    record.display.comment_count = Some(-1);
    assert!(matches!(
        store.upsert_pull_request(record.clone()).await,
        Err(Error::Validation { .. })
    ));
    record.display.comment_count = None;
    record.display.labels = Some(vec![PullRequestLabelDisplay {
        name: "ready".to_owned(),
        color: Some("#nothex".to_owned()),
    }]);
    assert!(!record.display.labels.as_ref().expect("labels").is_empty());
    assert!(matches!(store.upsert_pull_request(record).await, Err(Error::Validation { .. })));
}

#[tokio::test]
async fn pull_request_listing_reports_overflow_to_review_precompute() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");
    let repository_id = seeded_id(PROVIDER_REPOSITORY_ID_SEED);
    let expected_rows = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    let records: Vec<PullRequestRecord> = (1..=expected_rows)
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
    assert_eq!(records.len(), expected_rows);
    assert!(records.len() > usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit"));

    let last = u64::try_from(records.len()).expect("last linked number");
    let titles = store
        .pull_request_titles_by_number(repository_id.clone(), [1, last, last + 1, u64::MAX].into())
        .await
        .expect("linked titles beyond the list limit");
    assert_eq!(titles.len(), 2);
    assert_eq!(titles[&1], records.first().expect("first").title);
    assert_eq!(titles[&last], records.last().expect("last").title);

    let result = store.list_pull_requests(repository_id).await;
    assert!(matches!(
        result,
        Err(Error::Store { operation: "pull_request_list", detail, .. })
            if detail.contains("list exceeds")
    ));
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
async fn state_only_upsert_advances_pr_flow_sync_revision() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("aa")).await;
    let scope = scope();
    let initial = store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();
    let mut record = store
        .find_pull_request(seeded_id(crate::sql_support::PULL_REQUEST_ID_SEED))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.state, PullRequestState::Open);
    record.state = PullRequestState::Closed;
    store.upsert_pull_request(record.clone()).await.unwrap();
    let current = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(current.revision, initial.revision + 1);
    store.upsert_pull_request(record).await.unwrap();
    let repeated = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(repeated.revision, current.revision);
}

#[tokio::test]
async fn fetched_at_only_upsert_advances_pr_flow_sync_revision() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &seeded_oid("aa")).await;
    let scope = scope();
    let initial = store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.unwrap();
    let mut record = store
        .find_pull_request(seeded_id(crate::sql_support::PULL_REQUEST_ID_SEED))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.fetched_at, BASE_TIMESTAMP);
    record.fetched_at += FLOW_OBSERVATION_STEP_SECONDS;
    store.upsert_pull_request(record.clone()).await.unwrap();
    let current = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
    assert_eq!(current.revision, initial.revision + 1);
    store.upsert_pull_request(record).await.unwrap();
    let repeated = store.find_pull_request_sync_state(scope).await.unwrap().unwrap();
    assert_eq!(repeated.revision, current.revision);
}

#[tokio::test]
async fn test_registration_stable_first_repeat_and_rename_display() {
    let dir = scratch();
    let store = open_store(dir.path());

    let initial_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "acct-100".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/first").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "repo-200".to_string(),
        display_name: "org/repo-initial".to_string(),
        full_path: "org/repo-initial".to_string(),
    };

    let first_result =
        store.register_pull_request_cache(initial_registration.clone()).await.unwrap();
    assert_eq!(first_result.account.host.as_str(), "github.com");
    assert_eq!(first_result.account.remote_account_id, "acct-100");
    assert_eq!(first_result.repository.remote_repository_id, "repo-200");
    assert_eq!(first_result.repository.display_name, "org/repo-initial");

    let repeat_result =
        store.register_pull_request_cache(initial_registration.clone()).await.unwrap();
    assert_eq!(repeat_result.account.id, first_result.account.id);
    assert_eq!(repeat_result.repository.id, first_result.repository.id);
    assert_eq!(repeat_result.repository.display_name, "org/repo-initial");

    let mut rename_registration = initial_registration.clone();
    rename_registration.display_name = "org/repo-renamed".to_string();
    rename_registration.full_path = "org/repo-renamed".to_string();
    let rename_result = store.register_pull_request_cache(rename_registration).await.unwrap();
    assert_eq!(rename_result.account.id, first_result.account.id);
    assert_eq!(rename_result.repository.id, first_result.repository.id);
    assert_eq!(rename_result.repository.display_name, "org/repo-renamed");
    assert_eq!(rename_result.repository.full_path, "org/repo-renamed");

    let accounts = store.list_provider_accounts().await.unwrap();
    let expected_accounts = 1;
    assert_eq!(accounts.len(), expected_accounts);

    let listing = store.list_provider_repositories(first_result.account.id.clone()).await.unwrap();
    assert!(!listing.has_more, "one registered repository cannot overflow the page");
    let repos = listing.repositories;
    let expected_repos = 1;
    assert_eq!(repos.len(), expected_repos);
    assert_eq!(repos[0].display_name, "org/repo-renamed");
    assert_eq!(repos[0].full_path, "org/repo-renamed");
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
    store.save_review_draft(draft.clone(), Vec::new()).await.unwrap();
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
async fn test_snapshot_empty_unknown_scope_pagination_and_revision_refusal() {
    let dir = scratch();
    let store = open_store(dir.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");

    let valid_scope = scope();

    let unknown_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: RecordId::generate().expect("record id"),
    };
    let unknown_err = store.read_pull_request_cache(unknown_scope, None).await;
    assert!(unknown_err.is_err());

    let empty_repo_id = RecordId::generate().expect("record id");
    let empty_repo = ProviderRepositoryRecord {
        id: empty_repo_id.clone(),
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        remote_repository_id: "empty-repo".to_string(),
        display_name: "empty/repo".to_string(),
        full_path: "empty/repo".to_string(),
    };
    store.upsert_provider_repository(empty_repo).await.unwrap();

    let empty_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: empty_repo_id.clone(),
    };
    let empty_snapshot = store.read_pull_request_cache(empty_scope.clone(), None).await.unwrap();
    assert_eq!(empty_snapshot.items.len(), 0);
    assert!(empty_snapshot.state.is_none());
    assert!(empty_snapshot.next_cursor.is_none());

    let total_rows = 4001;
    let mut expected_rows = Vec::with_capacity(total_rows);
    let mut records = Vec::with_capacity(total_rows);
    for i in 1..=total_rows {
        let provider_updated_at = if i <= 2500 {
            Some(BASE_TIMESTAMP + 2)
        } else if i <= 3500 {
            Some(BASE_TIMESTAMP + 1)
        } else {
            None
        };
        let record = bulk_pull_request(
            &head,
            i32::try_from(i).expect("fixture number"),
            PullRequestState::Open,
            provider_updated_at,
        );
        expected_rows.push((provider_updated_at, record.id.clone()));
        records.push(record);
    }
    insert_pull_requests(&store, &records).await;
    expected_rows.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    let started_at = BASE_TIMESTAMP;
    let sync_state =
        store.begin_pull_request_refresh(valid_scope.clone(), started_at).await.unwrap();
    assert_eq!(sync_state.generation, 1);
    assert_eq!(sync_state.revision, 0);

    let page1 = store.read_pull_request_cache(valid_scope.clone(), None).await.unwrap();
    let expected_page1 = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit");
    assert_eq!(page1.items.len(), expected_page1);
    assert!(page1.next_cursor.is_some());
    let cursor = page1.next_cursor.unwrap();
    assert_eq!(cursor.observed_generation(), Some(1));
    assert_eq!(cursor.observed_revision(), Some(0));
    assert_eq!(cursor.last_provider_updated_at(), Some(BASE_TIMESTAMP + 2));
    assert_eq!(cursor.last_id(), &page1.items.last().expect("first page item").id);

    let page2 =
        store.read_pull_request_cache(valid_scope.clone(), Some(cursor.clone())).await.unwrap();
    let expected_page2 = expected_page1;
    assert_eq!(page2.items.len(), expected_page2);
    let cursor2 = page2.next_cursor.unwrap();
    assert_eq!(cursor2.last_provider_updated_at(), None);
    assert_eq!(cursor2.last_id(), &page2.items.last().expect("second page item").id);

    let page3 = store.read_pull_request_cache(valid_scope.clone(), Some(cursor2)).await.unwrap();
    let expected_page3 = 1;
    assert_eq!(page3.items.len(), expected_page3);
    assert!(page3.next_cursor.is_none());

    let mut seen_ids = HashSet::with_capacity(total_rows);
    let actual_rows: Vec<_> =
        page1.items.into_iter().chain(page2.items).chain(page3.items).collect();
    assert_eq!(actual_rows.len(), total_rows);
    for (actual, expected) in actual_rows.iter().zip(&expected_rows) {
        assert_eq!(actual.provider_updated_at, expected.0);
        assert_eq!(actual.id, expected.1);
        assert!(seen_ids.insert(actual.id.clone()));
    }
    assert_eq!(seen_ids.len(), total_rows);

    let wrong_scope_cursor_err =
        store.read_pull_request_cache(empty_scope, Some(cursor.clone())).await;
    assert!(wrong_scope_cursor_err.is_err());

    store.begin_pull_request_refresh(valid_scope.clone(), started_at + 100).await.unwrap();
    let changed_revision_err = store.read_pull_request_cache(valid_scope, Some(cursor)).await;
    assert!(changed_revision_err.is_err());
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
async fn test_unsynced_cursor_tracks_sort_key_writes_without_sync_state() {
    let dir = scratch();
    let store = open_store(dir.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");

    let scope = scope();
    let extra = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("page limit") + 1;
    let records: Vec<PullRequestRecord> = (0..extra)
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
    assert_eq!(records.len(), extra);

    let first_page = store.read_pull_request_cache(scope.clone(), None).await.unwrap();
    assert!(first_page.state.is_none());
    let cursor = first_page.next_cursor.expect("next page");
    let mut renamed = first_page.items.first().expect("first page item").clone();
    renamed.title = "renamed".to_owned();
    store.upsert_pull_request(renamed.clone()).await.unwrap();
    assert_eq!(
        store
            .read_pull_request_cache(scope.clone(), Some(cursor.clone()))
            .await
            .unwrap()
            .items
            .len(),
        1
    );

    renamed.provider_updated_at = Some(BASE_TIMESTAMP + 1);
    store.upsert_pull_request(renamed).await.unwrap();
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

#[tokio::test]
async fn test_snapshot_orders_provider_recency_with_id_ties_and_nulls() {
    let dir = scratch();
    let store = open_store(dir.path());
    seed_provider_repository(&store).await;
    let head = seeded_oid("aa");

    let scope = scope();
    let timestamps = [
        Some(1),
        Some(3),
        Some(2),
        Some(3),
        None,
        Some(2),
        Some(1),
        Some(3),
        None,
        Some(2),
        Some(1),
        None,
    ];
    let expected_rows = [2, 4, 8, 3, 6, 10, 1, 7, 11, 5, 9, 12];
    let expected_seeded_rows = 12;
    assert_eq!(timestamps.len(), expected_seeded_rows);
    assert_eq!(expected_rows.len(), expected_seeded_rows);

    for (index, timestamp) in timestamps.iter().enumerate() {
        let number = i32::try_from(index + 1).expect("fixture number");
        let mut record = pull_request(&head);
        record.id = seeded_id(&format!("{:02x}", number));
        record.remote_pull_request_id = format!("pr-{number}");
        record.number = number;
        record.provider_updated_at = *timestamp;
        store.upsert_pull_request(record).await.unwrap();
    }

    let seeded_rows =
        store.list_pull_requests(seeded_id(PROVIDER_REPOSITORY_ID_SEED)).await.unwrap().len();
    assert_eq!(seeded_rows, expected_seeded_rows);

    let snapshot = store.read_pull_request_cache(scope, None).await.unwrap();
    assert_eq!(snapshot.items.len(), seeded_rows);
    assert!(snapshot.next_cursor.is_none());
    let actual_rows: Vec<_> = snapshot.items.iter().map(|record| record.number).collect();
    assert_eq!(actual_rows, expected_rows);
}

#[tokio::test]
async fn test_targets_pagination_multi_scope_and_no_secrets() {
    let dir = scratch();
    let store = open_store(dir.path());

    let empty_targets = store.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(empty_targets.targets.len(), 0);
    assert!(empty_targets.next_cursor.is_none());

    let acct1_id = RecordId::generate().expect("record id");
    let acct1 = ProviderAccountRecord {
        id: acct1_id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "user-alpha".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/secret1").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
    };
    store.upsert_provider_account(acct1).await.unwrap();

    let acct2_id = RecordId::generate().expect("record id");
    let acct2 = ProviderAccountRecord {
        id: acct2_id.clone(),
        provider_kind: StoredProviderKind::GitLab,
        deployment: StoredDeployment::SelfHosted,
        host: store::ProviderHost::parse("gitlab.local").expect("fixture provider host"),
        origin: format!("https://{}:443", "gitlab.local"),
        remote_account_id: "user-beta".to_string(),
        credential_reference: CredentialReference::parse("keychain:gitlab.local/secret2").unwrap(),
        login: Some(OTHER_LOGIN.to_string()),
    };
    store.upsert_provider_account(acct2).await.unwrap();

    let total_targets = 2001;
    for i in 1..=total_targets {
        let owner_id = if i <= 1000 { &acct1_id } else { &acct2_id };
        let display = format!("repo/item-{i}");
        store
            .upsert_provider_repository(ProviderRepositoryRecord {
                id: RecordId::generate().expect("record id"),
                provider_account_id: owner_id.clone(),
                remote_repository_id: format!("remote-repo-{i}"),
                display_name: display.clone(),
                full_path: display,
            })
            .await
            .unwrap();
    }

    let page1 = store.list_pull_request_cache_targets(None).await.unwrap();
    let expected_page1 = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT).expect("page limit");
    assert_eq!(page1.targets.len(), expected_page1);
    assert!(page1.next_cursor.is_some());

    let page2 = store.list_pull_request_cache_targets(page1.next_cursor.clone()).await.unwrap();
    let expected_page2 = 1;
    assert_eq!(page2.targets.len(), expected_page2);
    assert!(page2.next_cursor.is_none());

    let mut seen_ids = HashSet::with_capacity(total_targets);
    let mut previous_id = None;
    for target in page1.targets.iter().chain(page2.targets.iter()) {
        if let Some(prev) = previous_id {
            assert!(prev < target.provider_repository_id);
        }
        previous_id = Some(target.provider_repository_id.clone());
        assert!(seen_ids.insert(target.provider_repository_id.clone()));
    }
    assert_eq!(seen_ids.len(), total_targets);

    let sample = &page1.targets[0];
    assert!(!sample.host.as_str().is_empty());
    assert!(!sample.remote_account_id.is_empty());
    assert!(!sample.remote_repository_id.is_empty());
    assert!(!sample.display_name.is_empty());
}

#[tokio::test]
async fn test_async_sql_store_end_to_end() {
    let dir = scratch();
    let store = open_store(dir.path());
    let registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "async-user".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/async-init").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "async-repo-1".to_string(),
        display_name: "async/repo".to_string(),
        full_path: "async/repo".to_string(),
    };
    let registered = store.register_pull_request_cache(registration).await.unwrap();
    assert_eq!(registered.account.host.as_str(), "github.com");
    assert_eq!(registered.repository.display_name, "async/repo");

    let replacement_cred = CredentialReference::parse("keychain:github.com/async-rebound").unwrap();
    let rebound = store
        .rebind_pull_request_cache_account(registered.account.clone(), replacement_cred.clone())
        .await
        .unwrap();
    assert_eq!(rebound.id, registered.account.id);
    assert_eq!(rebound.credential_reference, replacement_cred);

    let scope = PullRequestSyncScope {
        provider_account_id: registered.account.id.clone(),
        provider_repository_id: registered.repository.id.clone(),
    };
    let snapshot = store.read_pull_request_cache(scope, None).await.unwrap();
    assert_eq!(snapshot.items.len(), 0);
    assert!(snapshot.state.is_none());
    assert!(snapshot.next_cursor.is_none());

    let targets = store.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert_eq!(targets.targets[0].provider_repository_id, registered.repository.id);
    assert!(targets.next_cursor.is_none());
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

// see NGG-344: the cache write goes through the typed upsert, so both natural
// keys refuse in the domain instead of surfacing a backend constraint.
#[tokio::test]
async fn test_registration_refuses_a_full_path_owned_by_another_repository_of_the_account() {
    let dir = scratch();
    let store = open_store(dir.path());

    let first_registration = PullRequestCacheRegistration {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("fixture provider host"),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "acct-full-path".to_string(),
        credential_reference: CredentialReference::parse("keychain:github.com/full").unwrap(),
        login: Some(ACCOUNT_LOGIN.to_string()),
        remote_repository_id: "repo-first".to_string(),
        display_name: "org/shared-path".to_string(),
        full_path: "org/shared-path".to_string(),
    };
    let registered = store.register_pull_request_cache(first_registration.clone()).await.unwrap();
    assert_eq!(registered.repository.full_path, "org/shared-path");

    let mut colliding_registration = first_registration.clone();
    colliding_registration.remote_repository_id = "repo-second".to_string();
    assert_ne!(
        colliding_registration.remote_repository_id, first_registration.remote_repository_id,
        "the collision must come from full_path, not from the remote repository id"
    );
    assert_eq!(colliding_registration.full_path, first_registration.full_path);

    assert_domain_refusal(
        store.register_pull_request_cache(colliding_registration).await,
        "full path",
    );

    let listing = store.list_provider_repositories(registered.account.id.clone()).await.unwrap();
    assert!(!listing.has_more);
    let expected_repos = 1;
    assert_eq!(listing.repositories.len(), expected_repos, "repos: {:?}", listing.repositories);
    assert_eq!(listing.repositories[0].id, registered.repository.id);
    assert_eq!(listing.repositories[0].remote_repository_id, "repo-first");
}

// see NGG-226

use std::collections::HashMap;

use shared_errors::Error;
use shared_types::pull_request_change_size::ChangeSizeStatus;
use store::{
    AnchorState, CommitOid, DraftCommentRecord, MAX_LABEL_BYTES, MAX_PULL_REQUEST_LABELS,
    MAX_PULL_REQUEST_PAGE_SIZE, MAX_SERIALIZED_LABELS_JSON_BYTES, MAX_TEXT_FIELD_BYTES,
    PullRequestObservation, PullRequestPage, PullRequestReviewDecision, PullRequestState,
    PullRequestSyncFailure, PullRequestSyncScope, PullRequestSyncStatus, RecordId,
    ReviewDraftRecord, ReviewDraftState, SqlStore, StoredProviderKind,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    PULL_REQUEST_ID_SEED, REVIEW_DRAFT_ID_SEED, draft_comment, open_store, provider_account,
    provider_repository, pull_request, repository, review_draft, scratch, seed_chain, seeded_id,
    seeded_oid,
};

const FIRST_HEAD_SEED: &str = "aa";
const SECOND_HEAD_SEED: &str = "bb";
const MULTI_PAGE_TOTAL_ITEMS: usize = 120;
const MULTI_PAGE_FIRST_SLICE: usize = 75;
const MULTI_PAGE_SECOND_START: usize = 55;
const OVERLAP_ITEMS: usize = MULTI_PAGE_FIRST_SLICE - MULTI_PAGE_SECOND_START;
const ROLLBACK_INITIAL_ITEMS: usize = 3;
const TIME_STEP_SECONDS: i64 = 10;
const FUTURE_RETRY_TIMESTAMP: i64 = i64::MAX;
const DUE_RETRY_TIMESTAMP: i64 = 0;
const OVERSIZED_FIELD_LENGTH: usize = MAX_TEXT_FIELD_BYTES + 1;
const OVERSIZED_PAGE_LENGTH: usize = MAX_PULL_REQUEST_PAGE_SIZE + 1;
const SECONDARY_REPO_FULL_PATH: &str = "exploshot/secondary-repo";
const PROVIDER_FAILURE_CODE: &str = "provider";
const PROVIDER_FAILURE_MESSAGE: &str = "Provider request failed";

fn provider_failure() -> PullRequestSyncFailure {
    PullRequestSyncFailure::provider(PROVIDER_FAILURE_CODE, None, PROVIDER_FAILURE_MESSAGE)
}

async fn gitlab_account(store: &SqlStore) {
    let mut account = provider_account();
    account.provider_kind = StoredProviderKind::GitLab;
    store.upsert_provider_account(account).await.expect("GitLab account stored");
}

fn primary_sync_scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    }
}

async fn assert_pull_request_flow_facts_survive_store_round_trip_and_reopen() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store.find_pull_request(id.clone()).await.unwrap().unwrap();
    record.state = PullRequestState::Merged;
    record.facts.created_at = Some(BASE_TIMESTAMP - 300);
    record.facts.closed_at = Some(BASE_TIMESTAMP - 100);
    record.facts.first_review_at = Some(BASE_TIMESTAMP - 200);
    record.facts.review_rounds = Some(3);
    store.upsert_pull_request(record.clone()).await.unwrap();
    drop(store);
    let store = open_store(directory.path());
    let persisted = store.find_pull_request(id.clone()).await.unwrap().unwrap();
    assert_eq!(persisted.facts.created_at, record.facts.created_at);
    assert_eq!(persisted.facts.closed_at, record.facts.closed_at);
    assert_eq!(persisted.facts.first_review_at, record.facts.first_review_at);
    assert_eq!(persisted.facts.review_rounds, record.facts.review_rounds);
    record.state = PullRequestState::Open;
    record.facts.closed_at = None;
    store.upsert_pull_request(record.clone()).await.unwrap();
    let reopened = store.find_pull_request(id.clone()).await.unwrap().unwrap();
    assert_eq!(reopened.facts.closed_at, None);
}

#[tokio::test]
async fn changed_head_clears_cached_change_size_when_the_new_diff_is_absent() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.additions = Some(12);
    record.facts.deletions = Some(3);
    record.facts.change_size_head_oid = Some(first_head.clone());
    store.upsert_pull_request(record.clone()).await.expect("cached change size stored");

    record.head_oid = second_head;
    record.facts.additions = None;
    record.facts.deletions = None;
    record.facts.change_size_head_oid = None;
    store.upsert_pull_request(record.clone()).await.expect("new head stored");
    let stored = store
        .find_pull_request(id.clone())
        .await
        .expect("updated pull request lookup")
        .expect("updated pull request exists");
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_head_oid, Some(first_head));
    assert_pull_request_flow_facts_survive_store_round_trip_and_reopen().await;
}

#[tokio::test]
async fn changed_base_clears_old_size_and_stores_an_absent_diff_for_the_new_key() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let first_base = seeded_oid(SECOND_HEAD_SEED);
    let second_base = seeded_oid("cc");
    seed_chain(&store, &head).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.base_oid = Some(first_base.clone());
    record.facts.additions = Some(12);
    record.facts.deletions = Some(3);
    record.facts.change_size_head_oid = Some(head.clone());
    record.facts.change_size_base_oid = Some(first_base);
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    store.upsert_pull_request(record.clone()).await.expect("first size");

    record.base_oid = Some(second_base.clone());
    record.facts.additions = None;
    record.facts.deletions = None;
    record.facts.change_size_base_oid = Some(second_base.clone());
    store.upsert_pull_request(record.clone()).await.expect("capped size");
    let stored = store
        .find_pull_request(id.clone())
        .await
        .expect("updated pull request lookup")
        .expect("updated pull request exists");
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_head_oid, Some(head));
    assert_eq!(stored.facts.change_size_base_oid, Some(second_base));
}

#[tokio::test]
async fn capped_gitlab_change_size_is_settled_for_the_recorded_head() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let next_head = seeded_oid(SECOND_HEAD_SEED);
    let base = seeded_oid("cc");
    seed_chain(&store, &head).await;
    gitlab_account(&store).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.base_oid = Some(base.clone());
    record.facts.has_conflict = Some(false);
    record.facts.presence.has_conflict = true;
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    record.facts.change_size_head_oid = Some(head.clone());
    record.facts.change_size_base_oid = Some(base);
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    store.upsert_pull_request(record.clone()).await.expect("capped size stored");

    let targets = store.list_pull_request_cache_targets(None).await.expect("cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(!targets.targets[0].needs_fact_refresh);
    let stored = store
        .find_pull_request(id.clone())
        .await
        .expect("capped pull request lookup")
        .expect("capped pull request exists");
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_head_oid, Some(head));

    for state in [PullRequestState::Closed, PullRequestState::Merged] {
        record.state = state;
        record.facts.change_size_status = None;
        store.upsert_pull_request(record.clone()).await.expect("closed change size missing");
        let closed =
            store.list_pull_request_cache_targets(None).await.expect("closed cache targets");
        assert_eq!(closed.targets.len(), targets.targets.len());
        assert!(!closed.targets[0].needs_fact_refresh);
    }

    record.state = PullRequestState::Open;
    record.head_oid = next_head;
    record.facts.change_size_head_oid = None;
    record.facts.change_size_base_oid = None;
    record.facts.change_size_status = None;
    record.facts.presence.additions = false;
    record.facts.presence.deletions = false;
    store.upsert_pull_request(record.clone()).await.expect("new head stored");
    let changed = store.list_pull_request_cache_targets(None).await.expect("changed head targets");
    assert_eq!(changed.targets.len(), targets.targets.len());
    assert!(changed.targets[0].needs_fact_refresh);
}

#[tokio::test]
async fn unknown_gitlab_conflict_is_requeued_only_after_the_head_changes() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;
    gitlab_account(&store).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.change_size_head_oid = Some(first_head.clone());
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    store.upsert_pull_request(record.clone()).await.expect("pending conflict stored");
    let pending = store.list_pull_request_cache_targets(None).await.expect("pending cache targets");
    assert_eq!(pending.targets.len(), 1);
    assert!(pending.targets[0].needs_fact_refresh);

    record.facts.conflict_attempt_head_oid = Some(first_head.clone());
    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    store.upsert_pull_request(record.clone()).await.expect("attempted conflict stored");
    let attempted = store
        .find_pull_request(id.clone())
        .await
        .expect("attempted pull request lookup")
        .expect("attempted pull request exists");
    assert_eq!(attempted.facts.has_conflict, None);
    assert_eq!(attempted.facts.conflict_attempt_head_oid, Some(first_head));
    let settled = store.list_pull_request_cache_targets(None).await.expect("settled cache targets");
    assert_eq!(settled.targets.len(), pending.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);

    record.head_oid = second_head.clone();
    record.facts.change_size_head_oid = Some(second_head);
    record.facts.change_size_status = None;
    store.upsert_pull_request(record.clone()).await.expect("new head stored");
    let changed = store.list_pull_request_cache_targets(None).await.expect("changed cache targets");
    assert_eq!(changed.targets.len(), pending.targets.len());
    assert!(changed.targets[0].needs_fact_refresh);
}

#[tokio::test]
async fn pending_gitlab_conflict_refresh_is_due_only_after_retry_timestamp() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    gitlab_account(&store).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head.clone());
    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    record.facts.change_size_head_oid = Some(head);
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    store.upsert_pull_request(record.clone()).await.expect("pending conflict stored");
    let waiting = store.list_pull_request_cache_targets(None).await.expect("waiting cache targets");
    assert_eq!(waiting.targets.len(), 1);
    assert!(!waiting.targets[0].needs_fact_refresh);
    let scope = primary_sync_scope();
    let waiting_snapshot =
        store.read_pull_request_cache(scope.clone(), None).await.expect("waiting cache");
    assert_eq!(waiting_snapshot.items.len(), 1);
    assert!(!waiting_snapshot.needs_fact_refresh);

    record.facts.conflict_retry_after = Some(DUE_RETRY_TIMESTAMP);
    store.upsert_pull_request(record.clone()).await.expect("due conflict stored");
    let due = store.list_pull_request_cache_targets(None).await.expect("due cache targets");
    assert_eq!(due.targets.len(), waiting.targets.len());
    assert!(due.targets[0].needs_fact_refresh);
    let due_snapshot = store.read_pull_request_cache(scope.clone(), None).await.expect("due cache");
    assert_eq!(due_snapshot.items.len(), waiting_snapshot.items.len());
    assert!(due_snapshot.needs_fact_refresh);
}

#[tokio::test]
async fn changed_gitlab_target_clears_cached_conflict_without_a_new_detail_result() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let first_base = seeded_oid(SECOND_HEAD_SEED);
    let second_base = seeded_oid("cc");
    let first_target = seeded_oid("dd");
    let second_target = seeded_oid("ee");
    seed_chain(&store, &head).await;
    gitlab_account(&store).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.base_oid = Some(first_base);
    record.facts.base_ref_name = Some("main".to_owned());
    record.facts.presence.base_ref_name = true;
    record.facts.has_conflict = Some(true);
    record.facts.conflict_target_oid = Some(first_target);
    record.facts.presence.has_conflict = true;
    record.facts.change_size_head_oid = Some(head);
    store.upsert_pull_request(record.clone()).await.expect("initial conflict stored");

    record.base_oid = Some(second_base);
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = false;
    store.upsert_pull_request(record.clone()).await.expect("changed base stored");
    let changed_base = store
        .find_pull_request(id.clone())
        .await
        .expect("changed base lookup")
        .expect("pull request exists");
    assert_eq!(changed_base.facts.has_conflict, None);
    let targets = store.list_pull_request_cache_targets(None).await.expect("cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);

    record.facts.has_conflict = Some(false);
    record.facts.presence.has_conflict = true;
    store.upsert_pull_request(record.clone()).await.expect("settled conflict stored");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = false;
    record.facts.base_ref_name = Some("release".to_owned());
    store.upsert_pull_request(record.clone()).await.expect("changed branch stored");
    let changed_branch = store
        .find_pull_request(id.clone())
        .await
        .expect("changed branch lookup")
        .expect("pull request exists");
    assert_eq!(changed_branch.facts.has_conflict, None);
    assert_eq!(changed_branch.facts.base_ref_name.as_deref(), Some("release"));
    let pending = store.list_pull_request_cache_targets(None).await.expect("pending cache targets");
    assert_eq!(pending.targets.len(), targets.targets.len());
    assert!(pending.targets[0].needs_fact_refresh);

    record.facts.has_conflict = Some(true);
    record.facts.presence.has_conflict = true;
    store.upsert_pull_request(record.clone()).await.expect("branch conflict settled");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = false;
    record.facts.conflict_target_oid = Some(second_target.clone());
    store.upsert_pull_request(record.clone()).await.expect("target commit stored");
    let changed_target = store
        .find_pull_request(id.clone())
        .await
        .expect("changed target lookup")
        .expect("pull request exists");
    assert_eq!(changed_target.facts.has_conflict, None);
    assert_eq!(changed_target.facts.conflict_target_oid, Some(second_target));
}

#[tokio::test]
async fn failed_gitlab_conflict_refresh_keeps_the_unattempted_head_queued() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    gitlab_account(&store).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.change_size_head_oid = Some(head.clone());
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    store.upsert_pull_request(record.clone()).await.expect("pending conflict stored");
    let scope = primary_sync_scope();
    let started = store
        .begin_pull_request_full_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("full refresh started");
    let failed = store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            started.revision,
            provider_failure(),
            BASE_TIMESTAMP + TIME_STEP_SECONDS,
        )
        .await
        .expect("failed refresh stored");
    assert_eq!(failed.status, PullRequestSyncStatus::Failed);
    let still_pending =
        store.list_pull_request_cache_targets(None).await.expect("pending cache targets");
    assert_eq!(still_pending.targets.len(), 1);
    assert!(still_pending.targets[0].needs_fact_refresh);
    let unchanged = store
        .find_pull_request(id.clone())
        .await
        .expect("failed pull request lookup")
        .expect("pull request exists");
    assert_eq!(unchanged.facts.conflict_attempt_head_oid, None);

    record.facts.conflict_attempt_head_oid = Some(head.clone());
    store.upsert_pull_request(record.clone()).await.expect("successful attempt stored");
    let settled = store.list_pull_request_cache_targets(None).await.expect("settled cache targets");
    assert_eq!(settled.targets.len(), still_pending.targets.len());
    assert!(settled.targets[0].needs_fact_refresh);
}

#[tokio::test]
async fn unknown_github_conflict_without_a_deadline_is_due_on_the_same_head() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    store.upsert_pull_request(record.clone()).await.expect("pending conflict stored");
    let pending = store.list_pull_request_cache_targets(None).await.expect("pending cache targets");
    assert_eq!(pending.targets.len(), 1);
    assert!(pending.targets[0].needs_fact_refresh);

    record.facts.conflict_attempt_head_oid = Some(first_head);
    store.upsert_pull_request(record.clone()).await.expect("attempted conflict stored");
    let still_due =
        store.list_pull_request_cache_targets(None).await.expect("unknown cache targets");
    assert_eq!(still_due.targets.len(), pending.targets.len());
    assert!(still_due.targets[0].needs_fact_refresh);

    record.facts.has_conflict = Some(false);
    store.upsert_pull_request(record.clone()).await.expect("definitive conflict stored");
    let settled = store.list_pull_request_cache_targets(None).await.expect("settled cache targets");
    assert_eq!(settled.targets.len(), pending.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);

    record.head_oid = second_head;
    record.facts.has_conflict = None;
    store.upsert_pull_request(record.clone()).await.expect("new head stored");
    let changed = store.list_pull_request_cache_targets(None).await.expect("changed cache targets");
    assert_eq!(changed.targets.len(), pending.targets.len());
    assert!(changed.targets[0].needs_fact_refresh);
}

#[tokio::test]
async fn github_conflict_retry_treats_a_missing_deadline_as_due() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head);
    store.upsert_pull_request(record.clone()).await.expect("unscheduled attempt stored");
    let account_id = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    assert!(store.next_conflict_retry_after(account_id.clone()).await.unwrap().is_some());
    let unscheduled = store.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(unscheduled.targets.len(), 1);
    assert!(unscheduled.targets[0].needs_fact_refresh);

    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    store.upsert_pull_request(record.clone()).await.expect("scheduled attempt stored");
    assert_eq!(
        store.next_conflict_retry_after(account_id.clone()).await.unwrap(),
        Some(FUTURE_RETRY_TIMESTAMP)
    );
    let waiting = store.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(waiting.targets.len(), 1);
    assert!(!waiting.targets[0].needs_fact_refresh);

    record.facts.conflict_retry_after = Some(DUE_RETRY_TIMESTAMP);
    store.upsert_pull_request(record.clone()).await.expect("due attempt stored");
    assert_eq!(
        store.next_conflict_retry_after(account_id.clone()).await.unwrap(),
        Some(DUE_RETRY_TIMESTAMP)
    );
    let due = store.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(due.targets.len(), 1);
    assert!(due.targets[0].needs_fact_refresh);
}

#[tokio::test]
async fn gitlab_unknown_conflict_without_a_deadline_is_due_until_definitive() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    gitlab_account(&store).await;
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store
        .find_pull_request(id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head.clone());
    record.facts.change_size_head_oid = Some(head);
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    store.upsert_pull_request(record.clone()).await.expect("unknown conflict stored");
    let targets = store.list_pull_request_cache_targets(None).await.expect("unknown cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);
    let account_id = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    assert!(store.next_conflict_retry_after(account_id.clone()).await.unwrap().is_some());

    record.facts.has_conflict = Some(false);
    store.upsert_pull_request(record.clone()).await.expect("definitive conflict stored");
    let settled = store.list_pull_request_cache_targets(None).await.expect("settled cache targets");
    assert_eq!(settled.targets.len(), targets.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);
    assert_eq!(store.next_conflict_retry_after(account_id.clone()).await.unwrap(), None);
}

#[tokio::test]
async fn full_fact_refresh_restarts_at_the_first_page_after_a_saved_cursor() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();
    let first = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("first refresh");
    let old_item = observation_item("older-pr", 23, "Old", PullRequestState::Open, &head);
    store
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: first.generation,
            expected_revision: first.revision,
            items: vec![old_item],
            next_cursor: Some("saved-first-page-cursor".to_string()),
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
        })
        .await
        .expect("saved first page");

    let full = store
        .begin_pull_request_full_refresh(scope.clone(), BASE_TIMESTAMP + TIME_STEP_SECONDS * 2)
        .await
        .expect("full refresh");
    assert_eq!(full.next_cursor, None);
    let mut refreshed = observation_item("older-pr", 23, "Old", PullRequestState::Open, &head);
    refreshed.facts.ci_status = Some("failure".to_string());
    let first_page = store
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: full.generation,
            expected_revision: full.revision,
            items: vec![refreshed],
            next_cursor: Some("fresh-second-page-cursor".to_string()),
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
        })
        .await
        .expect("refreshed first page");
    let mut seeded = store
        .find_pull_request(seeded_id(PULL_REQUEST_ID_SEED))
        .await
        .expect("seeded pull request lookup")
        .expect("seeded pull request exists");
    seeded.facts.ci_status = Some("success".to_string());
    store.upsert_pull_request(seeded).await.expect("existing cached PR marked");
    let fenced = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("sync state lookup")
        .expect("sync state exists");
    assert_eq!(fenced.revision, first_page.state.revision + 1);
    let pending =
        store.list_pull_request_cache_targets(None).await.expect("pending refresh targets");
    let target_population = pending.targets.len();
    assert!(target_population >= 1);
    assert!(pending.targets.iter().any(|target| {
        target.provider_repository_id == scope.provider_repository_id && target.needs_fact_refresh
    }));
    let complete = store
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: full.generation,
            expected_revision: fenced.revision,
            items: vec![observation_item("newer-pr", 24, "New", PullRequestState::Open, &head)],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 4,
        })
        .await
        .expect("complete full refresh");
    assert_eq!(complete.state.status, PullRequestSyncStatus::Complete);
    let refreshed_targets =
        store.list_pull_request_cache_targets(None).await.expect("completed refresh targets");
    assert!(refreshed_targets.targets.iter().any(|target| {
        target.provider_repository_id == scope.provider_repository_id && !target.needs_fact_refresh
    }));
    let stored = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("PR population");
    assert!(stored.len() >= 3);
    let first_page_fact = stored
        .iter()
        .find(|row| row.remote_pull_request_id == "older-pr")
        .expect("first page pull request")
        .facts
        .ci_status
        .clone();
    assert_eq!(first_page_fact.as_deref(), Some("failure"));
}

#[tokio::test]
async fn gitlab_stack_membership_uses_open_parent_branches_across_pages() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    gitlab_account(&store).await;
    let scope = primary_sync_scope();
    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin sync");
    let mut parent = observation_item("parent", 23, "Parent", PullRequestState::Open, &head);
    parent.facts.head_ref_name = Some("feature-parent".to_string());
    parent.facts.base_ref_name = Some("main".to_string());
    let first = store
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: started.generation,
            expected_revision: started.revision,
            items: vec![parent],
            next_cursor: Some("second-page".to_string()),
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
        })
        .await
        .expect("parent page");
    let mut child = observation_item("child", 24, "Child", PullRequestState::Open, &head);
    child.facts.head_ref_name = Some("feature-child".to_string());
    child.facts.base_ref_name = Some("feature-parent".to_string());
    let mut unrelated = observation_item("unrelated", 25, "Other", PullRequestState::Open, &head);
    unrelated.facts.base_ref_name = Some("main".to_string());
    store
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: started.generation,
            expected_revision: first.state.revision,
            items: vec![child, unrelated],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
        })
        .await
        .expect("complete page set");
    let rows =
        store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("stack rows");
    let population = rows.len();
    assert!(population >= 4);
    let stacked_of = |key: &str| {
        rows.iter().find(|row| row.remote_pull_request_id == key).map(|row| row.facts.is_stacked)
    };
    assert_eq!(stacked_of("parent"), Some(Some(false)));
    assert_eq!(stacked_of("child"), Some(Some(true)));
    assert_eq!(stacked_of("unrelated"), Some(Some(false)));

    let restarted = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + TIME_STEP_SECONDS * 3)
        .await
        .expect("next sync");
    let mut closed_parent =
        observation_item("parent", 23, "Parent", PullRequestState::Closed, &head);
    closed_parent.facts.head_ref_name = Some("feature-parent".to_string());
    closed_parent.facts.base_ref_name = Some("main".to_string());
    store
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: restarted.generation,
            expected_revision: restarted.revision,
            items: vec![closed_parent],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 4,
        })
        .await
        .expect("closed parent page");
    let child_is_stacked = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("child stack rows")
        .into_iter()
        .find(|row| row.remote_pull_request_id == "child")
        .expect("child pull request")
        .facts
        .is_stacked;
    assert_eq!(child_is_stacked, Some(false));
}

fn observation_item(
    key: &str,
    number: i32,
    title: &str,
    state: PullRequestState,
    head: &CommitOid,
) -> PullRequestObservation {
    PullRequestObservation {
        remote_pull_request_id: key.to_string(),
        number,
        title: title.to_string(),
        state,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    }
}

struct RichObservationFields<'a> {
    base: Option<&'a CommitOid>,
    author: Option<&'a str>,
    labels: Option<Vec<&'a str>>,
    review_decision: Option<PullRequestReviewDecision>,
    provider_updated_at: Option<i64>,
}

fn observation_item_rich(
    key: &str,
    number: i32,
    title: &str,
    state: PullRequestState,
    head: &CommitOid,
    rich: RichObservationFields<'_>,
) -> PullRequestObservation {
    PullRequestObservation {
        base_oid: rich.base.cloned(),
        author: rich.author.map(str::to_string),
        labels: rich.labels.map(|list| list.into_iter().map(str::to_string).collect()),
        review_decision: rich.review_decision,
        provider_updated_at: rich.provider_updated_at,
        ..observation_item(key, number, title, state, head)
    }
}

#[tokio::test]
async fn review_identity_insert_during_page_fetch_preserves_sync_revision() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    store.upsert_provider_account(provider_account()).await.expect("account stored");
    store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("provider repository stored");
    let scope = primary_sync_scope();
    let started = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("refresh started");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: started.revision,
        items: vec![observation_item("pr-22", 22, "synced title", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let review_identity = pull_request(&head);
    let resolved_id = store
        .insert_review_pull_request_if_missing(review_identity.clone())
        .await
        .expect("review identity inserted during page fetch");
    assert_eq!(resolved_id, review_identity.id);
    let in_flight = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("sync state lookup")
        .expect("sync state");
    assert_eq!(in_flight.revision, page.expected_revision);

    let outcome = store
        .ingest_pull_request_page(page.clone())
        .await
        .expect("fetched page ingested after review identity insert");
    assert_eq!(outcome.state.status, PullRequestSyncStatus::Complete);
    assert_eq!(outcome.state.revision, page.expected_revision + 1);
    let stored = store
        .find_pull_request(resolved_id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request retained");
    assert_eq!(stored.id, resolved_id);
    assert_eq!(stored.title, "synced title");
}

#[tokio::test]
async fn multi_item_page_sets_fact_refresh_per_conflict_attempt() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();
    let started = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("refresh started");
    let mut pending = observation_item("pr-22", 22, "pending", PullRequestState::Open, &head);
    pending.facts.presence.has_conflict = true;
    let mut attempted =
        observation_item("pr-attempted", 23, "attempted", PullRequestState::Open, &head);
    attempted.facts.presence.has_conflict = true;
    attempted.facts.conflict_attempt_head_oid = Some(head.clone());
    let observed_at = BASE_TIMESTAMP + TIME_STEP_SECONDS;
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: started.revision,
        items: vec![
            pending,
            attempted,
            observation_item("pr-ready", 24, "ready", PullRequestState::Open, &head),
        ],
        next_cursor: None,
        observed_at,
    };
    let outcome = store.ingest_pull_request_page(page.clone()).await.expect("page ingested");
    assert_eq!(outcome.inserted, 2);
    assert_eq!(outcome.updated, 1);

    let targets = store.list_pull_request_cache_targets(None).await.expect("cache targets");
    let target = targets
        .targets
        .iter()
        .find(|target| target.provider_repository_id == scope.provider_repository_id)
        .expect("cache target for the synced repository");
    assert!(target.needs_fact_refresh);

    let settled_directory = scratch();
    let settled = open_store(settled_directory.path());
    seed_chain(&settled, &head).await;
    let started = settled
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("settled refresh started");
    let mut attempted =
        observation_item("pr-attempted", 23, "attempted", PullRequestState::Open, &head);
    attempted.facts.presence.has_conflict = true;
    attempted.facts.conflict_attempt_head_oid = Some(head.clone());
    attempted.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    let outcome = settled
        .ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: started.generation,
            expected_revision: started.revision,
            items: vec![
                observation_item("pr-22", 22, "ready", PullRequestState::Open, &head),
                attempted,
                observation_item("pr-ready", 24, "ready", PullRequestState::Open, &head),
            ],
            next_cursor: None,
            observed_at,
        })
        .await
        .expect("settled page ingested");
    assert_eq!(outcome.inserted, 2);
    let settled_targets =
        settled.list_pull_request_cache_targets(None).await.expect("settled cache targets");
    let settled_target = settled_targets
        .targets
        .iter()
        .find(|target| target.provider_repository_id == scope.provider_repository_id)
        .expect("settled cache target");
    assert!(!settled_target.needs_fact_refresh);
}

#[tokio::test]
async fn existing_drafting_submitted_and_comment_reconciliation_under_refresh() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;

    let drafting_draft = review_draft(&first_head, ReviewDraftState::Drafting);
    let comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &first_head)];
    store
        .save_review_draft(drafting_draft.clone(), comments.to_vec())
        .await
        .expect("drafting review saved");

    let submitted_id = seeded_id("55");
    let mut submitted_draft = review_draft(&first_head, ReviewDraftState::Drafting);
    submitted_draft.id = submitted_id.clone();
    store.save_review_draft(submitted_draft.clone(), vec![]).await.expect("submitted review saved");
    store
        .transition_review_draft_state(
            submitted_id.clone(),
            ReviewDraftState::Drafting,
            ReviewDraftState::Submitting,
            BASE_TIMESTAMP + 1,
        )
        .await
        .expect("drafting to submitting");
    store
        .transition_review_draft_state(
            submitted_id.clone(),
            ReviewDraftState::Submitting,
            ReviewDraftState::Submitted,
            BASE_TIMESTAMP + 2,
        )
        .await
        .expect("submitting to submitted");

    let scope = primary_sync_scope();
    let initial_state = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("refresh begun");
    assert_eq!(initial_state.generation, 1);
    assert_eq!(initial_state.revision, 0);
    assert_eq!(initial_state.status, PullRequestSyncStatus::Partial);

    let observed_at = BASE_TIMESTAMP + TIME_STEP_SECONDS;
    let original_pr = store
        .find_pull_request(seeded_id(PULL_REQUEST_ID_SEED).clone())
        .await
        .expect("original pull request lookup")
        .expect("original pull request present");
    assert!(original_pr.facts.assignees.is_none());
    assert!(original_pr.facts.ci_status.is_none());
    let mut updated_obs =
        observation_item("pr-22", 22, "updated title", PullRequestState::Open, &second_head);
    updated_obs.facts.assignees = Some(vec!["octocat".to_string()]);
    updated_obs.facts.ci_status = Some("failure".to_string());
    updated_obs.facts.has_conflict = Some(true);
    updated_obs.facts.is_stacked = Some(true);
    updated_obs.facts.additions = Some(12);
    updated_obs.facts.deletions = Some(3);
    updated_obs.facts.presence.assignees = true;
    updated_obs.facts.presence.ci_status = true;
    updated_obs.facts.presence.has_conflict = true;
    updated_obs.facts.presence.is_stacked = true;
    updated_obs.facts.presence.additions = true;
    updated_obs.facts.presence.deletions = true;
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![updated_obs],
        next_cursor: None,
        observed_at,
    };

    let outcome = store.ingest_pull_request_page(page.clone()).await.expect("page ingested");
    assert_eq!(outcome.inserted, 0);
    assert_eq!(outcome.updated, 1);
    assert_eq!(outcome.reconciliation.advanced_drafts, 1);
    assert_eq!(outcome.reconciliation.staled_comments, 1);
    assert_eq!(outcome.state.status, PullRequestSyncStatus::Complete);
    assert_eq!(outcome.state.revision, 1);
    assert_eq!(outcome.state.last_page_at, Some(observed_at));
    assert_eq!(outcome.state.last_complete_at, Some(observed_at));

    let refreshed_drafting = store
        .find_review_draft(drafting_draft.id.clone())
        .await
        .expect("drafting draft lookup")
        .expect("drafting draft present");
    assert_eq!(refreshed_drafting.head_oid, second_head);

    let refreshed_submitted = store
        .find_review_draft(submitted_id.clone())
        .await
        .expect("submitted draft lookup")
        .expect("submitted draft present");
    assert_eq!(refreshed_submitted.head_oid, first_head);

    let stored_comments =
        store.list_draft_comments(drafting_draft.id.clone()).await.expect("comments listed");
    assert_eq!(stored_comments.len(), 1);
    assert_eq!(stored_comments[0].anchor_state, AnchorState::Stale);

    let refreshed_pr = store
        .find_pull_request(seeded_id(PULL_REQUEST_ID_SEED).clone())
        .await
        .expect("pull request lookup")
        .expect("pull request present");
    assert_eq!(refreshed_pr.head_oid, second_head);
    assert_eq!(refreshed_pr.facts.assignees, Some(vec!["octocat".to_string()]));
    assert_eq!(refreshed_pr.facts.ci_status.as_deref(), Some("failure"));
    assert_eq!(refreshed_pr.facts.has_conflict, Some(true));
    assert_eq!(refreshed_pr.facts.is_stacked, Some(true));
    assert_eq!(refreshed_pr.facts.additions, Some(12));
    assert_eq!(refreshed_pr.facts.deletions, Some(3));

    let second_refresh_time = BASE_TIMESTAMP + TIME_STEP_SECONDS * 2;
    let gen2_state = store
        .begin_pull_request_refresh(scope.clone(), second_refresh_time)
        .await
        .expect("second refresh begun");
    assert_eq!(gen2_state.generation, 2);
    assert_eq!(gen2_state.revision, 0);
    assert_eq!(gen2_state.status, PullRequestSyncStatus::Partial);
    assert_eq!(gen2_state.last_complete_at, Some(observed_at));

    let page_gen2 = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: vec![observation_item(
            "pr-22",
            22,
            "updated title",
            PullRequestState::Open,
            &second_head,
        )],
        next_cursor: None,
        observed_at: second_refresh_time + TIME_STEP_SECONDS,
    };

    let outcome_gen2 =
        store.ingest_pull_request_page(page_gen2.clone()).await.expect("gen2 page ingested");
    assert_eq!(outcome_gen2.inserted, 0);
    assert_eq!(outcome_gen2.updated, 1);
    assert_eq!(outcome_gen2.reconciliation.advanced_drafts, 0);
    assert_eq!(outcome_gen2.reconciliation.staled_comments, 0);

    let all_prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("pull requests listed");
    assert_eq!(all_prs.len(), 1);
    assert_eq!(all_prs[0].id, seeded_id(PULL_REQUEST_ID_SEED));
}

#[tokio::test]
async fn multi_page_ingestion_with_overlap_and_second_refresh_stable_ids() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;

    let scope = primary_sync_scope();
    let distinct_items: Vec<PullRequestObservation> = (0..MULTI_PAGE_TOTAL_ITEMS)
        .map(|index| {
            let number = i32::try_from(index + 1).expect("number fits i32");
            observation_item(
                &format!("batch-pr-{index:04}"),
                number,
                &format!("Title for PR {index}"),
                PullRequestState::Open,
                &head,
            )
        })
        .collect();

    assert!(distinct_items.len() >= 101);
    assert_eq!(distinct_items.len(), MULTI_PAGE_TOTAL_ITEMS);

    let page1_items = distinct_items[..MULTI_PAGE_FIRST_SLICE].to_vec();
    let page2_items = distinct_items[MULTI_PAGE_SECOND_START..].to_vec();
    assert_eq!(page1_items.len(), MULTI_PAGE_FIRST_SLICE);
    assert_eq!(page2_items.len(), MULTI_PAGE_TOTAL_ITEMS - MULTI_PAGE_SECOND_START);

    let refresh_time = BASE_TIMESTAMP;
    store.begin_pull_request_refresh(scope.clone(), refresh_time).await.expect("refresh begun");

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: page1_items,
        next_cursor: Some("cursor-page-2".to_string()),
        observed_at: refresh_time + TIME_STEP_SECONDS,
    };
    let outcome1 = store.ingest_pull_request_page(page1.clone()).await.expect("page 1 ingested");
    assert_eq!(outcome1.inserted, MULTI_PAGE_FIRST_SLICE);
    assert_eq!(outcome1.updated, 0);
    assert_eq!(outcome1.state.status, PullRequestSyncStatus::Partial);
    assert_eq!(outcome1.state.revision, 1);
    assert_eq!(outcome1.state.next_cursor, Some("cursor-page-2".to_string()));

    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 1,
        items: page2_items,
        next_cursor: None,
        observed_at: refresh_time + TIME_STEP_SECONDS * 2,
    };
    let outcome2 = store.ingest_pull_request_page(page2.clone()).await.expect("page 2 ingested");
    let expected_new = MULTI_PAGE_TOTAL_ITEMS - MULTI_PAGE_FIRST_SLICE;
    assert_eq!(outcome2.inserted, expected_new);
    assert_eq!(outcome2.updated, OVERLAP_ITEMS);
    assert_eq!(outcome2.state.status, PullRequestSyncStatus::Complete);
    assert_eq!(outcome2.state.revision, 2);

    let prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("pull requests listed");
    let initial_count = prs.len();
    assert!(initial_count >= MULTI_PAGE_TOTAL_ITEMS);
    let original_ids: HashMap<String, RecordId> =
        prs.iter().map(|pr| (pr.remote_pull_request_id.clone(), pr.id.clone())).collect();
    assert_eq!(original_ids.len(), initial_count);

    let second_refresh_time = BASE_TIMESTAMP + TIME_STEP_SECONDS * 10;
    store
        .begin_pull_request_refresh(scope.clone(), second_refresh_time)
        .await
        .expect("second refresh begun");

    let refresh2_page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: distinct_items[..MULTI_PAGE_FIRST_SLICE].to_vec(),
        next_cursor: Some("cursor-page-2".to_string()),
        observed_at: second_refresh_time + TIME_STEP_SECONDS,
    };
    let ref2_outcome1 = store
        .ingest_pull_request_page(refresh2_page1.clone())
        .await
        .expect("refresh2 page 1 ingested");
    assert_eq!(ref2_outcome1.inserted, 0);
    assert_eq!(ref2_outcome1.updated, MULTI_PAGE_FIRST_SLICE);

    let refresh2_page2 = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 1,
        items: distinct_items[MULTI_PAGE_SECOND_START..].to_vec(),
        next_cursor: None,
        observed_at: second_refresh_time + TIME_STEP_SECONDS * 2,
    };
    let ref2_outcome2 = store
        .ingest_pull_request_page(refresh2_page2.clone())
        .await
        .expect("refresh2 page 2 ingested");
    assert_eq!(ref2_outcome2.inserted, 0);
    assert_eq!(ref2_outcome2.updated, distinct_items.len() - MULTI_PAGE_SECOND_START);

    let prs_after = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("pull requests listed after second refresh");
    assert_eq!(prs_after.len(), initial_count);
    for pr in &prs_after {
        assert_eq!(
            original_ids.get(&pr.remote_pull_request_id),
            Some(&pr.id),
            "record id for {} changed across refreshes",
            pr.remote_pull_request_id
        );
    }
}

#[tokio::test]
async fn all_or_nothing_rollback_on_validation_failure() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;

    let initial_draft = review_draft(&head, ReviewDraftState::Drafting);
    let initial_comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &head)];
    store
        .save_review_draft(initial_draft.clone(), initial_comments.to_vec())
        .await
        .expect("rollback draft saved");
    let comments_before =
        store.list_draft_comments(initial_draft.id.clone()).await.expect("initial comments listed");
    assert_eq!(comments_before.len(), 1);
    let scope = primary_sync_scope();
    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("refresh begun");

    let page1_items: Vec<PullRequestObservation> = (0..ROLLBACK_INITIAL_ITEMS)
        .map(|idx| {
            observation_item(
                &format!("rb-pr-{idx}"),
                i32::try_from(idx + 10).expect("number fits i32"),
                &format!("Rollback test PR {idx}"),
                PullRequestState::Open,
                &head,
            )
        })
        .collect();

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: page1_items,
        next_cursor: Some("cursor-fail-test".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("page 1 ingested");

    let pre_existing = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("listing before induced failure");
    let pre_count = pre_existing.len();
    assert!(pre_count >= ROLLBACK_INITIAL_ITEMS);

    let page2_invalid = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 1,
        items: vec![
            observation_item(
                "rb-p2-valid-2",
                60,
                "Valid PR before invalid",
                PullRequestState::Open,
                &head,
            ),
            PullRequestObservation {
                remote_pull_request_id: "rb-p2-invalid".to_string(),
                number: -1,
                title: "Negative number".to_string(),
                state: PullRequestState::Open,
                head_oid: head,
                base_oid: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
                reviewers: None,
                facts: Default::default(),

                display: Default::default(),
            },
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
    };

    match store.ingest_pull_request_page(page2_invalid.clone()).await {
        Ok(_) => panic!("page ingestion unexpectedly succeeded with invalid item"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("wrong error variant on invalid item: {other:?}"),
    }

    let post_validation = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("listing after validation failure");
    assert_eq!(post_validation.len(), pre_count);
    assert_eq!(post_validation, pre_existing);
    let draft_after = store
        .find_review_draft(initial_draft.id.clone())
        .await
        .expect("draft after rollback")
        .expect("draft remains");
    assert_eq!(draft_after, initial_draft);
    let comments_after =
        store.list_draft_comments(initial_draft.id.clone()).await.expect("comments after rollback");
    assert_eq!(comments_after, comments_before);
    assert!(!post_validation.iter().any(|pr| pr.remote_pull_request_id == "rb-p2-valid-2"));

    let state_after_fail = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("sync state lookup")
        .expect("sync state exists");
    assert_eq!(state_after_fail.revision, 1);
    assert_eq!(state_after_fail.status, PullRequestSyncStatus::Partial);
    assert_eq!(state_after_fail.next_cursor, Some("cursor-fail-test".to_string()));
}

#[tokio::test]
async fn ingest_page_failure_leaves_rows_and_revision_unchanged() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let advanced_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();
    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begun");
    let first_page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: started.revision,
        items: vec![observation_item("atomic-1", 31, "first", PullRequestState::Open, &head)],
        next_cursor: Some("atomic-cursor".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let applied = store.ingest_pull_request_page(first_page.clone()).await.expect("first page");
    assert_eq!(applied.inserted, 1);
    let rows_before = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("rows before failure");
    let state_before = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("state lookup")
        .expect("state exists");
    assert_eq!(state_before.revision, first_page.expected_revision + 1);
    assert!(rows_before.iter().any(|row| row.remote_pull_request_id == "atomic-1"));

    let replay = PullRequestPage {
        items: vec![
            observation_item("atomic-1", 31, "mutated", PullRequestState::Closed, &advanced_head),
            observation_item("atomic-2", 32, "new", PullRequestState::Open, &head),
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
        ..first_page
    };
    assert!(matches!(
        store.ingest_pull_request_page(replay).await,
        Err(Error::PullRequestSyncRevisionFenced { .. })
    ));

    let rows_after = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("rows after failure");
    assert_eq!(rows_after, rows_before);
    let state_after = store
        .find_pull_request_sync_state(scope)
        .await
        .expect("state lookup")
        .expect("state exists");
    assert_eq!(state_after, state_before);
}

#[tokio::test]
async fn failure_and_reopen_offline_preserving_cached_rows_and_prior_success() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;

    let scope = primary_sync_scope();
    let t0 = BASE_TIMESTAMP;
    store.begin_pull_request_refresh(scope.clone(), t0).await.expect("refresh begun");

    let t1 = t0 + TIME_STEP_SECONDS;
    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![
            observation_item("fail-cache-1", 101, "Cache PR 1", PullRequestState::Open, &head),
            observation_item("fail-cache-2", 102, "Cache PR 2", PullRequestState::Open, &head),
        ],
        next_cursor: Some("resume-cursor-after-p1".to_string()),
        observed_at: t1,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("page 1 ingested");

    let t2 = t0 + TIME_STEP_SECONDS * 2;
    let failed_state = store
        .fail_pull_request_refresh(
            scope.clone(),
            1,
            1,
            PullRequestSyncFailure::RateLimited { reset_at: None },
            t2,
        )
        .await
        .expect("refresh failed");
    assert_eq!(failed_state.status, PullRequestSyncStatus::Failed);
    assert_eq!(failed_state.failure, Some(PullRequestSyncFailure::RateLimited { reset_at: None }));
    assert_eq!(failed_state.last_attempt_at, t2);
    assert_eq!(failed_state.last_page_at, Some(t1));
    assert_eq!(failed_state.last_complete_at, None);
    assert_eq!(failed_state.next_cursor, Some("resume-cursor-after-p1".to_string()));

    drop(store);

    let store = open_store(directory.path());
    let recovered_state = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("sync state lookup")
        .expect("sync state present");
    assert_eq!(recovered_state.generation, 1);
    assert_eq!(recovered_state.revision, 1);
    assert_eq!(recovered_state.status, PullRequestSyncStatus::Failed);
    assert_eq!(
        recovered_state.failure,
        Some(PullRequestSyncFailure::RateLimited { reset_at: None })
    );
    assert_eq!(recovered_state.last_attempt_at, t2);
    assert_eq!(recovered_state.last_page_at, Some(t1));
    assert_eq!(recovered_state.last_complete_at, None);
    assert_eq!(recovered_state.next_cursor, Some("resume-cursor-after-p1".to_string()));

    let cached_prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("pull requests listed");
    assert!(cached_prs.len() >= 2);
    assert!(cached_prs.iter().any(|pr| pr.remote_pull_request_id == "fail-cache-1"));
    assert!(cached_prs.iter().any(|pr| pr.remote_pull_request_id == "fail-cache-2"));

    let second_repo_id = seeded_id("9a");
    let mut second_provider_repo = provider_repository();
    second_provider_repo.id = second_repo_id.clone();
    second_provider_repo.remote_repository_id = "secondary-repo".to_string();
    second_provider_repo.display_name = SECONDARY_REPO_FULL_PATH.to_string();
    second_provider_repo.full_path = SECONDARY_REPO_FULL_PATH.to_string();
    store
        .upsert_provider_repository(second_provider_repo.clone())
        .await
        .expect("second provider repo written");

    let second_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: second_repo_id.clone(),
    };
    let t3 = t0 + TIME_STEP_SECONDS * 3;
    store
        .begin_pull_request_refresh(second_scope.clone(), t3)
        .await
        .expect("second repo refresh begun");
    store
        .fail_pull_request_refresh(
            second_scope.clone(),
            1,
            0,
            PullRequestSyncFailure::Offline,
            t3 + TIME_STEP_SECONDS,
        )
        .await
        .expect("first-page fail recorded");

    let first_page_fail_state = store
        .find_pull_request_sync_state(second_scope.clone())
        .await
        .expect("lookup second repo state")
        .expect("second repo state exists");
    assert_eq!(first_page_fail_state.last_page_at, None);
    assert_eq!(first_page_fail_state.last_complete_at, None);

    let t4 = t0 + TIME_STEP_SECONDS * 5;
    store.begin_pull_request_refresh(scope.clone(), t4).await.expect("gen2 begun");
    let t5 = t0 + TIME_STEP_SECONDS * 6;
    let complete_page = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: t5,
    };
    store.ingest_pull_request_page(complete_page.clone()).await.expect("gen2 complete ingested");

    let t6 = t0 + TIME_STEP_SECONDS * 7;
    store.begin_pull_request_refresh(scope.clone(), t6).await.expect("gen3 begun");
    let t7 = t0 + TIME_STEP_SECONDS * 8;
    let gen3_failed = store
        .fail_pull_request_refresh(scope.clone(), 3, 0, provider_failure(), t7)
        .await
        .expect("gen3 failed");
    assert_eq!(gen3_failed.status, PullRequestSyncStatus::Failed);
    assert_eq!(gen3_failed.last_complete_at, Some(t5));
}

#[tokio::test]
async fn two_accounts_same_identifiers_isolation_and_foreign_refusal() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    store.upsert_repository(repository()).await.expect("repo written");

    let acc1 = provider_account();
    store.upsert_provider_account(acc1.clone()).await.expect("acc1 written");
    let mut repo1 = provider_repository();
    repo1.id = seeded_id("11");
    repo1.provider_account_id = acc1.id.clone();
    repo1.remote_repository_id = "shared-slug".to_string();
    store.upsert_provider_repository(repo1.clone()).await.expect("repo1 written");

    let mut acc2 = provider_account();
    acc2.id = seeded_id("22");
    acc2.remote_account_id = "second-account".to_string();
    store.upsert_provider_account(acc2.clone()).await.expect("acc2 written");
    let mut repo2 = provider_repository();
    repo2.id = seeded_id("33");
    repo2.provider_account_id = acc2.id.clone();
    repo2.remote_repository_id = "shared-slug".to_string();
    store.upsert_provider_repository(repo2.clone()).await.expect("repo2 written");

    let scope1 = PullRequestSyncScope {
        provider_account_id: acc1.id.clone(),
        provider_repository_id: repo1.id.clone(),
    };
    let scope2 = PullRequestSyncScope {
        provider_account_id: acc2.id.clone(),
        provider_repository_id: repo2.id.clone(),
    };

    store.begin_pull_request_refresh(scope1.clone(), BASE_TIMESTAMP).await.expect("acc1 begin");
    store.begin_pull_request_refresh(scope2.clone(), BASE_TIMESTAMP).await.expect("acc2 begin");

    let shared_obs =
        observation_item("pr-same-natural-key", 42, "Same Title", PullRequestState::Open, &head);
    let page1 = PullRequestPage {
        scope: scope1.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![shared_obs.clone()],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let page2 = PullRequestPage {
        scope: scope2.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![shared_obs],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };

    let outcome1 = store.ingest_pull_request_page(page1.clone()).await.expect("acc1 ingest");
    let outcome2 = store.ingest_pull_request_page(page2.clone()).await.expect("acc2 ingest");
    assert_eq!(outcome1.inserted, 1);
    assert_eq!(outcome2.inserted, 1);

    let prs1 = store.list_pull_requests(repo1.id.clone()).await.expect("acc1 prs");
    let prs2 = store.list_pull_requests(repo2.id.clone()).await.expect("acc2 prs");
    assert_eq!(prs1.len(), 1);
    assert_eq!(prs2.len(), 1);
    assert_ne!(prs1[0].id, prs2[0].id);
    assert_eq!(prs1[0].provider_repository_id, repo1.id);
    assert_eq!(prs2[0].provider_repository_id, repo2.id);

    let foreign_scope = PullRequestSyncScope {
        provider_account_id: acc1.id.clone(),
        provider_repository_id: repo2.id.clone(),
    };

    match store.begin_pull_request_refresh(foreign_scope.clone(), BASE_TIMESTAMP).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign begin: {other:?}"),
    }

    let foreign_page = PullRequestPage {
        scope: foreign_scope.clone(),
        generation: 1,
        expected_revision: 1,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP,
    };
    match store.ingest_pull_request_page(foreign_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign ingest: {other:?}"),
    }

    match store
        .fail_pull_request_refresh(
            foreign_scope.clone(),
            1,
            1,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP,
        )
        .await
    {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign fail: {other:?}"),
    }

    match store.find_pull_request_sync_state(foreign_scope.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign find: {other:?}"),
    }

    let prs1_after = store.list_pull_requests(repo1.id.clone()).await.expect("acc1 prs after");
    let prs2_after = store.list_pull_requests(repo2.id.clone()).await.expect("acc2 prs after");
    assert_eq!(prs1_after.len(), 1);
    assert_eq!(prs2_after.len(), 1);
    assert_eq!(prs1_after[0].id, prs1[0].id);
    assert_eq!(prs2_after[0].id, prs2[0].id);
}

#[tokio::test]
async fn stale_generation_revision_replay_and_terminal_refusal() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;

    let scope = primary_sync_scope();
    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin gen 1");

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("page 1 ingested");

    let replay_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    };
    match store.ingest_pull_request_page(replay_page.clone()).await {
        Err(Error::PullRequestSyncRevisionFenced { .. }) => (),
        other => panic!("expected revision fence on replayed page: {other:?}"),
    }

    let completed_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 1,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
    };
    match store.ingest_pull_request_page(completed_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on completed gen page: {other:?}"),
    }

    match store
        .fail_pull_request_refresh(
            scope.clone(),
            1,
            1,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP,
        )
        .await
    {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on completed gen fail: {other:?}"),
    }

    store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + TIME_STEP_SECONDS * 4)
        .await
        .expect("begin gen 2");

    let delayed_gen1_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 5,
    };
    match store.ingest_pull_request_page(delayed_gen1_page.clone()).await {
        Err(Error::PullRequestSyncSuperseded { .. }) => (),
        other => panic!("expected supersede refusal on delayed gen page: {other:?}"),
    }

    match store
        .fail_pull_request_refresh(
            scope.clone(),
            1,
            0,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP,
        )
        .await
    {
        Err(Error::PullRequestSyncSuperseded { .. }) => (),
        other => panic!("expected supersede refusal on delayed gen fail: {other:?}"),
    }

    let wrong_rev_page = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 99,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 6,
    };
    match store.ingest_pull_request_page(wrong_rev_page.clone()).await {
        Err(Error::PullRequestSyncRevisionFenced { .. }) => (),
        other => panic!("expected revision fence on wrong revision: {other:?}"),
    }

    store
        .fail_pull_request_refresh(
            scope.clone(),
            2,
            0,
            PullRequestSyncFailure::Authentication,
            BASE_TIMESTAMP + TIME_STEP_SECONDS * 7,
        )
        .await
        .expect("gen 2 failed");

    let page_on_failed = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 8,
    };
    match store.ingest_pull_request_page(page_on_failed.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on failed gen page: {other:?}"),
    }

    let gen3_state = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + TIME_STEP_SECONDS * 9)
        .await
        .expect("begin gen 3");
    assert_eq!(gen3_state.generation, 3);
    assert_eq!(gen3_state.revision, 0);
    assert_eq!(gen3_state.status, PullRequestSyncStatus::Partial);
}

#[tokio::test]
async fn bounds_duplicates_empty_terminal_and_finite_failure_codes() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;

    let scope = primary_sync_scope();
    store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("refresh begun");

    let oversized_items: Vec<PullRequestObservation> = (0..OVERSIZED_PAGE_LENGTH)
        .map(|idx| {
            let number = i32::try_from(idx + 1).expect("number fits i32");
            observation_item(&format!("over-{idx}"), number, "Title", PullRequestState::Open, &head)
        })
        .collect();
    let oversized_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: oversized_items,
        next_cursor: None,
        observed_at: BASE_TIMESTAMP,
    };
    match store.ingest_pull_request_page(oversized_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on oversized page: {other:?}"),
    }

    let duplicate_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![
            observation_item("dup-key", 10, "First", PullRequestState::Open, &head),
            observation_item("dup-key", 11, "Second", PullRequestState::Open, &head),
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP,
    };
    match store.ingest_pull_request_page(duplicate_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on duplicate key: {other:?}"),
    }

    let zero_number_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation_item("num-zero", 0, "Zero PR", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP,
    };
    match store.ingest_pull_request_page(zero_number_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on zero pr number: {other:?}"),
    }

    let overlong_key = "k".repeat(OVERSIZED_FIELD_LENGTH);
    let overlong_key_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation_item(&overlong_key, 1, "Title", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP,
    };
    match store.ingest_pull_request_page(overlong_key_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on overlong key: {other:?}"),
    }

    let overlong_cursor = "c".repeat(OVERSIZED_FIELD_LENGTH);
    let overlong_cursor_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: Some(overlong_cursor),
        observed_at: BASE_TIMESTAMP,
    };
    match store.ingest_pull_request_page(overlong_cursor_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on overlong cursor: {other:?}"),
    }

    match store.begin_pull_request_refresh(scope.clone(), -1).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on negative started_at: {other:?}"),
    }

    let negative_time_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: -10,
    };
    match store.ingest_pull_request_page(negative_time_page.clone()).await {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on negative observed_at: {other:?}"),
    }

    match store
        .fail_pull_request_refresh(scope.clone(), 1, 0, PullRequestSyncFailure::Offline, -5)
        .await
    {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on negative failed_at: {other:?}"),
    }

    let empty_terminal = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let terminal_outcome = store
        .ingest_pull_request_page(empty_terminal.clone())
        .await
        .expect("empty terminal page ingested");
    assert_eq!(terminal_outcome.inserted, 0);
    assert_eq!(terminal_outcome.updated, 0);
    assert_eq!(terminal_outcome.state.status, PullRequestSyncStatus::Complete);

    let remaining_prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("prs listed after terminal");
    assert_eq!(remaining_prs.len(), 1);

    let failures = [
        PullRequestSyncFailure::Offline,
        PullRequestSyncFailure::Authentication,
        PullRequestSyncFailure::RateLimited { reset_at: None },
        provider_failure(),
        PullRequestSyncFailure::InvalidPage,
        PullRequestSyncFailure::PageCap,
    ];
    for failure in failures {
        let started = store
            .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
            .await
            .expect("begin finite failure refresh");
        store
            .fail_pull_request_refresh(
                scope.clone(),
                started.generation,
                0,
                failure.clone(),
                BASE_TIMESTAMP,
            )
            .await
            .expect("persist finite failure");
        let stored = store
            .find_pull_request_sync_state(scope.clone())
            .await
            .expect("read finite failure")
            .expect("state remains");
        assert_eq!(stored.failure, Some(failure));
    }
}

#[tokio::test]
async fn async_sql_store_pull_request_sync_end_to_end() {
    let directory = scratch();
    let app_data_dir = directory.path().join("app_data");
    let sql_store = store::open_app_sql_store(&app_data_dir).expect("sql store opened");
    let head = seeded_oid(FIRST_HEAD_SEED);

    sql_store.upsert_repository(repository()).await.expect("repo written");
    sql_store.upsert_provider_account(provider_account()).await.expect("account written");
    sql_store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("provider repo written");

    let scope = primary_sync_scope();
    let started = sql_store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("async begin");
    assert_eq!(started.generation, 1);
    assert_eq!(started.revision, 0);
    assert_eq!(started.status, PullRequestSyncStatus::Partial);

    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation_item("async-pr-1", 1, "Async PR", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let outcome = sql_store.ingest_pull_request_page(page).await.expect("async ingest");
    assert_eq!(outcome.inserted, 1);
    assert_eq!(outcome.state.status, PullRequestSyncStatus::Complete);

    let found = sql_store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("async find")
        .expect("sync state exists");
    assert_eq!(found.generation, 1);
    assert_eq!(found.revision, 1);
    assert_eq!(found.status, PullRequestSyncStatus::Complete);

    sql_store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + TIME_STEP_SECONDS * 2)
        .await
        .expect("async begin gen 2");
    let failed = sql_store
        .fail_pull_request_refresh(
            scope.clone(),
            2,
            0,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
        )
        .await
        .expect("async fail");
    assert_eq!(failed.generation, 2);
    assert_eq!(failed.status, PullRequestSyncStatus::Failed);
    assert_eq!(failed.failure, Some(PullRequestSyncFailure::Offline));
}

#[tokio::test]
async fn rich_fields_survive_over_hundred_records_across_bounded_pages_and_reopen() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let base = seeded_oid("10");
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();
    let initial_population = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("seeded population")
        .len();
    assert_eq!(initial_population, 1);

    let started = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("begin refresh");

    let mut first_items = Vec::with_capacity(MULTI_PAGE_FIRST_SLICE);
    for index in 0..MULTI_PAGE_FIRST_SLICE {
        first_items.push(observation_item_rich(
            &format!("pr-{index:03}"),
            index as i32 + 1,
            &format!("Initial title {index}"),
            PullRequestState::Open,
            &head,
            RichObservationFields {
                base: Some(&base),
                author: Some(&format!("author-{index}")),
                labels: Some(vec!["bug", "p1"]),
                review_decision: Some(if index % 2 == 0 {
                    PullRequestReviewDecision::Approved
                } else {
                    PullRequestReviewDecision::ChangesRequested
                }),
                provider_updated_at: Some(BASE_TIMESTAMP + index as i64),
            },
        ));
    }
    assert!(first_items.len() <= MAX_PULL_REQUEST_PAGE_SIZE);

    let first_page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: first_items,
        next_cursor: Some("cursor-after-75".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let first_outcome =
        store.ingest_pull_request_page(first_page.clone()).await.expect("ingest first page");
    assert_eq!(first_outcome.inserted, MULTI_PAGE_FIRST_SLICE);
    assert_eq!(first_outcome.updated, 0);

    let second_count = MULTI_PAGE_TOTAL_ITEMS - MULTI_PAGE_SECOND_START;
    let mut second_items = Vec::with_capacity(second_count);
    for index in MULTI_PAGE_SECOND_START..MULTI_PAGE_TOTAL_ITEMS {
        let is_overlap = index < MULTI_PAGE_FIRST_SLICE;
        second_items.push(observation_item_rich(
            &format!("pr-{index:03}"),
            index as i32 + 1,
            &if is_overlap {
                format!("Updated title {index}")
            } else {
                format!("Initial title {index}")
            },
            if is_overlap { PullRequestState::Merged } else { PullRequestState::Open },
            &head,
            RichObservationFields {
                base: Some(&base),
                author: Some(&format!("author-v2-{index}")),
                labels: Some(if is_overlap { vec!["reviewed"] } else { vec!["bug", "p1"] }),
                review_decision: Some(PullRequestReviewDecision::ReviewRequired),
                provider_updated_at: Some(BASE_TIMESTAMP + 1000 + index as i64),
            },
        ));
    }
    assert!(second_items.len() <= MAX_PULL_REQUEST_PAGE_SIZE);

    let second_page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 1,
        items: second_items,
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    };
    let second_outcome =
        store.ingest_pull_request_page(second_page.clone()).await.expect("ingest second page");
    assert_eq!(second_outcome.inserted, MULTI_PAGE_TOTAL_ITEMS - MULTI_PAGE_FIRST_SLICE);
    assert_eq!(second_outcome.updated, OVERLAP_ITEMS);
    assert_eq!(second_outcome.state.status, PullRequestSyncStatus::Complete);

    drop(store);

    let store = open_store(directory.path());
    let listed = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("list pull requests after reopen");

    let population = listed.len();
    assert!(population >= 100);
    assert_eq!(population, initial_population + MULTI_PAGE_TOTAL_ITEMS);

    let by_key: HashMap<String, _> =
        listed.into_iter().map(|pr| (pr.remote_pull_request_id.clone(), pr)).collect();
    assert_eq!(by_key.len(), initial_population + MULTI_PAGE_TOTAL_ITEMS);

    let pr_10 = by_key.get("pr-010").expect("pr-010 exists");
    assert_eq!(pr_10.title, "Initial title 10");
    assert_eq!(pr_10.base_oid, Some(base.clone()));
    assert_eq!(pr_10.author.as_deref(), Some("author-10"));
    assert_eq!(pr_10.labels, Some(vec!["bug".to_string(), "p1".to_string()]));
    assert_eq!(pr_10.review_decision, Some(PullRequestReviewDecision::Approved));
    assert_eq!(pr_10.provider_updated_at, Some(BASE_TIMESTAMP + 10));

    let pr_60 = by_key.get("pr-060").expect("pr-060 exists");
    assert_eq!(pr_60.title, "Updated title 60");
    assert_eq!(pr_60.state, PullRequestState::Merged);
    assert_eq!(pr_60.author.as_deref(), Some("author-v2-60"));
    assert_eq!(pr_60.labels, Some(vec!["reviewed".to_string()]));
    assert_eq!(pr_60.review_decision, Some(PullRequestReviewDecision::ReviewRequired));
    assert_eq!(pr_60.provider_updated_at, Some(BASE_TIMESTAMP + 1000 + 60));

    let pr_100 = by_key.get("pr-100").expect("pr-100 exists");
    assert_eq!(pr_100.title, "Initial title 100");
    assert_eq!(pr_100.author.as_deref(), Some("author-v2-100"));
    assert_eq!(pr_100.labels, Some(vec!["bug".to_string(), "p1".to_string()]));
    assert_eq!(pr_100.review_decision, Some(PullRequestReviewDecision::ReviewRequired));
    assert_eq!(pr_100.provider_updated_at, Some(BASE_TIMESTAMP + 1000 + 100));
}

#[tokio::test]
async fn validation_failure_after_existing_rich_metadata_head_draft_comment_edit_preserves_prior_page()
 {
    let directory = scratch();
    let store = open_store(directory.path());
    let initial_head = seeded_oid(FIRST_HEAD_SEED);
    let initial_base = seeded_oid("10");
    let advanced_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &initial_head).await;
    let scope = primary_sync_scope();

    let started = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("begin refresh");

    let page_one = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![
            observation_item_rich(
                "pr-target",
                1,
                "Target PR v1",
                PullRequestState::Open,
                &initial_head,
                RichObservationFields {
                    base: Some(&initial_base),
                    author: Some("author-v1"),
                    labels: Some(vec!["v1-label"]),
                    review_decision: Some(PullRequestReviewDecision::Approved),
                    provider_updated_at: Some(100),
                },
            ),
            observation_item_rich(
                "pr-other",
                2,
                "Other PR",
                PullRequestState::Open,
                &initial_head,
                RichObservationFields {
                    base: Some(&initial_base),
                    author: Some("author-other"),
                    labels: Some(vec!["other-label"]),
                    review_decision: Some(PullRequestReviewDecision::ReviewRequired),
                    provider_updated_at: Some(200),
                },
            ),
        ],
        next_cursor: Some("cursor-page-2".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let outcome_one =
        store.ingest_pull_request_page(page_one.clone()).await.expect("ingest page one");
    assert_eq!(outcome_one.inserted, 2);

    let prs =
        store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list prs");
    assert_eq!(prs.len(), 3);
    let target_pr =
        prs.iter().find(|pr| pr.remote_pull_request_id == "pr-target").expect("target pr");
    let target_id = target_pr.id.clone();

    let initial_draft = ReviewDraftRecord {
        id: seeded_id(REVIEW_DRAFT_ID_SEED),
        pull_request_id: target_id.clone(),
        local_repository_id: seeded_id(crate::sql_support::REPOSITORY_ID_SEED),
        worktree_id: Some(seeded_id(crate::sql_support::WORKTREE_ID_SEED)),
        base_oid: initial_base.clone(),
        head_oid: initial_head.clone(),
        state: ReviewDraftState::Drafting,
        verdict: store::ReviewDraftVerdict::Pending,
        body: "initial draft body".to_string(),
        updated_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let initial_comment = DraftCommentRecord {
        id: seeded_id(DRAFT_COMMENT_ID_SEED),
        review_draft_id: initial_draft.id.clone(),
        path: store::RepoRelativePath::parse("crates/store/src/lib.rs").expect("path"),
        side: store::DiffSide::Modified,
        line_start: 10,
        line_end: 20,
        context_hash: "1234".to_string(),
        body: "draft comment body".to_string(),
        anchor_head_oid: initial_head.clone(),
        updated_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store
        .save_review_draft(initial_draft.clone(), vec![initial_comment])
        .await
        .expect("draft saved");

    let pr_before_failing_page =
        store.find_pull_request(target_id.clone()).await.expect("find pr").expect("pr exists");
    let draft_before = store
        .find_review_draft(initial_draft.id.clone())
        .await
        .expect("find draft")
        .expect("draft exists");
    let comments_before =
        store.list_draft_comments(initial_draft.id.clone()).await.expect("list comments");
    assert_eq!(comments_before.len(), 1);
    assert_eq!(comments_before[0].anchor_state, AnchorState::Fresh);

    let state_before = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("find state")
        .expect("state exists");

    let failing_page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 1,
        items: vec![
            observation_item_rich(
                "pr-target",
                1,
                "Target PR mutated",
                PullRequestState::Closed,
                &advanced_head,
                RichObservationFields {
                    base: Some(&seeded_oid("20")),
                    author: Some("author-mutated"),
                    labels: Some(vec!["mutated-label"]),
                    review_decision: Some(PullRequestReviewDecision::ChangesRequested),
                    provider_updated_at: Some(999),
                },
            ),
            PullRequestObservation {
                number: -1,
                ..observation_item(
                    "pr-invalid",
                    999,
                    "Invalid number",
                    PullRequestState::Open,
                    &initial_head,
                )
            },
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    };

    let outcome = store.ingest_pull_request_page(failing_page.clone()).await;
    assert!(
        matches!(outcome, Err(Error::Validation { .. })),
        "page ingestion must fail on the invalid item"
    );

    let pr_after =
        store.find_pull_request(target_id.clone()).await.expect("find pr").expect("pr exists");
    assert_eq!(pr_after, pr_before_failing_page);
    assert_eq!(pr_after.title, "Target PR v1");
    assert_eq!(pr_after.head_oid, initial_head);
    assert_eq!(pr_after.base_oid, Some(initial_base));
    assert_eq!(pr_after.author.as_deref(), Some("author-v1"));
    assert_eq!(pr_after.labels, Some(vec!["v1-label".to_string()]));
    assert_eq!(pr_after.review_decision, Some(PullRequestReviewDecision::Approved));
    assert_eq!(pr_after.provider_updated_at, Some(100));

    let draft_after = store
        .find_review_draft(initial_draft.id.clone())
        .await
        .expect("find draft")
        .expect("draft exists");
    assert_eq!(draft_after, draft_before);
    assert_eq!(draft_after.head_oid, initial_head);

    let comments_after =
        store.list_draft_comments(initial_draft.id.clone()).await.expect("list comments");
    assert_eq!(comments_after.len(), 1);
    assert_eq!(comments_after, comments_before);
    assert_eq!(comments_after[0].anchor_state, AnchorState::Fresh);

    let state_after = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("find state")
        .expect("state exists");
    assert_eq!(state_after, state_before);
    assert_eq!(state_after.revision, 1);
    assert_eq!(state_after.next_cursor.as_deref(), Some("cursor-page-2"));
}

#[tokio::test]
async fn labels_null_empty_populated_and_explicit_none_clearing() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("begin refresh");

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![
            observation_item_rich(
                "pr-null",
                1,
                "Null labels",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: None,
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
            observation_item_rich(
                "pr-empty",
                2,
                "Empty labels",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: Some(vec![]),
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
            observation_item_rich(
                "pr-pop",
                3,
                "Populated labels",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: Some(vec!["frontend", "urgent"]),
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
            observation_item_rich(
                "pr-rich",
                4,
                "All rich fields",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: Some(&head),
                    author: Some("alice"),
                    labels: Some(vec!["keep"]),
                    review_decision: Some(PullRequestReviewDecision::Approved),
                    provider_updated_at: Some(500),
                },
            ),
        ],
        next_cursor: Some("cur-1".to_string()),
        observed_at: BASE_TIMESTAMP + 10,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("ingest page 1");

    let prs = store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list");
    assert_eq!(prs.len(), 5);
    let by_key: HashMap<_, _> =
        prs.into_iter().map(|p| (p.remote_pull_request_id.clone(), p)).collect();

    assert_eq!(by_key["pr-null"].labels, None);
    assert_eq!(by_key["pr-empty"].labels, Some(vec![]));
    assert_eq!(by_key["pr-pop"].labels, Some(vec!["frontend".to_string(), "urgent".to_string()]));
    assert_eq!(by_key["pr-rich"].base_oid, Some(head.clone()));
    assert_eq!(by_key["pr-rich"].author.as_deref(), Some("alice"));
    assert_eq!(by_key["pr-rich"].labels, Some(vec!["keep".to_string()]));
    assert_eq!(by_key["pr-rich"].review_decision, Some(PullRequestReviewDecision::Approved));
    assert_eq!(by_key["pr-rich"].provider_updated_at, Some(500));

    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 1,
        items: vec![
            observation_item_rich(
                "pr-null",
                1,
                "Now empty",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: Some(vec![]),
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
            observation_item_rich(
                "pr-empty",
                2,
                "Now populated",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: Some(vec!["tag"]),
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
            observation_item_rich(
                "pr-pop",
                3,
                "Now cleared to none",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: None,
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
            observation_item_rich(
                "pr-rich",
                4,
                "All cleared to none",
                PullRequestState::Open,
                &head,
                RichObservationFields {
                    base: None,
                    author: None,
                    labels: None,
                    review_decision: None,
                    provider_updated_at: None,
                },
            ),
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 20,
    };
    store.ingest_pull_request_page(page2.clone()).await.expect("ingest page 2");

    let prs2 = store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list");
    assert_eq!(prs2.len(), 5);
    let by_key2: HashMap<_, _> =
        prs2.into_iter().map(|p| (p.remote_pull_request_id.clone(), p)).collect();

    assert_eq!(by_key2["pr-null"].labels, Some(vec![]));
    assert_eq!(by_key2["pr-empty"].labels, Some(vec!["tag".to_string()]));
    assert_eq!(by_key2["pr-pop"].labels, None);
    assert_eq!(by_key2["pr-rich"].base_oid, None);
    assert_eq!(by_key2["pr-rich"].author, None);
    assert_eq!(by_key2["pr-rich"].labels, None);
    assert_eq!(by_key2["pr-rich"].review_decision, None);
    assert_eq!(by_key2["pr-rich"].provider_updated_at, None);
}

#[tokio::test]
async fn rich_fields_validation_bounds_and_stored_json_failures() {
    let head = seeded_oid(FIRST_HEAD_SEED);
    let mut boundary =
        observation_item("pr-boundary", 1, "Boundary", PullRequestState::Open, &head);
    boundary.author = Some("a".repeat(MAX_TEXT_FIELD_BYTES));
    boundary.labels =
        Some((0..MAX_PULL_REQUEST_LABELS).map(|index| format!("label-{index}")).collect());
    boundary.validated().expect("exact label count and author byte limits accepted");
    boundary.labels = Some(vec!["é".repeat(MAX_LABEL_BYTES / "é".len())]);
    assert_eq!(boundary.labels.as_ref().expect("labels present")[0].len(), MAX_LABEL_BYTES);
    boundary.validated().expect("exact UTF-8 byte limit accepted");
    boundary.labels.as_mut().expect("labels present")[0].push('a');
    assert!(matches!(boundary.validated(), Err(Error::Validation { .. })));

    let boundary_label_count = MAX_SERIALIZED_LABELS_JSON_BYTES / MAX_LABEL_BYTES;
    let mut exact_json_labels: Vec<String> = (0..boundary_label_count)
        .map(|index| format!("{index:03}{}", "x".repeat(MAX_LABEL_BYTES - 6)))
        .collect();
    assert!(exact_json_labels.last_mut().expect("populated labels").pop().is_some());
    let encoded = serde_json::to_string(&exact_json_labels).expect("encode boundary labels");
    assert_eq!(encoded.len(), MAX_SERIALIZED_LABELS_JSON_BYTES);
    boundary.labels = Some(exact_json_labels.clone());
    boundary.validated().expect("exact serialized byte limit accepted");
    boundary.labels.as_mut().expect("labels present").last_mut().expect("last label").push('x');
    assert_eq!(
        serde_json::to_string(boundary.labels.as_ref().expect("labels present"))
            .expect("encode")
            .len(),
        MAX_SERIALIZED_LABELS_JSON_BYTES + 1
    );
    assert!(matches!(boundary.validated(), Err(Error::Validation { .. })));

    let mut too_many = Vec::with_capacity(MAX_PULL_REQUEST_LABELS + 1);
    for i in 0..=MAX_PULL_REQUEST_LABELS {
        too_many.push(format!("label-{i}"));
    }
    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: Some(too_many),
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let long_label = "a".repeat(MAX_LABEL_BYTES + 1);
    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: Some(vec![long_label]),
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: Some(vec!["".to_string()]),
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: Some(vec!["bad\tlabel".to_string()]),
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: Some(vec!["dup".to_string(), "dup".to_string()]),
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let mut big_labels = Vec::new();
    for i in 0..70 {
        big_labels.push(format!("{i:03}-{}", "x".repeat(245)));
    }
    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: Some(big_labels),
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: Some("x".repeat(MAX_TEXT_FIELD_BYTES + 1)),
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let obs = PullRequestObservation {
        remote_pull_request_id: "pr-1".to_string(),
        number: 1,
        title: "title".to_string(),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: Some(-1),
        reviewers: None,
        facts: Default::default(),

        display: Default::default(),
    };
    assert!(matches!(obs.validated(), Err(Error::Validation { .. })));

    let directory = scratch();
    let store = open_store(directory.path());
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![PullRequestObservation {
            labels: Some(exact_json_labels.clone()),
            ..observation_item("pr-corrupt", 1, "Corrupt test", PullRequestState::Open, &head)
        }],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 10,
    };
    store.ingest_pull_request_page(page.clone()).await.expect("ingest");

    let valid_prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("valid boundary rows");
    assert_eq!(valid_prs.len(), 2);
    let rich_pr =
        valid_prs.iter().find(|pr| pr.remote_pull_request_id == "pr-corrupt").expect("rich PR");
    assert_eq!(rich_pr.labels, Some(exact_json_labels));
}

#[tokio::test]
async fn provider_timestamp_never_affects_fences_or_local_freshness() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started1 = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("begin refresh 1");

    let future_provider_time: i64 = 999_999_999_999;
    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started1.generation,
        expected_revision: 0,
        items: vec![observation_item_rich(
            "pr-time",
            1,
            "Future time PR",
            PullRequestState::Open,
            &head,
            RichObservationFields {
                base: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: Some(future_provider_time),
            },
        )],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 10,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("ingest page 1");

    let prs1 = store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list");
    assert_eq!(prs1.len(), 2);
    let pr = prs1.iter().find(|p| p.remote_pull_request_id == "pr-time").expect("found");
    assert_eq!(pr.fetched_at, BASE_TIMESTAMP + 10);
    assert_eq!(pr.provider_updated_at, Some(future_provider_time));

    let state1 = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("find state")
        .expect("state exists");
    assert_eq!(state1.last_page_at, Some(BASE_TIMESTAMP + 10));
    assert_eq!(state1.last_complete_at, Some(BASE_TIMESTAMP + 10));

    let started2 = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + 50)
        .await
        .expect("begin refresh 2");
    assert_eq!(started2.generation, started1.generation + 1);

    let backward_provider_time: i64 = 5;
    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: started2.generation,
        expected_revision: 0,
        items: vec![observation_item_rich(
            "pr-time",
            1,
            "Backward time PR",
            PullRequestState::Open,
            &head,
            RichObservationFields {
                base: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: Some(backward_provider_time),
            },
        )],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 60,
    };
    store.ingest_pull_request_page(page2.clone()).await.expect("ingest page 2");

    let prs2 = store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list");
    assert_eq!(prs2.len(), 2);
    let pr2 = prs2.iter().find(|p| p.remote_pull_request_id == "pr-time").expect("found");
    assert_eq!(pr2.fetched_at, BASE_TIMESTAMP + 60);
    assert_eq!(pr2.provider_updated_at, Some(backward_provider_time));

    let state2 = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("find state")
        .expect("state exists");
    assert_eq!(state2.last_page_at, Some(BASE_TIMESTAMP + 60));
    assert_eq!(state2.last_complete_at, Some(BASE_TIMESTAMP + 60));
    assert_eq!(state2.generation, started2.generation);
    assert_eq!(state2.revision, 1);
}

#[tokio::test]
async fn clearing_pr_base_leaves_draft_base_and_comments_unchanged() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let base = seeded_oid("10");
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item_rich(
            "pr-base-clear",
            1,
            "With base",
            PullRequestState::Open,
            &head,
            RichObservationFields {
                base: Some(&base),
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
            },
        )],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 10,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("ingest page 1");

    let prs = store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list");
    assert_eq!(prs.len(), 2);
    let pr = prs.iter().find(|p| p.remote_pull_request_id == "pr-base-clear").expect("found");
    let pr_id = pr.id.clone();
    assert_eq!(pr.base_oid, Some(base.clone()));

    let draft = ReviewDraftRecord {
        id: seeded_id(REVIEW_DRAFT_ID_SEED),
        pull_request_id: pr_id.clone(),
        local_repository_id: seeded_id(crate::sql_support::REPOSITORY_ID_SEED),
        worktree_id: Some(seeded_id(crate::sql_support::WORKTREE_ID_SEED)),
        base_oid: base.clone(),
        head_oid: head.clone(),
        state: ReviewDraftState::Drafting,
        verdict: store::ReviewDraftVerdict::Pending,
        body: "draft with base".to_string(),
        updated_at: BASE_TIMESTAMP + 10,
    };
    let comment = DraftCommentRecord {
        id: seeded_id(DRAFT_COMMENT_ID_SEED),
        review_draft_id: draft.id.clone(),
        path: store::RepoRelativePath::parse("crates/store/src/lib.rs").expect("path"),
        side: store::DiffSide::Modified,
        line_start: 1,
        line_end: 5,
        context_hash: "hash".to_string(),
        body: "comment text".to_string(),
        anchor_head_oid: head.clone(),
        updated_at: BASE_TIMESTAMP + 10,
    };
    store.save_review_draft(draft.clone(), vec![comment]).await.expect("draft saved");

    let started2 = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + 20)
        .await
        .expect("begin 2");
    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: started2.generation,
        expected_revision: 0,
        items: vec![observation_item_rich(
            "pr-base-clear",
            1,
            "With base cleared",
            PullRequestState::Open,
            &head,
            RichObservationFields {
                base: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
            },
        )],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + 30,
    };
    store.ingest_pull_request_page(page2.clone()).await.expect("ingest page 2");

    let pr_after = store.find_pull_request(pr_id.clone()).await.expect("find").expect("exists");
    assert_eq!(pr_after.base_oid, None);
    assert_eq!(pr_after.head_oid, head);

    let draft_after =
        store.find_review_draft(draft.id.clone()).await.expect("find draft").expect("draft exists");
    assert_eq!(draft_after.base_oid, base);
    assert_eq!(draft_after.head_oid, head);

    let comments_after = store.list_draft_comments(draft.id.clone()).await.expect("list comments");
    assert_eq!(comments_after.len(), 1);
    assert_eq!(comments_after[0].comment.anchor_head_oid, head);
    assert_eq!(comments_after[0].anchor_state, AnchorState::Fresh);
}

#[tokio::test]
async fn a_failed_refresh_keeps_its_checkpoint_in_the_column() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-checkpoint-1", 1, "PR 1", PullRequestState::Open, &head)],
        next_cursor: Some("checkpoint_token_fail".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page.clone()).await.expect("ingest page");

    let failed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2);
    let failed_state = store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            1,
            PullRequestSyncFailure::Offline,
            failed_at,
        )
        .await
        .expect("fail");
    assert_eq!(failed_state.next_cursor.as_deref(), Some("checkpoint_token_fail"));

    let read_back = store
        .find_pull_request_sync_state(scope.clone())
        .await
        .expect("find sync state")
        .expect("sync state present");
    assert_eq!(read_back.status, PullRequestSyncStatus::Failed);
    assert_eq!(read_back.failure, Some(PullRequestSyncFailure::Offline));
    assert_eq!(read_back.next_cursor.as_deref(), Some("checkpoint_token_fail"));
    assert_eq!(read_back.generation, started.generation);
    assert_eq!(read_back.revision, 1);
}

#[tokio::test]
async fn begin_resumes_from_the_checkpoint_after_a_resumable_failure() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-checkpoint-2", 2, "PR 2", PullRequestState::Open, &head)],
        next_cursor: Some("checkpoint_resumable".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page.clone()).await.expect("ingest");

    let failed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2);
    store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            1,
            PullRequestSyncFailure::PageCap,
            failed_at,
        )
        .await
        .expect("fail");

    let resumed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3);
    let resumed =
        store.begin_pull_request_refresh(scope.clone(), resumed_at).await.expect("begin resume");

    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.revision, 0);
    assert_eq!(resumed.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed.failure, None);
    assert_eq!(resumed.next_cursor.as_deref(), Some("checkpoint_resumable"));
    assert_eq!(resumed.last_page_at, Some(BASE_TIMESTAMP + TIME_STEP_SECONDS));

    let stored =
        store.find_pull_request_sync_state(scope.clone()).await.expect("find").expect("exists");
    assert_eq!(stored.next_cursor.as_deref(), Some("checkpoint_resumable"));
}

#[tokio::test]
async fn begin_resumes_from_the_checkpoint_after_an_interrupted_partial_refresh() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-checkpoint-3", 3, "PR 3", PullRequestState::Open, &head)],
        next_cursor: Some("checkpoint_interrupted_token".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page.clone()).await.expect("ingest");

    let stored_partial =
        store.find_pull_request_sync_state(scope.clone()).await.expect("find").expect("exists");
    assert_eq!(stored_partial.status, PullRequestSyncStatus::Partial);
    assert_eq!(stored_partial.next_cursor.as_deref(), Some("checkpoint_interrupted_token"));

    let resumed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3);
    let resumed =
        store.begin_pull_request_refresh(scope.clone(), resumed_at).await.expect("begin resume");

    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.revision, 0);
    assert_eq!(resumed.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed.failure, None);
    assert_eq!(resumed.next_cursor.as_deref(), Some("checkpoint_interrupted_token"));
}

#[tokio::test]
async fn begin_restarts_from_the_first_page_after_a_complete_refresh() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-complete-1", 4, "PR 4", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page.clone()).await.expect("ingest");

    let completed =
        store.find_pull_request_sync_state(scope.clone()).await.expect("find").expect("exists");
    assert_eq!(completed.status, PullRequestSyncStatus::Complete);
    assert_eq!(completed.next_cursor, None);
    assert!(completed.last_complete_at.is_some());

    let restarted = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2))
        .await
        .expect("begin new refresh");

    assert_eq!(restarted.generation, 2);
    assert_eq!(restarted.revision, 0);
    assert_eq!(restarted.status, PullRequestSyncStatus::Partial);
    assert_eq!(restarted.next_cursor, None);
    assert_eq!(restarted.last_complete_at, completed.last_complete_at);
}

#[tokio::test]
async fn begin_restarts_from_the_first_page_after_a_non_resumable_failure() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item(
            "pr-non-resumable-1",
            5,
            "PR 5",
            PullRequestState::Open,
            &head,
        )],
        next_cursor: Some("checkpoint_before_invalid".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page.clone()).await.expect("ingest");

    let failed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2);
    store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            1,
            PullRequestSyncFailure::InvalidPage,
            failed_at,
        )
        .await
        .expect("fail");

    let restarted = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3))
        .await
        .expect("begin after non-resumable");

    assert_eq!(restarted.generation, 2);
    assert_eq!(restarted.revision, 0);
    assert_eq!(restarted.status, PullRequestSyncStatus::Partial);
    assert_eq!(restarted.failure, None);
    assert_eq!(restarted.next_cursor, None);
}

#[tokio::test]
async fn a_resumed_refresh_still_increments_the_generation() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let gen1 =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin 1");
    assert_eq!(gen1.generation, 1);

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation_item("pr-gen-1", 10, "PR 10", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_gen_test".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("ingest 1");

    store
        .fail_pull_request_refresh(
            scope.clone(),
            1,
            1,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
        )
        .await
        .expect("fail 1");

    let gen2 = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3))
        .await
        .expect("begin 2");
    assert_eq!(gen2.generation, 2);
    assert_eq!(gen2.next_cursor.as_deref(), Some("cursor_gen_test"));

    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: vec![observation_item("pr-gen-2", 11, "PR 11", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_gen_test_2".to_string()),
        observed_at: BASE_TIMESTAMP + (TIME_STEP_SECONDS * 4),
    };
    store.ingest_pull_request_page(page2.clone()).await.expect("ingest 2");

    store
        .fail_pull_request_refresh(
            scope.clone(),
            2,
            1,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP + (TIME_STEP_SECONDS * 5),
        )
        .await
        .expect("fail 2");

    let gen3 = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 6))
        .await
        .expect("begin 3");
    assert_eq!(gen3.generation, 3);
    assert_eq!(gen3.next_cursor.as_deref(), Some("cursor_gen_test_2"));
}

#[tokio::test]
async fn a_resumed_refresh_resets_the_revision_to_zero() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin");
    assert_eq!(started.revision, 0);

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-rev-1", 20, "PR 20", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_rev_1".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let outcome1 = store.ingest_pull_request_page(page1.clone()).await.expect("ingest 1");
    assert_eq!(outcome1.state.revision, 1);

    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 1,
        items: vec![observation_item("pr-rev-2", 21, "PR 21", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_rev_2".to_string()),
        observed_at: BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
    };
    let outcome2 = store.ingest_pull_request_page(page2.clone()).await.expect("ingest 2");
    assert_eq!(outcome2.state.revision, 2);

    store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            2,
            PullRequestSyncFailure::RateLimited { reset_at: None },
            BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3),
        )
        .await
        .expect("fail");

    let resumed = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 4))
        .await
        .expect("begin resumed");
    assert_eq!(resumed.revision, 0);
    assert_eq!(resumed.generation, started.generation + 1);

    let page3 = PullRequestPage {
        scope: scope.clone(),
        generation: resumed.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-rev-3", 22, "PR 22", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + (TIME_STEP_SECONDS * 5),
    };
    let outcome3 = store.ingest_pull_request_page(page3.clone()).await.expect("ingest 3");
    assert_eq!(outcome3.state.revision, 1);
}

#[tokio::test]
async fn a_stale_generation_page_is_still_refused_after_a_resume() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin 1");
    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-fence-1", 30, "PR 30", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_fence_1".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("ingest 1");

    store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            1,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
        )
        .await
        .expect("fail 1");

    let resumed = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3))
        .await
        .expect("begin 2");
    assert_eq!(resumed.generation, 2);

    let stale_page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 1,
        items: vec![observation_item("pr-fence-stale", 31, "PR 31", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + (TIME_STEP_SECONDS * 4),
    };
    let err = store
        .ingest_pull_request_page(stale_page.clone())
        .await
        .expect_err("stale generation page must be refused");

    assert!(matches!(err, Error::PullRequestSyncSuperseded { current: 2, expected: 1 }), "{err}");

    let current =
        store.find_pull_request_sync_state(scope.clone()).await.expect("find").expect("exists");
    assert_eq!(current.generation, 2);
    assert_eq!(current.revision, 0);

    let prs =
        store.list_pull_requests(scope.provider_repository_id.clone()).await.expect("list prs");
    let expected_prs_count = 2;
    assert_eq!(prs.len(), expected_prs_count);
    assert_eq!(prs[0].remote_pull_request_id, "pr-fence-1");
}

#[tokio::test]
async fn a_resumed_walk_does_not_remove_pull_requests_ingested_before_the_interruption() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let started =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin 1");
    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![
            observation_item("pr-tombstone-1", 40, "PR 40", PullRequestState::Open, &head),
            observation_item("pr-tombstone-2", 41, "PR 41", PullRequestState::Open, &head),
        ],
        next_cursor: Some("cursor_page_1_tombstone".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store.ingest_pull_request_page(page1.clone()).await.expect("ingest page 1");

    let initial_prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("list prs before interruption");
    let expected_initial_count = 3;
    assert_eq!(initial_prs.len(), expected_initial_count);
    let mut initial_ids: Vec<String> = initial_prs.iter().map(|pr| pr.id.to_string()).collect();
    initial_ids.sort();

    store
        .fail_pull_request_refresh(
            scope.clone(),
            started.generation,
            1,
            PullRequestSyncFailure::PageCap,
            BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
        )
        .await
        .expect("fail with page cap");

    let resumed = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3))
        .await
        .expect("resume");
    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.next_cursor.as_deref(), Some("cursor_page_1_tombstone"));

    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: resumed.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-tombstone-3", 42, "PR 42", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + (TIME_STEP_SECONDS * 4),
    };
    store.ingest_pull_request_page(page2.clone()).await.expect("ingest page 2");

    let final_prs = store
        .list_pull_requests(scope.provider_repository_id.clone())
        .await
        .expect("list prs after complete resume");
    let expected_final_count = 4;
    assert_eq!(final_prs.len(), expected_final_count);

    let final_ids: Vec<String> = final_prs.iter().map(|pr| pr.id.to_string()).collect();
    for id in &initial_ids {
        assert!(final_ids.contains(id));
    }
}

#[tokio::test]
async fn a_superseded_refresh_failure_is_typed_and_records_nothing() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&store, &head).await;
    let scope = primary_sync_scope();

    let stale =
        store.begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP).await.expect("begin 1");
    let newer = store
        .begin_pull_request_full_refresh(scope.clone(), BASE_TIMESTAMP + TIME_STEP_SECONDS)
        .await
        .expect("begin 2");
    assert!(newer.generation > stale.generation);

    let err = store
        .fail_pull_request_refresh(
            scope.clone(),
            stale.generation,
            stale.revision,
            PullRequestSyncFailure::Offline,
            BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
        )
        .await
        .expect_err("superseded failure must be refused");
    assert!(matches!(err, Error::PullRequestSyncSuperseded { .. }), "{err}");

    let after =
        store.find_pull_request_sync_state(scope.clone()).await.expect("find").expect("exists");
    assert_eq!(after, newer);
}

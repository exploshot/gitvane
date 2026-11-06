// see NGG-226

use std::collections::HashMap;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use shared_types::pull_request_change_size::ChangeSizeStatus;
use store::{
    AnchorState, CommitOid, DraftCommentRecord, MAX_LABEL_BYTES, MAX_PULL_REQUEST_LABELS,
    MAX_PULL_REQUEST_PAGE_SIZE, MAX_SERIALIZED_LABELS_JSON_BYTES, MAX_TEXT_FIELD_BYTES,
    PullRequestObservation, PullRequestPage, PullRequestReviewDecision, PullRequestState,
    PullRequestSyncFailure, PullRequestSyncScope, PullRequestSyncStatus, RecordId,
    ReviewDraftRecord, ReviewDraftState, SQL_TABLE_NAMES, StoredProviderKind, open_migrated,
    sql_database_path,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    PULL_REQUEST_ID_SEED, REVIEW_DRAFT_ID_SEED, created_table_names, draft_comment,
    insert_provider_account_before_login, insert_provider_repository_before_full_path,
    open_before_durable, open_in, provider_account, provider_repository, pull_request, repository,
    revert_after, revert_through, review_draft, scratch, seed_chain, seeded_id, seeded_oid,
    user_table_names, worktree,
};

const FIRST_HEAD_SEED: &str = "aa";
const SECOND_HEAD_SEED: &str = "bb";
const MULTI_PAGE_TOTAL_ITEMS: usize = 120;
const MULTI_PAGE_FIRST_SLICE: usize = 75;
const MULTI_PAGE_SECOND_START: usize = 55;
const OVERLAP_ITEMS: usize = MULTI_PAGE_FIRST_SLICE - MULTI_PAGE_SECOND_START;
const ROLLBACK_INITIAL_ITEMS: usize = 3;
const INDUCED_FAIL_KEY: &str = "fail-trigger-pr";
const TIME_STEP_SECONDS: i64 = 10;
const FUTURE_RETRY_TIMESTAMP: i64 = i64::MAX;
const DUE_RETRY_TIMESTAMP: i64 = 0;
const OVERSIZED_FIELD_LENGTH: usize = MAX_TEXT_FIELD_BYTES + 1;
const OVERSIZED_PAGE_LENGTH: usize = MAX_PULL_REQUEST_PAGE_SIZE + 1;
const SQLITE_FOREIGN_KEY_FAILURE: &str = "FOREIGN KEY constraint failed";
const MIGRATION_1_UP: &str = include_str!("../migrations/00000000000001_initial/up.sql");
const MIGRATION_2_UP: &str =
    include_str!("../migrations/00000000000002_pull_request_sync_state/up.sql");
const MIGRATION_2_DOWN: &str =
    include_str!("../migrations/00000000000002_pull_request_sync_state/down.sql");
const MIGRATION_RICH_PROJECTION_VERSION: &str = "00000000000003";
const PULL_REQUEST_SYNC_STATE_TABLE: &str = "pull_request_sync_state";
const SECONDARY_REPO_FULL_PATH: &str = "exploshot/secondary-repo";
const PROVIDER_FAILURE_CODE: &str = "provider";
const PROVIDER_FAILURE_MESSAGE: &str = "Provider request failed";
const INVALID_PROVIDER_FAILURE_STATUS: i32 = -1;
const BEFORE_CONFLICT_ATTEMPT_MIGRATION: &str = "00000000000053";
const CHANGE_SIZE_STATUS_MIGRATION: &str = "00000000000056";

fn provider_failure() -> PullRequestSyncFailure {
    PullRequestSyncFailure::provider(PROVIDER_FAILURE_CODE, None, PROVIDER_FAILURE_MESSAGE)
}

fn sorted_table_names(names: &[String]) -> Vec<String> {
    let mut sorted = names.to_vec();
    sorted.sort();
    sorted
}

fn sorted_expected_tables<'a>(sources: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut expected: Vec<String> = sources.into_iter().flat_map(created_table_names).collect();
    expected.sort();
    expected
}

fn latest_migrated_table_names() -> Vec<String> {
    let mut expected: Vec<String> = SQL_TABLE_NAMES.iter().map(|name| (*name).to_owned()).collect();
    expected.sort();
    expected
}

fn historical_migrated_table_names() -> Vec<String> {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    let mut expected = user_table_names(&mut connection);
    expected.sort();
    expected
}

fn primary_sync_scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    }
}

fn assert_pull_request_flow_facts_survive_store_round_trip_and_reopen() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id).unwrap().unwrap();
    record.state = PullRequestState::Merged;
    record.facts.created_at = Some(BASE_TIMESTAMP - 300);
    record.facts.closed_at = Some(BASE_TIMESTAMP - 100);
    record.facts.first_review_at = Some(BASE_TIMESTAMP - 200);
    record.facts.review_rounds = Some(3);
    store::upsert_pull_request(&mut connection, &record).unwrap();
    drop(connection);
    let mut connection = open_in(directory.path());
    let persisted = store::find_pull_request(&mut connection, &id).unwrap().unwrap();
    assert_eq!(persisted.facts.created_at, record.facts.created_at);
    assert_eq!(persisted.facts.closed_at, record.facts.closed_at);
    assert_eq!(persisted.facts.first_review_at, record.facts.first_review_at);
    assert_eq!(persisted.facts.review_rounds, record.facts.review_rounds);
    record.state = PullRequestState::Open;
    record.facts.closed_at = None;
    store::upsert_pull_request(&mut connection, &record).unwrap();
    let reopened = store::find_pull_request(&mut connection, &id).unwrap().unwrap();
    assert_eq!(reopened.facts.closed_at, None);
}

#[test]
fn legacy_absent_change_size_remains_unsettled_after_migration() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    revert_through(&mut connection, CHANGE_SIZE_STATUS_MIGRATION);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("legacy GitLab account stored");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    diesel::sql_query(
        "UPDATE pull_request SET change_size_head_oid = head_oid, change_size_base_oid = base_oid, additions = NULL, deletions = NULL, has_conflict = 0, conflict_attempt_head_oid = head_oid, facts_refreshed_at = fetched_at WHERE id = ?",
    )
    .bind::<diesel::sql_types::Text, _>(id.as_str())
    .execute(&mut connection)
    .expect("legacy empty diff state stored");
    drop(connection);

    let mut connection = open_in(directory.path());
    let stored = store::find_pull_request(&mut connection, &id)
        .expect("migrated pull request lookup")
        .expect("migrated pull request exists");
    assert_eq!(stored.facts.change_size_head_oid, Some(head));
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_status, None);
    let targets = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("migrated cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);
}

#[test]
fn changed_head_clears_cached_change_size_when_the_new_diff_is_absent() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.additions = Some(12);
    record.facts.deletions = Some(3);
    record.facts.change_size_head_oid = Some(first_head.clone());
    store::upsert_pull_request(&mut connection, &record).expect("cached change size stored");

    record.head_oid = second_head;
    record.facts.additions = None;
    record.facts.deletions = None;
    record.facts.change_size_head_oid = None;
    store::upsert_pull_request(&mut connection, &record).expect("new head stored");
    let stored = store::find_pull_request(&mut connection, &id)
        .expect("updated pull request lookup")
        .expect("updated pull request exists");
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_head_oid, Some(first_head));
    assert_pull_request_flow_facts_survive_store_round_trip_and_reopen();
}

#[test]
fn changed_base_clears_old_size_and_stores_an_absent_diff_for_the_new_key() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let first_base = seeded_oid(SECOND_HEAD_SEED);
    let second_base = seeded_oid("cc");
    seed_chain(&mut connection, &head);
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.base_oid = Some(first_base.clone());
    record.facts.additions = Some(12);
    record.facts.deletions = Some(3);
    record.facts.change_size_head_oid = Some(head.clone());
    record.facts.change_size_base_oid = Some(first_base);
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    store::upsert_pull_request(&mut connection, &record).expect("first size");

    record.base_oid = Some(second_base.clone());
    record.facts.additions = None;
    record.facts.deletions = None;
    record.facts.change_size_base_oid = Some(second_base.clone());
    store::upsert_pull_request(&mut connection, &record).expect("capped size");
    let stored = store::find_pull_request(&mut connection, &id)
        .expect("updated pull request lookup")
        .expect("updated pull request exists");
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_head_oid, Some(head));
    assert_eq!(stored.facts.change_size_base_oid, Some(second_base));
}

#[test]
fn capped_gitlab_change_size_is_settled_for_the_recorded_head() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let next_head = seeded_oid(SECOND_HEAD_SEED);
    let base = seeded_oid("cc");
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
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
    store::upsert_pull_request(&mut connection, &record).expect("capped size stored");

    let targets =
        store::list_pull_request_cache_targets(&mut connection, None).expect("cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(!targets.targets[0].needs_fact_refresh);
    let stored = store::find_pull_request(&mut connection, &id)
        .expect("capped pull request lookup")
        .expect("capped pull request exists");
    assert_eq!(stored.facts.additions, None);
    assert_eq!(stored.facts.deletions, None);
    assert_eq!(stored.facts.change_size_head_oid, Some(head));

    for state in [PullRequestState::Closed, PullRequestState::Merged] {
        record.state = state;
        record.facts.change_size_status = None;
        store::upsert_pull_request(&mut connection, &record).expect("closed change size missing");
        let closed = store::list_pull_request_cache_targets(&mut connection, None)
            .expect("closed cache targets");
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
    store::upsert_pull_request(&mut connection, &record).expect("new head stored");
    let changed = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("changed head targets");
    assert_eq!(changed.targets.len(), targets.targets.len());
    assert!(changed.targets[0].needs_fact_refresh);
}

#[test]
fn unknown_gitlab_conflict_is_requeued_only_after_the_head_changes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.change_size_head_oid = Some(first_head.clone());
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    store::upsert_pull_request(&mut connection, &record).expect("pending conflict stored");
    let pending = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("pending cache targets");
    assert_eq!(pending.targets.len(), 1);
    assert!(pending.targets[0].needs_fact_refresh);

    record.facts.conflict_attempt_head_oid = Some(first_head.clone());
    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    store::upsert_pull_request(&mut connection, &record).expect("attempted conflict stored");
    let attempted = store::find_pull_request(&mut connection, &id)
        .expect("attempted pull request lookup")
        .expect("attempted pull request exists");
    assert_eq!(attempted.facts.has_conflict, None);
    assert_eq!(attempted.facts.conflict_attempt_head_oid, Some(first_head));
    let settled = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("settled cache targets");
    assert_eq!(settled.targets.len(), pending.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);

    record.head_oid = second_head.clone();
    record.facts.change_size_head_oid = Some(second_head);
    record.facts.change_size_status = None;
    store::upsert_pull_request(&mut connection, &record).expect("new head stored");
    let changed = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("changed cache targets");
    assert_eq!(changed.targets.len(), pending.targets.len());
    assert!(changed.targets[0].needs_fact_refresh);
}

#[test]
fn pending_gitlab_conflict_refresh_is_due_only_after_retry_timestamp() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head.clone());
    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    record.facts.change_size_head_oid = Some(head);
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    store::upsert_pull_request(&mut connection, &record).expect("pending conflict stored");
    let waiting = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("waiting cache targets");
    assert_eq!(waiting.targets.len(), 1);
    assert!(!waiting.targets[0].needs_fact_refresh);
    let scope = primary_sync_scope();
    let waiting_snapshot =
        store::read_pull_request_cache(&mut connection, &scope, None).expect("waiting cache");
    assert_eq!(waiting_snapshot.items.len(), 1);
    assert!(!waiting_snapshot.needs_fact_refresh);

    record.facts.conflict_retry_after = Some(DUE_RETRY_TIMESTAMP);
    store::upsert_pull_request(&mut connection, &record).expect("due conflict stored");
    let due =
        store::list_pull_request_cache_targets(&mut connection, None).expect("due cache targets");
    assert_eq!(due.targets.len(), waiting.targets.len());
    assert!(due.targets[0].needs_fact_refresh);
    let due_snapshot =
        store::read_pull_request_cache(&mut connection, &scope, None).expect("due cache");
    assert_eq!(due_snapshot.items.len(), waiting_snapshot.items.len());
    assert!(due_snapshot.needs_fact_refresh);
}

#[test]
fn changed_gitlab_target_clears_cached_conflict_without_a_new_detail_result() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    let first_base = seeded_oid(SECOND_HEAD_SEED);
    let second_base = seeded_oid("cc");
    let first_target = seeded_oid("dd");
    let second_target = seeded_oid("ee");
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.base_oid = Some(first_base);
    record.facts.base_ref_name = Some("main".to_owned());
    record.facts.presence.base_ref_name = true;
    record.facts.has_conflict = Some(true);
    record.facts.conflict_target_oid = Some(first_target);
    record.facts.presence.has_conflict = true;
    record.facts.change_size_head_oid = Some(head);
    store::upsert_pull_request(&mut connection, &record).expect("initial conflict stored");

    record.base_oid = Some(second_base);
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = false;
    store::upsert_pull_request(&mut connection, &record).expect("changed base stored");
    let changed_base = store::find_pull_request(&mut connection, &id)
        .expect("changed base lookup")
        .expect("pull request exists");
    assert_eq!(changed_base.facts.has_conflict, None);
    let targets =
        store::list_pull_request_cache_targets(&mut connection, None).expect("cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);

    record.facts.has_conflict = Some(false);
    record.facts.presence.has_conflict = true;
    store::upsert_pull_request(&mut connection, &record).expect("settled conflict stored");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = false;
    record.facts.base_ref_name = Some("release".to_owned());
    store::upsert_pull_request(&mut connection, &record).expect("changed branch stored");
    let changed_branch = store::find_pull_request(&mut connection, &id)
        .expect("changed branch lookup")
        .expect("pull request exists");
    assert_eq!(changed_branch.facts.has_conflict, None);
    assert_eq!(changed_branch.facts.base_ref_name.as_deref(), Some("release"));
    let pending = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("pending cache targets");
    assert_eq!(pending.targets.len(), targets.targets.len());
    assert!(pending.targets[0].needs_fact_refresh);

    record.facts.has_conflict = Some(true);
    record.facts.presence.has_conflict = true;
    store::upsert_pull_request(&mut connection, &record).expect("branch conflict settled");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = false;
    record.facts.conflict_target_oid = Some(second_target.clone());
    store::upsert_pull_request(&mut connection, &record).expect("target commit stored");
    let changed_target = store::find_pull_request(&mut connection, &id)
        .expect("changed target lookup")
        .expect("pull request exists");
    assert_eq!(changed_target.facts.has_conflict, None);
    assert_eq!(changed_target.facts.conflict_target_oid, Some(second_target));
}

#[test]
fn gitlab_conflict_target_migration_requeues_preexisting_classifications() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = Some(true);
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head.clone());
    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    record.facts.change_size_head_oid = Some(head);
    store::upsert_pull_request(&mut connection, &record).expect("old conflict stored");
    revert_after(&mut connection, BEFORE_CONFLICT_ATTEMPT_MIGRATION);
    drop(connection);

    let mut migrated = open_in(directory.path());
    let cached = store::find_pull_request(&mut migrated, &id)
        .expect("migrated pull request lookup")
        .expect("pull request exists");
    assert_eq!(cached.facts.has_conflict, None);
    assert_eq!(cached.facts.conflict_target_oid, None);
    assert_eq!(cached.facts.conflict_attempt_head_oid, None);
    assert_eq!(cached.facts.conflict_retry_after, None);
    let targets =
        store::list_pull_request_cache_targets(&mut migrated, None).expect("cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);
}

#[test]
fn failed_gitlab_conflict_refresh_keeps_the_unattempted_head_queued() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.change_size_head_oid = Some(head.clone());
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    record.facts.presence.additions = true;
    record.facts.presence.deletions = true;
    store::upsert_pull_request(&mut connection, &record).expect("pending conflict stored");
    let scope = primary_sync_scope();
    let started = store::begin_pull_request_full_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("full refresh started");
    let failed = store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        started.revision,
        provider_failure(),
        BASE_TIMESTAMP + TIME_STEP_SECONDS,
    )
    .expect("failed refresh stored");
    assert_eq!(failed.status, PullRequestSyncStatus::Failed);
    let still_pending = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("pending cache targets");
    assert_eq!(still_pending.targets.len(), 1);
    assert!(still_pending.targets[0].needs_fact_refresh);
    let unchanged = store::find_pull_request(&mut connection, &id)
        .expect("failed pull request lookup")
        .expect("pull request exists");
    assert_eq!(unchanged.facts.conflict_attempt_head_oid, None);

    record.facts.conflict_attempt_head_oid = Some(head.clone());
    store::upsert_pull_request(&mut connection, &record).expect("successful attempt stored");
    let settled = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("settled cache targets");
    assert_eq!(settled.targets.len(), still_pending.targets.len());
    assert!(settled.targets[0].needs_fact_refresh);
}

#[test]
fn unknown_github_conflict_without_a_deadline_is_due_on_the_same_head() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    store::upsert_pull_request(&mut connection, &record).expect("pending conflict stored");
    let pending = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("pending cache targets");
    assert_eq!(pending.targets.len(), 1);
    assert!(pending.targets[0].needs_fact_refresh);

    record.facts.conflict_attempt_head_oid = Some(first_head);
    store::upsert_pull_request(&mut connection, &record).expect("attempted conflict stored");
    let still_due = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("unknown cache targets");
    assert_eq!(still_due.targets.len(), pending.targets.len());
    assert!(still_due.targets[0].needs_fact_refresh);

    record.facts.has_conflict = Some(false);
    store::upsert_pull_request(&mut connection, &record).expect("definitive conflict stored");
    let settled = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("settled cache targets");
    assert_eq!(settled.targets.len(), pending.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);

    record.head_oid = second_head;
    record.facts.has_conflict = None;
    store::upsert_pull_request(&mut connection, &record).expect("new head stored");
    let changed = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("changed cache targets");
    assert_eq!(changed.targets.len(), pending.targets.len());
    assert!(changed.targets[0].needs_fact_refresh);
}

#[test]
fn github_conflict_retry_treats_a_missing_deadline_as_due() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head);
    store::upsert_pull_request(&mut connection, &record).expect("unscheduled attempt stored");
    let account_id = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    assert!(store::next_conflict_retry_after(&mut connection, &account_id).unwrap().is_some());
    let unscheduled = store::list_pull_request_cache_targets(&mut connection, None).unwrap();
    assert_eq!(unscheduled.targets.len(), 1);
    assert!(unscheduled.targets[0].needs_fact_refresh);

    record.facts.conflict_retry_after = Some(FUTURE_RETRY_TIMESTAMP);
    store::upsert_pull_request(&mut connection, &record).expect("scheduled attempt stored");
    assert_eq!(
        store::next_conflict_retry_after(&mut connection, &account_id).unwrap(),
        Some(FUTURE_RETRY_TIMESTAMP)
    );
    let waiting = store::list_pull_request_cache_targets(&mut connection, None).unwrap();
    assert_eq!(waiting.targets.len(), 1);
    assert!(!waiting.targets[0].needs_fact_refresh);

    record.facts.conflict_retry_after = Some(DUE_RETRY_TIMESTAMP);
    store::upsert_pull_request(&mut connection, &record).expect("due attempt stored");
    assert_eq!(
        store::next_conflict_retry_after(&mut connection, &account_id).unwrap(),
        Some(DUE_RETRY_TIMESTAMP)
    );
    let due = store::list_pull_request_cache_targets(&mut connection, None).unwrap();
    assert_eq!(due.targets.len(), 1);
    assert!(due.targets[0].needs_fact_refresh);
}

#[test]
fn gitlab_unknown_conflict_without_a_deadline_is_due_until_definitive() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let id = seeded_id(PULL_REQUEST_ID_SEED);
    let mut record = store::find_pull_request(&mut connection, &id)
        .expect("pull request lookup")
        .expect("pull request exists");
    record.facts.has_conflict = None;
    record.facts.presence.has_conflict = true;
    record.facts.conflict_attempt_head_oid = Some(head.clone());
    record.facts.change_size_head_oid = Some(head);
    record.facts.change_size_status = Some(ChangeSizeStatus::TooLarge);
    store::upsert_pull_request(&mut connection, &record).expect("unknown conflict stored");
    let targets = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("unknown cache targets");
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);
    let account_id = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    assert!(store::next_conflict_retry_after(&mut connection, &account_id).unwrap().is_some());

    record.facts.has_conflict = Some(false);
    store::upsert_pull_request(&mut connection, &record).expect("definitive conflict stored");
    let settled = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("settled cache targets");
    assert_eq!(settled.targets.len(), targets.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);
    assert_eq!(store::next_conflict_retry_after(&mut connection, &account_id).unwrap(), None);
}

#[test]
fn full_fact_refresh_restarts_at_the_first_page_after_a_saved_cursor() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();
    let first = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("first refresh");
    let old_item = observation_item("older-pr", 23, "Old", PullRequestState::Open, &head);
    store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: scope.clone(),
            generation: first.generation,
            expected_revision: first.revision,
            items: vec![old_item],
            next_cursor: Some("saved-first-page-cursor".to_string()),
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
        },
    )
    .expect("saved first page");

    let full = store::begin_pull_request_full_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    )
    .expect("full refresh");
    assert_eq!(full.next_cursor, None);
    let mut refreshed = observation_item("older-pr", 23, "Old", PullRequestState::Open, &head);
    refreshed.facts.ci_status = Some("failure".to_string());
    let first_page = store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: scope.clone(),
            generation: full.generation,
            expected_revision: full.revision,
            items: vec![refreshed],
            next_cursor: Some("fresh-second-page-cursor".to_string()),
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
        },
    )
    .expect("refreshed first page");
    use store::sql_schema::pull_request::dsl as pr_dsl;
    diesel::update(pr_dsl::pull_request.find(seeded_id(PULL_REQUEST_ID_SEED)))
        .set(pr_dsl::facts_refreshed_at.eq(Some(BASE_TIMESTAMP)))
        .execute(&mut connection)
        .expect("existing cached PR marked");
    let pending = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("pending refresh targets");
    let target_population = pending.targets.len();
    assert!(target_population >= 1);
    assert!(pending.targets.iter().any(|target| {
        target.provider_repository_id == scope.provider_repository_id && target.needs_fact_refresh
    }));
    let complete = store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: scope.clone(),
            generation: full.generation,
            expected_revision: first_page.state.revision,
            items: vec![observation_item("newer-pr", 24, "New", PullRequestState::Open, &head)],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 4,
        },
    )
    .expect("complete full refresh");
    assert_eq!(complete.state.status, PullRequestSyncStatus::Complete);
    let refreshed_targets = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("completed refresh targets");
    assert!(refreshed_targets.targets.iter().any(|target| {
        target.provider_repository_id == scope.provider_repository_id && !target.needs_fact_refresh
    }));
    let population: i64 = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .count()
        .get_result(&mut connection)
        .expect("PR population");
    assert!(population >= 3);
    let first_page_fact: Option<String> = pr_dsl::pull_request
        .filter(pr_dsl::remote_pull_request_id.eq("older-pr"))
        .select(pr_dsl::ci_status)
        .first(&mut connection)
        .expect("first page fact");
    assert_eq!(first_page_fact.as_deref(), Some("failure"));
}

#[test]
fn gitlab_stack_membership_uses_open_parent_branches_across_pages() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(seeded_id(PROVIDER_ACCOUNT_ID_SEED)))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");
    let scope = primary_sync_scope();
    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("begin sync");
    let mut parent = observation_item("parent", 23, "Parent", PullRequestState::Open, &head);
    parent.facts.head_ref_name = Some("feature-parent".to_string());
    parent.facts.base_ref_name = Some("main".to_string());
    let first = store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: scope.clone(),
            generation: started.generation,
            expected_revision: started.revision,
            items: vec![parent],
            next_cursor: Some("second-page".to_string()),
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
        },
    )
    .expect("parent page");
    let mut child = observation_item("child", 24, "Child", PullRequestState::Open, &head);
    child.facts.head_ref_name = Some("feature-child".to_string());
    child.facts.base_ref_name = Some("feature-parent".to_string());
    let mut unrelated = observation_item("unrelated", 25, "Other", PullRequestState::Open, &head);
    unrelated.facts.base_ref_name = Some("main".to_string());
    store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: scope.clone(),
            generation: started.generation,
            expected_revision: first.state.revision,
            items: vec![child, unrelated],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
        },
    )
    .expect("complete page set");
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let rows: Vec<(String, Option<bool>)> = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .select((pr_dsl::remote_pull_request_id, pr_dsl::is_stacked))
        .load(&mut connection)
        .expect("stack rows");
    let population = rows.len();
    assert!(population >= 4);
    assert_eq!(rows.iter().find(|row| row.0 == "parent").map(|row| row.1), Some(Some(false)));
    assert_eq!(rows.iter().find(|row| row.0 == "child").map(|row| row.1), Some(Some(true)));
    assert_eq!(rows.iter().find(|row| row.0 == "unrelated").map(|row| row.1), Some(Some(false)));

    let restarted = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
    )
    .expect("next sync");
    let mut closed_parent =
        observation_item("parent", 23, "Parent", PullRequestState::Closed, &head);
    closed_parent.facts.head_ref_name = Some("feature-parent".to_string());
    closed_parent.facts.base_ref_name = Some("main".to_string());
    store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope: scope.clone(),
            generation: restarted.generation,
            expected_revision: restarted.revision,
            items: vec![closed_parent],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 4,
        },
    )
    .expect("closed parent page");
    let child_is_stacked: Option<bool> = pr_dsl::pull_request
        .filter(pr_dsl::remote_pull_request_id.eq("child"))
        .select(pr_dsl::is_stacked)
        .first(&mut connection)
        .expect("child stack membership");
    assert_eq!(child_is_stacked, Some(false));
}

#[test]
fn stack_recomputation_does_not_update_rows_without_stack_facts() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let scope = primary_sync_scope();
    let untouched_population: i64 = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .filter(pr_dsl::provider_is_stacked.is_null())
        .filter(pr_dsl::base_ref_name.is_null())
        .filter(pr_dsl::is_stacked.is_null())
        .count()
        .get_result(&mut connection)
        .expect("all-null PR population");
    assert!(untouched_population >= 1);
    connection
        .batch_execute(
            "CREATE TEMP TRIGGER reject_all_null_stack_update \
             BEFORE UPDATE OF is_stacked ON pull_request \
             WHEN OLD.provider_is_stacked IS NULL \
             AND OLD.base_ref_name IS NULL \
             AND OLD.is_stacked IS NULL \
             BEGIN SELECT RAISE(ABORT, 'all-null PR was updated'); END",
        )
        .expect("guard all-null PR");
    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("begin sync");
    let mut observed = observation_item("stacked", 23, "Stacked", PullRequestState::Open, &head);
    observed.facts.base_ref_name = Some("main".to_string());
    store::ingest_pull_request_page(
        &mut connection,
        &PullRequestPage {
            scope,
            generation: started.generation,
            expected_revision: started.revision,
            items: vec![observed],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
        },
    )
    .expect("all-null PR remains untouched");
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

#[test]
fn review_identity_insert_during_page_fetch_preserves_sync_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account stored");
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("provider repository stored");
    let scope = primary_sync_scope();
    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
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
    let resolved_id =
        store::insert_review_pull_request_if_missing(&mut connection, &review_identity)
            .expect("review identity inserted during page fetch");
    assert_eq!(resolved_id, review_identity.id);
    let in_flight = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("sync state lookup")
        .expect("sync state");
    assert_eq!(in_flight.revision, page.expected_revision);

    let outcome = store::ingest_pull_request_page(&mut connection, &page)
        .expect("fetched page ingested after review identity insert");
    assert_eq!(outcome.state.status, PullRequestSyncStatus::Complete);
    assert_eq!(outcome.state.revision, page.expected_revision + 1);
    let stored = store::find_pull_request(&mut connection, &resolved_id)
        .expect("pull request lookup")
        .expect("pull request retained");
    assert_eq!(stored.id, resolved_id);
    assert_eq!(stored.title, "synced title");
}

#[test]
fn multi_item_page_sets_fact_refresh_per_conflict_attempt() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();
    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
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
    let outcome = store::ingest_pull_request_page(&mut connection, &page).expect("page ingested");
    assert_eq!(outcome.inserted, 2);
    assert_eq!(outcome.updated, 1);

    use store::sql_schema::pull_request::dsl as pr_dsl;
    let rows: Vec<(String, Option<i64>)> = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .select((pr_dsl::remote_pull_request_id, pr_dsl::facts_refreshed_at))
        .load(&mut connection)
        .expect("fact refresh rows");
    assert_eq!(rows.len(), 3);
    let by_key: HashMap<String, Option<i64>> = rows.into_iter().collect();
    assert_eq!(by_key.get("pr-22"), Some(&None));
    assert_eq!(by_key.get("pr-attempted"), Some(&Some(observed_at)));
    assert_eq!(by_key.get("pr-ready"), Some(&Some(observed_at)));
}

#[test]
fn existing_drafting_submitted_and_comment_reconciliation_under_refresh() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &first_head);

    let drafting_draft = review_draft(&first_head, ReviewDraftState::Drafting);
    let comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &first_head)];
    store::save_review_draft(&mut connection, &drafting_draft, &comments)
        .expect("drafting review saved");

    let submitted_id = seeded_id("55");
    let mut submitted_draft = review_draft(&first_head, ReviewDraftState::Drafting);
    submitted_draft.id = submitted_id.clone();
    store::save_review_draft(&mut connection, &submitted_draft, &[])
        .expect("submitted review saved");
    store::transition_review_draft_state(
        &mut connection,
        &submitted_id,
        ReviewDraftState::Drafting,
        ReviewDraftState::Submitting,
        BASE_TIMESTAMP + 1,
    )
    .expect("drafting to submitting");
    store::transition_review_draft_state(
        &mut connection,
        &submitted_id,
        ReviewDraftState::Submitting,
        ReviewDraftState::Submitted,
        BASE_TIMESTAMP + 2,
    )
    .expect("submitting to submitted");

    let scope = primary_sync_scope();
    let initial_state = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("refresh begun");
    assert_eq!(initial_state.generation, 1);
    assert_eq!(initial_state.revision, 0);
    assert_eq!(initial_state.status, PullRequestSyncStatus::Partial);

    let observed_at = BASE_TIMESTAMP + TIME_STEP_SECONDS;
    let original_pr = store::find_pull_request(&mut connection, &seeded_id(PULL_REQUEST_ID_SEED))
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

    let outcome = store::ingest_pull_request_page(&mut connection, &page).expect("page ingested");
    assert_eq!(outcome.inserted, 0);
    assert_eq!(outcome.updated, 1);
    assert_eq!(outcome.reconciliation.advanced_drafts, 1);
    assert_eq!(outcome.reconciliation.staled_comments, 1);
    assert_eq!(outcome.state.status, PullRequestSyncStatus::Complete);
    assert_eq!(outcome.state.revision, 1);
    assert_eq!(outcome.state.last_page_at, Some(observed_at));
    assert_eq!(outcome.state.last_complete_at, Some(observed_at));

    let refreshed_drafting = store::find_review_draft(&mut connection, &drafting_draft.id)
        .expect("drafting draft lookup")
        .expect("drafting draft present");
    assert_eq!(refreshed_drafting.head_oid, second_head);

    let refreshed_submitted = store::find_review_draft(&mut connection, &submitted_id)
        .expect("submitted draft lookup")
        .expect("submitted draft present");
    assert_eq!(refreshed_submitted.head_oid, first_head);

    let stored_comments =
        store::list_draft_comments(&mut connection, &drafting_draft.id).expect("comments listed");
    assert_eq!(stored_comments.len(), 1);
    assert_eq!(stored_comments[0].anchor_state, AnchorState::Stale);

    let refreshed_pr = store::find_pull_request(&mut connection, &seeded_id(PULL_REQUEST_ID_SEED))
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
    let gen2_state =
        store::begin_pull_request_refresh(&mut connection, &scope, second_refresh_time)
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
        store::ingest_pull_request_page(&mut connection, &page_gen2).expect("gen2 page ingested");
    assert_eq!(outcome_gen2.inserted, 0);
    assert_eq!(outcome_gen2.updated, 1);
    assert_eq!(outcome_gen2.reconciliation.advanced_drafts, 0);
    assert_eq!(outcome_gen2.reconciliation.staled_comments, 0);

    let all_prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("pull requests listed");
    assert_eq!(all_prs.len(), 1);
    assert_eq!(all_prs[0].id, seeded_id(PULL_REQUEST_ID_SEED));
}

#[test]
fn multi_page_ingestion_with_overlap_and_second_refresh_stable_ids() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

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
    store::begin_pull_request_refresh(&mut connection, &scope, refresh_time)
        .expect("refresh begun");

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: page1_items,
        next_cursor: Some("cursor-page-2".to_string()),
        observed_at: refresh_time + TIME_STEP_SECONDS,
    };
    let outcome1 =
        store::ingest_pull_request_page(&mut connection, &page1).expect("page 1 ingested");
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
    let outcome2 =
        store::ingest_pull_request_page(&mut connection, &page2).expect("page 2 ingested");
    let expected_new = MULTI_PAGE_TOTAL_ITEMS - MULTI_PAGE_FIRST_SLICE;
    assert_eq!(outcome2.inserted, expected_new);
    assert_eq!(outcome2.updated, OVERLAP_ITEMS);
    assert_eq!(outcome2.state.status, PullRequestSyncStatus::Complete);
    assert_eq!(outcome2.state.revision, 2);

    let prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("pull requests listed");
    let initial_count = prs.len();
    assert!(initial_count >= MULTI_PAGE_TOTAL_ITEMS);
    let original_ids: HashMap<String, RecordId> =
        prs.iter().map(|pr| (pr.remote_pull_request_id.clone(), pr.id.clone())).collect();
    assert_eq!(original_ids.len(), initial_count);

    let second_refresh_time = BASE_TIMESTAMP + TIME_STEP_SECONDS * 10;
    store::begin_pull_request_refresh(&mut connection, &scope, second_refresh_time)
        .expect("second refresh begun");

    let refresh2_page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: distinct_items[..MULTI_PAGE_FIRST_SLICE].to_vec(),
        next_cursor: Some("cursor-page-2".to_string()),
        observed_at: second_refresh_time + TIME_STEP_SECONDS,
    };
    let ref2_outcome1 = store::ingest_pull_request_page(&mut connection, &refresh2_page1)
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
    let ref2_outcome2 = store::ingest_pull_request_page(&mut connection, &refresh2_page2)
        .expect("refresh2 page 2 ingested");
    assert_eq!(ref2_outcome2.inserted, 0);
    assert_eq!(ref2_outcome2.updated, distinct_items.len() - MULTI_PAGE_SECOND_START);

    let prs_after = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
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

#[test]
fn all_or_nothing_rollback_on_induced_sql_failure_and_validation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

    let initial_draft = review_draft(&head, ReviewDraftState::Drafting);
    let initial_comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &head)];
    store::save_review_draft(&mut connection, &initial_draft, &initial_comments)
        .expect("rollback draft saved");
    let comments_before = store::list_draft_comments(&mut connection, &initial_draft.id)
        .expect("initial comments listed");
    assert_eq!(comments_before.len(), 1);
    let scope = primary_sync_scope();
    store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("refresh begun");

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
    store::ingest_pull_request_page(&mut connection, &page1).expect("page 1 ingested");

    let pre_existing = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("listing before induced failure");
    let pre_count = pre_existing.len();
    assert!(pre_count >= ROLLBACK_INITIAL_ITEMS);

    connection
        .batch_execute(
            "CREATE TRIGGER test_induced_failure \
             BEFORE INSERT ON pull_request \
             WHEN NEW.remote_pull_request_id = 'fail-trigger-pr' \
             BEGIN \
                 SELECT RAISE(ABORT, 'induced test failure'); \
             END;",
        )
        .expect("failure trigger created");

    let page2_induced = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 1,
        items: vec![
            observation_item(
                "pr-22",
                22,
                "Must roll back",
                PullRequestState::Open,
                &seeded_oid(SECOND_HEAD_SEED),
            ),
            observation_item(
                "rb-p2-valid",
                50,
                "Valid PR in failing page",
                PullRequestState::Open,
                &head,
            ),
            observation_item(
                INDUCED_FAIL_KEY,
                51,
                "Induced trigger failure",
                PullRequestState::Open,
                &head,
            ),
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    };

    match store::ingest_pull_request_page(&mut connection, &page2_induced) {
        Ok(_) => panic!("page ingestion unexpectedly succeeded despite trigger"),
        Err(Error::Store { .. }) => (),
        Err(other) => panic!("wrong error variant on induced failure: {other:?}"),
    }

    let post_induced = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("listing after induced failure");
    assert_eq!(post_induced, pre_existing);
    let draft_after = store::find_review_draft(&mut connection, &initial_draft.id)
        .expect("draft after rollback")
        .expect("draft remains");
    assert_eq!(draft_after, initial_draft);
    let comments_after = store::list_draft_comments(&mut connection, &initial_draft.id)
        .expect("comments after rollback");
    assert_eq!(comments_after, comments_before);
    assert!(!post_induced.iter().any(|pr| pr.remote_pull_request_id == "rb-p2-valid"));
    assert!(!post_induced.iter().any(|pr| pr.remote_pull_request_id == INDUCED_FAIL_KEY));

    let state_after_fail = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("sync state lookup")
        .expect("sync state exists");
    assert_eq!(state_after_fail.revision, 1);
    assert_eq!(state_after_fail.status, PullRequestSyncStatus::Partial);
    assert_eq!(state_after_fail.next_cursor, Some("cursor-fail-test".to_string()));

    connection
        .batch_execute("DROP TRIGGER test_induced_failure;")
        .expect("failure trigger dropped");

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

    match store::ingest_pull_request_page(&mut connection, &page2_invalid) {
        Ok(_) => panic!("page ingestion unexpectedly succeeded with invalid item"),
        Err(Error::Validation { .. }) => (),
        Err(other) => panic!("wrong error variant on invalid item: {other:?}"),
    }

    let post_validation = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("listing after validation failure");
    assert_eq!(post_validation.len(), pre_count);
    assert!(!post_validation.iter().any(|pr| pr.remote_pull_request_id == "rb-p2-valid-2"));
}

#[test]
fn failure_and_reopen_offline_preserving_cached_rows_and_prior_success() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("database opened");
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

    let scope = primary_sync_scope();
    let t0 = BASE_TIMESTAMP;
    store::begin_pull_request_refresh(&mut connection, &scope, t0).expect("refresh begun");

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
    store::ingest_pull_request_page(&mut connection, &page1).expect("page 1 ingested");

    let t2 = t0 + TIME_STEP_SECONDS * 2;
    let failed_state = store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        1,
        1,
        PullRequestSyncFailure::RateLimited { reset_at: None },
        t2,
    )
    .expect("refresh failed");
    assert_eq!(failed_state.status, PullRequestSyncStatus::Failed);
    assert_eq!(failed_state.failure, Some(PullRequestSyncFailure::RateLimited { reset_at: None }));
    assert_eq!(failed_state.last_attempt_at, t2);
    assert_eq!(failed_state.last_page_at, Some(t1));
    assert_eq!(failed_state.last_complete_at, None);
    assert_eq!(failed_state.next_cursor, Some("resume-cursor-after-p1".to_string()));

    drop(connection);

    let mut reopened = open_migrated(&path).expect("database reopened offline");
    let recovered_state = store::find_pull_request_sync_state(&mut reopened, &scope)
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

    let cached_prs = store::list_pull_requests(&mut reopened, &scope.provider_repository_id)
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
    store::upsert_provider_repository(&mut reopened, &second_provider_repo)
        .expect("second provider repo written");

    let second_scope = PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: second_repo_id.clone(),
    };
    let t3 = t0 + TIME_STEP_SECONDS * 3;
    store::begin_pull_request_refresh(&mut reopened, &second_scope, t3)
        .expect("second repo refresh begun");
    store::fail_pull_request_refresh(
        &mut reopened,
        &second_scope,
        1,
        0,
        PullRequestSyncFailure::Offline,
        t3 + TIME_STEP_SECONDS,
    )
    .expect("first-page fail recorded");

    let first_page_fail_state = store::find_pull_request_sync_state(&mut reopened, &second_scope)
        .expect("lookup second repo state")
        .expect("second repo state exists");
    assert_eq!(first_page_fail_state.last_page_at, None);
    assert_eq!(first_page_fail_state.last_complete_at, None);

    let t4 = t0 + TIME_STEP_SECONDS * 5;
    store::begin_pull_request_refresh(&mut reopened, &scope, t4).expect("gen2 begun");
    let t5 = t0 + TIME_STEP_SECONDS * 6;
    let complete_page = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: t5,
    };
    store::ingest_pull_request_page(&mut reopened, &complete_page).expect("gen2 complete ingested");

    let t6 = t0 + TIME_STEP_SECONDS * 7;
    store::begin_pull_request_refresh(&mut reopened, &scope, t6).expect("gen3 begun");
    let t7 = t0 + TIME_STEP_SECONDS * 8;
    let gen3_failed =
        store::fail_pull_request_refresh(&mut reopened, &scope, 3, 0, provider_failure(), t7)
            .expect("gen3 failed");
    assert_eq!(gen3_failed.status, PullRequestSyncStatus::Failed);
    assert_eq!(gen3_failed.last_complete_at, Some(t5));
}

#[test]
fn invalid_persisted_provider_failure_status_returns_validation_error() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    store::upsert_provider_account(&mut connection, &provider_account()).expect("account written");
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("provider repository written");
    let scope = primary_sync_scope();
    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("refresh begun");
    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        started.revision,
        provider_failure(),
        BASE_TIMESTAMP + TIME_STEP_SECONDS,
    )
    .expect("refresh failed");
    let stored = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("sync state lookup")
        .expect("sync state present");
    assert_eq!(stored.failure, Some(provider_failure()));

    diesel::sql_query(
        "UPDATE pull_request_sync_state SET failure_status = ? WHERE provider_repository_id = ?",
    )
    .bind::<diesel::sql_types::Integer, _>(INVALID_PROVIDER_FAILURE_STATUS)
    .bind::<diesel::sql_types::Text, _>(scope.provider_repository_id.as_str())
    .execute(&mut connection)
    .expect("invalid status stored");

    match store::find_pull_request_sync_state(&mut connection, &scope) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error for invalid status: {other:?}"),
    }
}

#[test]
fn two_accounts_same_identifiers_isolation_and_foreign_refusal() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    store::upsert_repository(&mut connection, &repository()).expect("repo written");

    let acc1 = provider_account();
    store::upsert_provider_account(&mut connection, &acc1).expect("acc1 written");
    let mut repo1 = provider_repository();
    repo1.id = seeded_id("11");
    repo1.provider_account_id = acc1.id.clone();
    repo1.remote_repository_id = "shared-slug".to_string();
    store::upsert_provider_repository(&mut connection, &repo1).expect("repo1 written");

    let mut acc2 = provider_account();
    acc2.id = seeded_id("22");
    acc2.remote_account_id = "second-account".to_string();
    store::upsert_provider_account(&mut connection, &acc2).expect("acc2 written");
    let mut repo2 = provider_repository();
    repo2.id = seeded_id("33");
    repo2.provider_account_id = acc2.id.clone();
    repo2.remote_repository_id = "shared-slug".to_string();
    store::upsert_provider_repository(&mut connection, &repo2).expect("repo2 written");

    let scope1 = PullRequestSyncScope {
        provider_account_id: acc1.id.clone(),
        provider_repository_id: repo1.id.clone(),
    };
    let scope2 = PullRequestSyncScope {
        provider_account_id: acc2.id.clone(),
        provider_repository_id: repo2.id.clone(),
    };

    store::begin_pull_request_refresh(&mut connection, &scope1, BASE_TIMESTAMP)
        .expect("acc1 begin");
    store::begin_pull_request_refresh(&mut connection, &scope2, BASE_TIMESTAMP)
        .expect("acc2 begin");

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

    let outcome1 = store::ingest_pull_request_page(&mut connection, &page1).expect("acc1 ingest");
    let outcome2 = store::ingest_pull_request_page(&mut connection, &page2).expect("acc2 ingest");
    assert_eq!(outcome1.inserted, 1);
    assert_eq!(outcome2.inserted, 1);

    let prs1 = store::list_pull_requests(&mut connection, &repo1.id).expect("acc1 prs");
    let prs2 = store::list_pull_requests(&mut connection, &repo2.id).expect("acc2 prs");
    assert_eq!(prs1.len(), 1);
    assert_eq!(prs2.len(), 1);
    assert_ne!(prs1[0].id, prs2[0].id);
    assert_eq!(prs1[0].provider_repository_id, repo1.id);
    assert_eq!(prs2[0].provider_repository_id, repo2.id);

    let foreign_scope = PullRequestSyncScope {
        provider_account_id: acc1.id.clone(),
        provider_repository_id: repo2.id.clone(),
    };

    match store::begin_pull_request_refresh(&mut connection, &foreign_scope, BASE_TIMESTAMP) {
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
    match store::ingest_pull_request_page(&mut connection, &foreign_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign ingest: {other:?}"),
    }

    match store::fail_pull_request_refresh(
        &mut connection,
        &foreign_scope,
        1,
        1,
        PullRequestSyncFailure::Offline,
        BASE_TIMESTAMP,
    ) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign fail: {other:?}"),
    }

    match store::find_pull_request_sync_state(&mut connection, &foreign_scope) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on foreign find: {other:?}"),
    }

    let prs1_after = store::list_pull_requests(&mut connection, &repo1.id).expect("acc1 prs after");
    let prs2_after = store::list_pull_requests(&mut connection, &repo2.id).expect("acc2 prs after");
    assert_eq!(prs1_after.len(), 1);
    assert_eq!(prs2_after.len(), 1);
    assert_eq!(prs1_after[0].id, prs1[0].id);
    assert_eq!(prs2_after[0].id, prs2[0].id);
}

#[test]
fn stale_generation_revision_replay_and_terminal_refusal() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

    let scope = primary_sync_scope();
    store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("begin gen 1");

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page1).expect("page 1 ingested");

    let replay_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    };
    match store::ingest_pull_request_page(&mut connection, &replay_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on replayed page: {other:?}"),
    }

    let completed_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 1,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 3,
    };
    match store::ingest_pull_request_page(&mut connection, &completed_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on completed gen page: {other:?}"),
    }

    match store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        1,
        1,
        PullRequestSyncFailure::Offline,
        BASE_TIMESTAMP,
    ) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on completed gen fail: {other:?}"),
    }

    store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + TIME_STEP_SECONDS * 4,
    )
    .expect("begin gen 2");

    let delayed_gen1_page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 5,
    };
    match store::ingest_pull_request_page(&mut connection, &delayed_gen1_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on delayed gen page: {other:?}"),
    }

    match store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        1,
        0,
        PullRequestSyncFailure::Offline,
        BASE_TIMESTAMP,
    ) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on delayed gen fail: {other:?}"),
    }

    let wrong_rev_page = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 99,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 6,
    };
    match store::ingest_pull_request_page(&mut connection, &wrong_rev_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on wrong revision: {other:?}"),
    }

    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        2,
        0,
        PullRequestSyncFailure::Authentication,
        BASE_TIMESTAMP + TIME_STEP_SECONDS * 7,
    )
    .expect("gen 2 failed");

    let page_on_failed = PullRequestPage {
        scope: scope.clone(),
        generation: 2,
        expected_revision: 0,
        items: vec![],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 8,
    };
    match store::ingest_pull_request_page(&mut connection, &page_on_failed) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation refusal on failed gen page: {other:?}"),
    }

    let gen3_state = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + TIME_STEP_SECONDS * 9,
    )
    .expect("begin gen 3");
    assert_eq!(gen3_state.generation, 3);
    assert_eq!(gen3_state.revision, 0);
    assert_eq!(gen3_state.status, PullRequestSyncStatus::Partial);
}

#[test]
fn bounds_duplicates_empty_terminal_and_finite_failure_codes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);

    let scope = primary_sync_scope();
    store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("refresh begun");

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
    match store::ingest_pull_request_page(&mut connection, &oversized_page) {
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
    match store::ingest_pull_request_page(&mut connection, &duplicate_page) {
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
    match store::ingest_pull_request_page(&mut connection, &zero_number_page) {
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
    match store::ingest_pull_request_page(&mut connection, &overlong_key_page) {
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
    match store::ingest_pull_request_page(&mut connection, &overlong_cursor_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on overlong cursor: {other:?}"),
    }

    match store::begin_pull_request_refresh(&mut connection, &scope, -1) {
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
    match store::ingest_pull_request_page(&mut connection, &negative_time_page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("expected validation error on negative observed_at: {other:?}"),
    }

    match store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        1,
        0,
        PullRequestSyncFailure::Offline,
        -5,
    ) {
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
    let terminal_outcome = store::ingest_pull_request_page(&mut connection, &empty_terminal)
        .expect("empty terminal page ingested");
    assert_eq!(terminal_outcome.inserted, 0);
    assert_eq!(terminal_outcome.updated, 0);
    assert_eq!(terminal_outcome.state.status, PullRequestSyncStatus::Complete);

    let remaining_prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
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
        let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
            .expect("begin finite failure refresh");
        store::fail_pull_request_refresh(
            &mut connection,
            &scope,
            started.generation,
            0,
            failure.clone(),
            BASE_TIMESTAMP,
        )
        .expect("persist finite failure");
        let stored = store::find_pull_request_sync_state(&mut connection, &scope)
            .expect("read finite failure")
            .expect("state remains");
        assert_eq!(stored.failure, Some(failure));
    }
}

#[test]
fn old_populated_schema_migration_preserving_drafts_and_comments() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = SqliteConnection::establish(path.to_str().expect("valid path"))
        .expect("raw connection established");

    connection.batch_execute(MIGRATION_1_UP).expect("initial up migration executed");

    connection
        .batch_execute(
            "CREATE TABLE __diesel_schema_migrations ( \
                 version VARCHAR(50) PRIMARY KEY NOT NULL, \
                 run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP \
             ); \
             INSERT INTO __diesel_schema_migrations (version) VALUES ('00000000000001');",
        )
        .expect("initial migration record inserted");

    let head = seeded_oid(FIRST_HEAD_SEED);
    store::upsert_repository(&mut connection, &repository()).expect("repository written");
    store::upsert_worktree(&mut connection, &worktree()).expect("worktree written");
    insert_provider_account_before_login(&mut connection, &provider_account())
        .expect("account written");
    insert_provider_repository_before_full_path(&mut connection, &provider_repository())
        .expect("provider repository written");
    diesel::sql_query(
        "INSERT INTO pull_request (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, fetched_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind::<diesel::sql_types::Text, _>(seeded_id(PULL_REQUEST_ID_SEED).as_str())
    .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str())
    .bind::<diesel::sql_types::Text, _>("pr-22")
    .bind::<diesel::sql_types::Integer, _>(22)
    .bind::<diesel::sql_types::Text, _>("embedded sql slice")
    .bind::<diesel::sql_types::Text, _>("open")
    .bind::<diesel::sql_types::Text, _>(head.as_str())
    .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
    .execute(&mut connection)
    .expect("old pull request inserted");

    let initial_draft = review_draft(&head, ReviewDraftState::Drafting);
    let initial_comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &head)];
    store::save_review_draft(&mut connection, &initial_draft, &initial_comments)
        .expect("initial draft saved");

    let expected_pre_tables = sorted_expected_tables([MIGRATION_1_UP]);
    assert!(!expected_pre_tables.is_empty());
    let pre_tables = user_table_names(&mut connection);
    assert_eq!(sorted_table_names(&pre_tables), expected_pre_tables);
    assert!(!pre_tables.iter().any(|name| name == PULL_REQUEST_SYNC_STATE_TABLE));
    drop(connection);

    let expected_post_tables = latest_migrated_table_names();
    assert!(expected_post_tables.len() > expected_pre_tables.len());
    let mut upgraded = open_migrated(&path).expect("migrated to latest schema");
    let post_tables = user_table_names(&mut upgraded);
    assert_eq!(sorted_table_names(&post_tables), expected_post_tables);
    upgraded.run_pending_migrations(store::MIGRATIONS).expect("current migrations");
    assert!(post_tables.iter().any(|name| name == PULL_REQUEST_SYNC_STATE_TABLE));

    let repos = store::list_repositories(&mut upgraded).expect("repos listed");
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].id, seeded_id("a1"));

    let worktrees = store::list_worktrees(&mut upgraded, &repos[0].id).expect("worktrees listed");
    assert_eq!(worktrees.len(), 1);
    assert_eq!(worktrees[0].id, seeded_id("b2"));

    let accounts = store::list_provider_accounts(&mut upgraded).expect("accounts listed");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, seeded_id(PROVIDER_ACCOUNT_ID_SEED));

    let prov_repos = store::list_provider_repositories(&mut upgraded, &accounts[0].id)
        .expect("provider repos listed")
        .repositories;
    assert_eq!(prov_repos.len(), 1);
    assert_eq!(prov_repos[0].id, seeded_id(PROVIDER_REPOSITORY_ID_SEED));

    let prs = store::list_pull_requests(&mut upgraded, &prov_repos[0].id).expect("prs listed");
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].id, seeded_id(PULL_REQUEST_ID_SEED));
    assert_eq!(prs[0].base_oid, None);
    assert_eq!(prs[0].author, None);
    assert_eq!(prs[0].labels, None);
    assert_eq!(prs[0].review_decision, None);
    assert_eq!(prs[0].provider_updated_at, None);

    let drafts = store::list_review_drafts_for_pull_request(&mut upgraded, &prs[0].id)
        .expect("drafts listed");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].id, seeded_id(REVIEW_DRAFT_ID_SEED));

    let comments =
        store::list_draft_comments(&mut upgraded, &drafts[0].id).expect("comments listed");
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].comment.id, seeded_id(DRAFT_COMMENT_ID_SEED));

    let sync_state = store::find_pull_request_sync_state(&mut upgraded, &primary_sync_scope())
        .expect("sync state lookup");
    assert_eq!(sync_state, None);

    upgraded.batch_execute(MIGRATION_2_DOWN).expect("migration 2 down executed");

    let dropped_by_migration_2 = created_table_names(MIGRATION_2_UP);
    assert!(!dropped_by_migration_2.is_empty());
    let rolled_back_tables = user_table_names(&mut upgraded);
    assert_eq!(rolled_back_tables.len(), expected_post_tables.len() - dropped_by_migration_2.len());
    assert!(!rolled_back_tables.iter().any(|name| name == PULL_REQUEST_SYNC_STATE_TABLE));

    let prs_after_down =
        store::list_pull_requests(&mut upgraded, &prov_repos[0].id).expect("prs listed after down");
    assert_eq!(prs_after_down.len(), 1);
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

#[test]
fn counter_overflow_rolls_back_rows_and_freshness() {
    use store::sql_schema::pull_request_sync_state::dsl as sync;
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();
    store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("refresh begun");
    diesel::update(sync::pull_request_sync_state.find(&scope.provider_repository_id))
        .set(sync::generation.eq(i64::MAX))
        .execute(&mut connection)
        .expect("seed max generation");
    let before =
        store::find_pull_request_sync_state(&mut connection, &scope).expect("state before");
    assert!(before.is_some());
    assert!(matches!(
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP),
        Err(Error::Validation { .. })
    ));
    assert_eq!(
        store::find_pull_request_sync_state(&mut connection, &scope).expect("state after"),
        before
    );
    diesel::update(sync::pull_request_sync_state.find(&scope.provider_repository_id))
        .set((sync::generation.eq(1_i64), sync::revision.eq(i64::MAX)))
        .execute(&mut connection)
        .expect("seed max revision");
    let before =
        store::find_pull_request_sync_state(&mut connection, &scope).expect("state before page");
    let rows_before = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("rows before");
    assert_eq!(rows_before.len(), 1);
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: i64::MAX,
        items: vec![observation_item(
            "pr-22",
            22,
            "Must roll back",
            PullRequestState::Closed,
            &seeded_oid(SECOND_HEAD_SEED),
        )],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    assert!(matches!(
        store::ingest_pull_request_page(&mut connection, &page),
        Err(Error::Validation { .. })
    ));
    assert_eq!(
        store::list_pull_requests(&mut connection, &scope.provider_repository_id)
            .expect("rows after"),
        rows_before
    );
    assert_eq!(
        store::find_pull_request_sync_state(&mut connection, &scope).expect("state after page"),
        before
    );
}

#[test]
fn migration3_upgrade_populated_schema1_and_2_preserving_ids_and_down_preserves_core_and_fk() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = SqliteConnection::establish(path.to_str().expect("valid path"))
        .expect("raw connection established");

    connection.batch_execute(MIGRATION_1_UP).expect("migration 1 up");
    connection.batch_execute(MIGRATION_2_UP).expect("migration 2 up");

    connection
        .batch_execute(
            "CREATE TABLE __diesel_schema_migrations ( \
                 version VARCHAR(50) PRIMARY KEY NOT NULL, \
                 run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP \
             ); \
             INSERT INTO __diesel_schema_migrations (version) VALUES ('00000000000001'), ('00000000000002');",
        )
        .expect("initial migrations recorded");

    let head = seeded_oid(FIRST_HEAD_SEED);
    store::upsert_repository(&mut connection, &repository()).expect("repository written");
    store::upsert_worktree(&mut connection, &worktree()).expect("worktree written");
    insert_provider_account_before_login(&mut connection, &provider_account())
        .expect("account written");
    insert_provider_repository_before_full_path(&mut connection, &provider_repository())
        .expect("provider repository written");

    diesel::sql_query(
        "INSERT INTO pull_request (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, fetched_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind::<diesel::sql_types::Text, _>(seeded_id(PULL_REQUEST_ID_SEED).as_str())
    .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str())
    .bind::<diesel::sql_types::Text, _>("pr-22")
    .bind::<diesel::sql_types::Integer, _>(22)
    .bind::<diesel::sql_types::Text, _>("embedded sql slice")
    .bind::<diesel::sql_types::Text, _>("open")
    .bind::<diesel::sql_types::Text, _>(head.as_str())
    .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
    .execute(&mut connection)
    .expect("old pull request inserted");

    diesel::sql_query(
        "INSERT INTO pull_request_sync_state (provider_repository_id, generation, revision, status, next_cursor, last_attempt_at, last_page_at, last_complete_at, failure) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str())
    .bind::<diesel::sql_types::BigInt, _>(3_i64)
    .bind::<diesel::sql_types::BigInt, _>(5_i64)
    .bind::<diesel::sql_types::Text, _>("complete")
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
    .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(BASE_TIMESTAMP))
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(BASE_TIMESTAMP))
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(None::<String>)
    .execute(&mut connection)
    .expect("sync state inserted");

    let initial_draft = review_draft(&head, ReviewDraftState::Drafting);
    let initial_comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &head)];
    store::save_review_draft(&mut connection, &initial_draft, &initial_comments)
        .expect("draft and comment saved");

    let expected_pre_tables = sorted_expected_tables([MIGRATION_1_UP, MIGRATION_2_UP]);
    assert!(!expected_pre_tables.is_empty());
    let pre_tables = user_table_names(&mut connection);
    assert_eq!(sorted_table_names(&pre_tables), expected_pre_tables);
    drop(connection);

    let expected_post_tables = historical_migrated_table_names();
    assert!(expected_post_tables.len() >= expected_pre_tables.len());
    let mut upgraded = open_before_durable(directory.path());
    let post_tables = user_table_names(&mut upgraded);
    assert_eq!(sorted_table_names(&post_tables), expected_post_tables);

    #[derive(QueryableByName)]
    struct HistoricalRichPullRequest {
        #[diesel(sql_type = diesel::sql_types::Text)]
        id: String,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
        base_oid: Option<String>,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
        author: Option<String>,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
        labels_json: Option<String>,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
        review_decision: Option<String>,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
        provider_updated_at: Option<i64>,
    }
    let prs = diesel::sql_query(
        "SELECT id, base_oid, author, labels_json, review_decision, provider_updated_at \
         FROM pull_request WHERE provider_repository_id = $1",
    )
    .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str())
    .load::<HistoricalRichPullRequest>(&mut upgraded)
    .expect("prs listed after migration 3");
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].id, seeded_id(PULL_REQUEST_ID_SEED).as_str());
    assert_eq!(prs[0].base_oid, None);
    assert_eq!(prs[0].author, None);
    assert_eq!(prs[0].labels_json, None);
    assert_eq!(prs[0].review_decision, None);
    assert_eq!(prs[0].provider_updated_at, None);

    let drafts =
        store::list_review_drafts_for_pull_request(&mut upgraded, &seeded_id(PULL_REQUEST_ID_SEED))
            .expect("drafts listed");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].id, seeded_id(REVIEW_DRAFT_ID_SEED));

    let comments =
        store::list_draft_comments(&mut upgraded, &drafts[0].id).expect("comments listed");
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].comment.id, seeded_id(DRAFT_COMMENT_ID_SEED));

    #[derive(QueryableByName)]
    struct HistoricalSyncState {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        generation: i64,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        revision: i64,
        #[diesel(sql_type = diesel::sql_types::Text)]
        status: String,
    }
    let sync_state = diesel::sql_query(
        "SELECT generation, revision, status FROM pull_request_sync_state \
         WHERE provider_repository_id = $1",
    )
    .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_REPOSITORY_ID_SEED).as_str())
    .get_result::<HistoricalSyncState>(&mut upgraded)
    .expect("sync state present");
    assert_eq!(sync_state.generation, 3);
    assert_eq!(sync_state.revision, 5);
    assert_eq!(sync_state.status, PullRequestSyncStatus::Complete.as_str());

    revert_through(&mut upgraded, MIGRATION_RICH_PROJECTION_VERSION);

    #[derive(QueryableByName)]
    struct TableInfoRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        name: String,
    }
    let columns = diesel::sql_query("PRAGMA table_info(pull_request)")
        .load::<TableInfoRow>(&mut upgraded)
        .expect("pragma table_info");
    assert_eq!(columns.len(), 8);
    let column_names: Vec<String> = columns.into_iter().map(|c| c.name).collect();
    assert!(!column_names.iter().any(|name| name == "base_oid"));
    assert!(!column_names.iter().any(|name| name == "author"));
    assert!(!column_names.iter().any(|name| name == "labels_json"));
    assert!(!column_names.iter().any(|name| name == "review_decision"));
    assert!(!column_names.iter().any(|name| name == "provider_updated_at"));
    assert!(column_names.iter().any(|name| name == "id"));
    assert!(column_names.iter().any(|name| name == "head_oid"));

    #[derive(QueryableByName)]
    struct CorePrRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        id: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        title: String,
    }
    let core_prs = diesel::sql_query("SELECT id, title FROM pull_request")
        .load::<CorePrRow>(&mut upgraded)
        .expect("core pr query after down");
    assert_eq!(core_prs.len(), 1);
    assert_eq!(core_prs[0].id, seeded_id(PULL_REQUEST_ID_SEED).as_str());
    assert_eq!(core_prs[0].title, "embedded sql slice");

    let drafts_after_down =
        store::list_review_drafts_for_pull_request(&mut upgraded, &seeded_id(PULL_REQUEST_ID_SEED))
            .expect("drafts listed after migration 3 down");
    assert_eq!(drafts_after_down.len(), 1);
    assert_eq!(drafts_after_down[0].id, seeded_id(REVIEW_DRAFT_ID_SEED));

    let comments_after_down = store::list_draft_comments(&mut upgraded, &drafts_after_down[0].id)
        .expect("comments listed after migration 3 down");
    assert_eq!(comments_after_down.len(), 1);
    assert_eq!(comments_after_down[0].comment.id, seeded_id(DRAFT_COMMENT_ID_SEED));
    #[derive(QueryableByName)]
    struct ForeignKeysRow {
        #[diesel(sql_type = diesel::sql_types::Integer)]
        foreign_keys: i32,
    }
    let foreign_keys = diesel::sql_query("PRAGMA foreign_keys")
        .get_result::<ForeignKeysRow>(&mut upgraded)
        .expect("foreign key enforcement queried after migration 3 down");
    assert_eq!(foreign_keys.foreign_keys, 1);

    let delete_result = diesel::sql_query("DELETE FROM pull_request WHERE id = $1")
        .bind::<diesel::sql_types::Text, _>(seeded_id(PULL_REQUEST_ID_SEED).as_str())
        .execute(&mut upgraded);
    let delete_error = delete_result.expect_err("referenced parent must not be deleted");
    assert!(
        matches!(
            &delete_error,
            diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::ForeignKeyViolation
                    | diesel::result::DatabaseErrorKind::Unknown,
                information
            ) if information.message() == SQLITE_FOREIGN_KEY_FAILURE
        ),
        "expected SQLite foreign key refusal, got {delete_error:?}"
    );
    let retained = diesel::sql_query("SELECT id, title FROM pull_request")
        .load::<CorePrRow>(&mut upgraded)
        .expect("retained parent after FK refusal");
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].id, seeded_id(PULL_REQUEST_ID_SEED).as_str());
    assert_eq!(retained[0].title, "embedded sql slice");
    let retained_drafts =
        store::list_review_drafts_for_pull_request(&mut upgraded, &seeded_id(PULL_REQUEST_ID_SEED))
            .expect("retained draft after FK refusal");
    assert_eq!(retained_drafts.len(), 1);
    assert_eq!(retained_drafts[0].id, seeded_id(REVIEW_DRAFT_ID_SEED));
    let retained_comments = store::list_draft_comments(&mut upgraded, &retained_drafts[0].id)
        .expect("retained comment after FK refusal");
    assert_eq!(retained_comments.len(), 1);
    assert_eq!(retained_comments[0].comment.id, seeded_id(DRAFT_COMMENT_ID_SEED));
}

#[test]
fn rich_fields_survive_over_hundred_records_across_bounded_pages_and_reopen() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated store");
    let head = seeded_oid(FIRST_HEAD_SEED);
    let base = seeded_oid("10");
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();
    let initial_population =
        store::list_pull_requests(&mut connection, &scope.provider_repository_id)
            .expect("seeded population")
            .len();
    assert_eq!(initial_population, 1);

    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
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
        store::ingest_pull_request_page(&mut connection, &first_page).expect("ingest first page");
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
        store::ingest_pull_request_page(&mut connection, &second_page).expect("ingest second page");
    assert_eq!(second_outcome.inserted, MULTI_PAGE_TOTAL_ITEMS - MULTI_PAGE_FIRST_SLICE);
    assert_eq!(second_outcome.updated, OVERLAP_ITEMS);
    assert_eq!(second_outcome.state.status, PullRequestSyncStatus::Complete);

    drop(connection);

    let mut reopened = open_migrated(&path).expect("reopen migrated store");
    let listed = store::list_pull_requests(&mut reopened, &scope.provider_repository_id)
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

#[test]
fn rollback_after_existing_rich_metadata_head_draft_comment_edit_preserves_prior_page() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated store");
    let initial_head = seeded_oid(FIRST_HEAD_SEED);
    let initial_base = seeded_oid("10");
    let advanced_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&mut connection, &initial_head);
    let scope = primary_sync_scope();

    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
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
        store::ingest_pull_request_page(&mut connection, &page_one).expect("ingest page one");
    assert_eq!(outcome_one.inserted, 2);

    let prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("list prs");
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
    store::save_review_draft(&mut connection, &initial_draft, &[initial_comment])
        .expect("draft saved");

    let pr_before_failing_page =
        store::find_pull_request(&mut connection, &target_id).expect("find pr").expect("pr exists");
    let draft_before = store::find_review_draft(&mut connection, &initial_draft.id)
        .expect("find draft")
        .expect("draft exists");
    let comments_before =
        store::list_draft_comments(&mut connection, &initial_draft.id).expect("list comments");
    assert_eq!(comments_before.len(), 1);
    assert_eq!(comments_before[0].anchor_state, AnchorState::Fresh);

    let state_before = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find state")
        .expect("state exists");

    connection
        .batch_execute(
            "CREATE TRIGGER abort_on_fail_trigger BEFORE INSERT ON pull_request \
             FOR EACH ROW WHEN NEW.remote_pull_request_id = 'fail-trigger-pr' \
             BEGIN \
                 SELECT RAISE(ABORT, 'induced trigger failure'); \
             END;",
        )
        .expect("create trigger");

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
            observation_item(
                INDUCED_FAIL_KEY,
                999,
                "Trigger fail",
                PullRequestState::Open,
                &initial_head,
            ),
        ],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS * 2,
    };

    let outcome = store::ingest_pull_request_page(&mut connection, &failing_page);
    assert!(
        matches!(outcome, Err(Error::Store { operation: "pull_request_upsert", table, .. }) if table == "pull_request"),
        "page ingestion must fail at the induced SQL insert"
    );

    let pr_after =
        store::find_pull_request(&mut connection, &target_id).expect("find pr").expect("pr exists");
    assert_eq!(pr_after, pr_before_failing_page);
    assert_eq!(pr_after.title, "Target PR v1");
    assert_eq!(pr_after.head_oid, initial_head);
    assert_eq!(pr_after.base_oid, Some(initial_base));
    assert_eq!(pr_after.author.as_deref(), Some("author-v1"));
    assert_eq!(pr_after.labels, Some(vec!["v1-label".to_string()]));
    assert_eq!(pr_after.review_decision, Some(PullRequestReviewDecision::Approved));
    assert_eq!(pr_after.provider_updated_at, Some(100));

    let draft_after = store::find_review_draft(&mut connection, &initial_draft.id)
        .expect("find draft")
        .expect("draft exists");
    assert_eq!(draft_after, draft_before);
    assert_eq!(draft_after.head_oid, initial_head);

    let comments_after =
        store::list_draft_comments(&mut connection, &initial_draft.id).expect("list comments");
    assert_eq!(comments_after.len(), 1);
    assert_eq!(comments_after, comments_before);
    assert_eq!(comments_after[0].anchor_state, AnchorState::Fresh);

    let state_after = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find state")
        .expect("state exists");
    assert_eq!(state_after, state_before);
    assert_eq!(state_after.revision, 1);
    assert_eq!(state_after.next_cursor.as_deref(), Some("cursor-page-2"));
}

#[test]
fn labels_null_empty_populated_and_explicit_none_clearing() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated store");
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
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
    store::ingest_pull_request_page(&mut connection, &page1).expect("ingest page 1");

    let prs =
        store::list_pull_requests(&mut connection, &scope.provider_repository_id).expect("list");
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
    store::ingest_pull_request_page(&mut connection, &page2).expect("ingest page 2");

    let prs2 =
        store::list_pull_requests(&mut connection, &scope.provider_repository_id).expect("list");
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

#[test]
fn rich_fields_validation_bounds_and_stored_json_failures() {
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
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated store");
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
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
    store::ingest_pull_request_page(&mut connection, &page).expect("ingest");

    let valid_prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("valid boundary rows");
    assert_eq!(valid_prs.len(), 2);
    let rich_pr =
        valid_prs.iter().find(|pr| pr.remote_pull_request_id == "pr-corrupt").expect("rich PR");
    assert_eq!(rich_pr.labels, Some(exact_json_labels));
    let corrupt_id = rich_pr.id.clone();

    let corrupt_payloads = [
        "{not valid json",
        "{\"key\": \"not an array\"}",
        "[1, 2, 3]",
        "[\"duplicate\", \"duplicate\"]",
        "[\"bad\\tcontrol\"]",
    ];

    for bad_json in corrupt_payloads {
        let changed = diesel::sql_query(
            "UPDATE pull_request SET labels_json = $1 WHERE remote_pull_request_id = 'pr-corrupt'",
        )
        .bind::<diesel::sql_types::Text, _>(bad_json)
        .execute(&mut connection)
        .expect("corrupt update");
        assert_eq!(changed, 1);

        let err = store::list_pull_requests(&mut connection, &scope.provider_repository_id);
        assert!(
            matches!(err, Err(Error::Validation { .. })),
            "corrupt json '{bad_json}' must return typed Error::Validation"
        );
    }

    let oversized_stored = format!("[\"{}\"]", "y".repeat(MAX_SERIALIZED_LABELS_JSON_BYTES + 10));
    let changed = diesel::sql_query(
        "UPDATE pull_request SET labels_json = $1 WHERE remote_pull_request_id = 'pr-corrupt'",
    )
    .bind::<diesel::sql_types::Text, _>(&oversized_stored)
    .execute(&mut connection)
    .expect("oversized update");
    assert_eq!(changed, 1);
    let err = store::list_pull_requests(&mut connection, &scope.provider_repository_id);
    assert!(
        matches!(err, Err(Error::Validation { .. })),
        "oversized stored json must return typed Error::Validation"
    );

    let changed =
        diesel::sql_query("UPDATE pull_request SET labels_json = '[]', author = $1 WHERE id = $2")
            .bind::<diesel::sql_types::Text, _>("x".repeat(MAX_TEXT_FIELD_BYTES + 1))
            .bind::<diesel::sql_types::Text, _>(corrupt_id.as_str())
            .execute(&mut connection)
            .expect("corrupt author update");
    assert_eq!(changed, 1);
    assert!(matches!(
        store::find_pull_request(&mut connection, &corrupt_id),
        Err(Error::Validation { .. })
    ));
    for invalid_update in [
        "UPDATE pull_request SET review_decision = 'invalid' WHERE remote_pull_request_id = 'pr-corrupt'",
        "UPDATE pull_request SET provider_updated_at = -1 WHERE remote_pull_request_id = 'pr-corrupt'",
    ] {
        assert!(matches!(
            diesel::sql_query(invalid_update).execute(&mut connection),
            Err(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::CheckViolation,
                _
            ))
        ));
    }
}

#[test]
fn provider_timestamp_never_affects_fences_or_local_freshness() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated store");
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started1 = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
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
    store::ingest_pull_request_page(&mut connection, &page1).expect("ingest page 1");

    let prs1 =
        store::list_pull_requests(&mut connection, &scope.provider_repository_id).expect("list");
    assert_eq!(prs1.len(), 2);
    let pr = prs1.iter().find(|p| p.remote_pull_request_id == "pr-time").expect("found");
    assert_eq!(pr.fetched_at, BASE_TIMESTAMP + 10);
    assert_eq!(pr.provider_updated_at, Some(future_provider_time));

    let state1 = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find state")
        .expect("state exists");
    assert_eq!(state1.last_page_at, Some(BASE_TIMESTAMP + 10));
    assert_eq!(state1.last_complete_at, Some(BASE_TIMESTAMP + 10));

    let started2 = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP + 50)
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
    store::ingest_pull_request_page(&mut connection, &page2).expect("ingest page 2");

    let prs2 =
        store::list_pull_requests(&mut connection, &scope.provider_repository_id).expect("list");
    assert_eq!(prs2.len(), 2);
    let pr2 = prs2.iter().find(|p| p.remote_pull_request_id == "pr-time").expect("found");
    assert_eq!(pr2.fetched_at, BASE_TIMESTAMP + 60);
    assert_eq!(pr2.provider_updated_at, Some(backward_provider_time));

    let state2 = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find state")
        .expect("state exists");
    assert_eq!(state2.last_page_at, Some(BASE_TIMESTAMP + 60));
    assert_eq!(state2.last_complete_at, Some(BASE_TIMESTAMP + 60));
    assert_eq!(state2.generation, started2.generation);
    assert_eq!(state2.revision, 1);
}

#[test]
fn clearing_pr_base_leaves_draft_base_and_comments_unchanged() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated store");
    let head = seeded_oid(FIRST_HEAD_SEED);
    let base = seeded_oid("10");
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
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
    store::ingest_pull_request_page(&mut connection, &page1).expect("ingest page 1");

    let prs =
        store::list_pull_requests(&mut connection, &scope.provider_repository_id).expect("list");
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
    store::save_review_draft(&mut connection, &draft, &[comment]).expect("draft saved");

    let started2 = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP + 20)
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
    store::ingest_pull_request_page(&mut connection, &page2).expect("ingest page 2");

    let pr_after =
        store::find_pull_request(&mut connection, &pr_id).expect("find").expect("exists");
    assert_eq!(pr_after.base_oid, None);
    assert_eq!(pr_after.head_oid, head);

    let draft_after = store::find_review_draft(&mut connection, &draft.id)
        .expect("find draft")
        .expect("draft exists");
    assert_eq!(draft_after.base_oid, base);
    assert_eq!(draft_after.head_oid, head);

    let comments_after =
        store::list_draft_comments(&mut connection, &draft.id).expect("list comments");
    assert_eq!(comments_after.len(), 1);
    assert_eq!(comments_after[0].comment.anchor_head_oid, head);
    assert_eq!(comments_after[0].anchor_state, AnchorState::Fresh);
}

#[test]
fn a_failed_refresh_keeps_its_checkpoint_in_the_column() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-checkpoint-1", 1, "PR 1", PullRequestState::Open, &head)],
        next_cursor: Some("checkpoint_token_fail".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page).expect("ingest page");

    let failed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2);
    let failed_state = store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        1,
        PullRequestSyncFailure::Offline,
        failed_at,
    )
    .expect("fail");
    assert_eq!(failed_state.next_cursor.as_deref(), Some("checkpoint_token_fail"));

    let read_back = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find sync state")
        .expect("sync state present");
    assert_eq!(read_back.status, PullRequestSyncStatus::Failed);
    assert_eq!(read_back.failure, Some(PullRequestSyncFailure::Offline));
    assert_eq!(read_back.next_cursor.as_deref(), Some("checkpoint_token_fail"));
    assert_eq!(read_back.generation, started.generation);
    assert_eq!(read_back.revision, 1);
}

#[test]
fn begin_resumes_from_the_checkpoint_after_a_resumable_failure() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-checkpoint-2", 2, "PR 2", PullRequestState::Open, &head)],
        next_cursor: Some("checkpoint_resumable".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page).expect("ingest");

    let failed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2);
    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        1,
        PullRequestSyncFailure::PageCap,
        failed_at,
    )
    .expect("fail");

    let resumed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3);
    let resumed = store::begin_pull_request_refresh(&mut connection, &scope, resumed_at)
        .expect("begin resume");

    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.revision, 0);
    assert_eq!(resumed.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed.failure, None);
    assert_eq!(resumed.next_cursor.as_deref(), Some("checkpoint_resumable"));
    assert_eq!(resumed.last_page_at, Some(BASE_TIMESTAMP + TIME_STEP_SECONDS));

    let stored = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find")
        .expect("exists");
    assert_eq!(stored.next_cursor.as_deref(), Some("checkpoint_resumable"));
}

#[test]
fn begin_resumes_from_the_checkpoint_after_an_interrupted_partial_refresh() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-checkpoint-3", 3, "PR 3", PullRequestState::Open, &head)],
        next_cursor: Some("checkpoint_interrupted_token".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page).expect("ingest");

    let stored_partial = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find")
        .expect("exists");
    assert_eq!(stored_partial.status, PullRequestSyncStatus::Partial);
    assert_eq!(stored_partial.next_cursor.as_deref(), Some("checkpoint_interrupted_token"));

    let resumed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3);
    let resumed = store::begin_pull_request_refresh(&mut connection, &scope, resumed_at)
        .expect("begin resume");

    assert_eq!(resumed.generation, 2);
    assert_eq!(resumed.revision, 0);
    assert_eq!(resumed.status, PullRequestSyncStatus::Partial);
    assert_eq!(resumed.failure, None);
    assert_eq!(resumed.next_cursor.as_deref(), Some("checkpoint_interrupted_token"));
}

#[test]
fn begin_restarts_from_the_first_page_after_a_complete_refresh() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
    let page = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-complete-1", 4, "PR 4", PullRequestState::Open, &head)],
        next_cursor: None,
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page).expect("ingest");

    let completed = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find")
        .expect("exists");
    assert_eq!(completed.status, PullRequestSyncStatus::Complete);
    assert_eq!(completed.next_cursor, None);
    assert!(completed.last_complete_at.is_some());

    let restarted = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
    )
    .expect("begin new refresh");

    assert_eq!(restarted.generation, 2);
    assert_eq!(restarted.revision, 0);
    assert_eq!(restarted.status, PullRequestSyncStatus::Partial);
    assert_eq!(restarted.next_cursor, None);
    assert_eq!(restarted.last_complete_at, completed.last_complete_at);
}

#[test]
fn begin_restarts_from_the_first_page_after_a_non_resumable_failure() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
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
    store::ingest_pull_request_page(&mut connection, &page).expect("ingest");

    let failed_at = BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2);
    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        1,
        PullRequestSyncFailure::InvalidPage,
        failed_at,
    )
    .expect("fail");

    let restarted = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3),
    )
    .expect("begin after non-resumable");

    assert_eq!(restarted.generation, 2);
    assert_eq!(restarted.revision, 0);
    assert_eq!(restarted.status, PullRequestSyncStatus::Partial);
    assert_eq!(restarted.failure, None);
    assert_eq!(restarted.next_cursor, None);
}

const SYNC_STATE_SCHEMA_QUERY: &str =
    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'pull_request_sync_state'";
const FAILURE_CHECK_CLAUSE_PREFIX: &str = "failure IN (";
const CLOSING_PARENTHESIS: char = ')';
const FAILURE_CHECK_CLAUSE_DELIMITER: char = ',';
const FAILURE_CHECK_CLAUSE_QUOTE: char = '\'';
const MIN_FAILURE_VARIANTS_FLOOR: usize = 2;
const MIN_PARTITION_FLOOR: usize = 1;

#[derive(QueryableByName)]
struct SyncStateSchemaRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    sql: String,
}

fn extract_failure_check_labels(schema_sql: &str) -> Vec<String> {
    let start = schema_sql.find(FAILURE_CHECK_CLAUSE_PREFIX).expect("failure IN clause in schema")
        + FAILURE_CHECK_CLAUSE_PREFIX.len();
    let after_prefix = &schema_sql[start..];
    let end =
        after_prefix.find(CLOSING_PARENTHESIS).expect("closing parenthesis for failure IN clause");
    after_prefix[..end]
        .split(FAILURE_CHECK_CLAUSE_DELIMITER)
        .map(|item| item.trim().trim_matches(FAILURE_CHECK_CLAUSE_QUOTE).to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

#[test]
fn every_sync_failure_variant_declares_its_resumability() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let schema_row = diesel::sql_query(SYNC_STATE_SCHEMA_QUERY)
        .get_result::<SyncStateSchemaRow>(&mut connection)
        .expect("sync state schema ddl");
    let extracted_labels = extract_failure_check_labels(&schema_row.sql);
    let extracted_count = extracted_labels.len();
    assert!(extracted_count >= MIN_FAILURE_VARIANTS_FLOOR);

    let all_failure_variants = [
        PullRequestSyncFailure::Offline,
        PullRequestSyncFailure::Authentication,
        PullRequestSyncFailure::RateLimited { reset_at: None },
        provider_failure(),
        PullRequestSyncFailure::InvalidPage,
        PullRequestSyncFailure::PageCap,
    ];
    assert_eq!(all_failure_variants.len(), extracted_count);
    for variant in all_failure_variants {
        assert!(extracted_labels.iter().any(|l| l == variant.as_str()));
    }

    let mut parsed_variants = std::collections::BTreeSet::new();
    let mut resumable = std::collections::BTreeSet::new();
    let mut non_resumable = std::collections::BTreeSet::new();

    for label in &extracted_labels {
        let variant =
            PullRequestSyncFailure::parse(label).expect("valid failure label from schema");
        assert_eq!(variant.as_str(), label.as_str());
        parsed_variants.insert(variant.clone());
        if variant.is_resumable() {
            resumable.insert(variant);
        } else {
            non_resumable.insert(variant);
        }
    }

    let population = parsed_variants.len();
    assert_eq!(population, extracted_count);

    let resumable_count = resumable.len();
    assert!(resumable_count >= MIN_PARTITION_FLOOR);

    let non_resumable_count = non_resumable.len();
    assert!(non_resumable_count >= MIN_PARTITION_FLOOR);

    assert_eq!(resumable_count + non_resumable_count, population);
}

#[test]
fn a_resumed_refresh_still_increments_the_generation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let gen1 = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("begin 1");
    assert_eq!(gen1.generation, 1);

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation_item("pr-gen-1", 10, "PR 10", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_gen_test".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page1).expect("ingest 1");

    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        1,
        1,
        PullRequestSyncFailure::Offline,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
    )
    .expect("fail 1");

    let gen2 = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3),
    )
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
    store::ingest_pull_request_page(&mut connection, &page2).expect("ingest 2");

    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        2,
        1,
        PullRequestSyncFailure::Offline,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 5),
    )
    .expect("fail 2");

    let gen3 = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 6),
    )
    .expect("begin 3");
    assert_eq!(gen3.generation, 3);
    assert_eq!(gen3.next_cursor.as_deref(), Some("cursor_gen_test_2"));
}

#[test]
fn a_resumed_refresh_resets_the_revision_to_zero() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started =
        store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP).expect("begin");
    assert_eq!(started.revision, 0);

    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-rev-1", 20, "PR 20", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_rev_1".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    let outcome1 = store::ingest_pull_request_page(&mut connection, &page1).expect("ingest 1");
    assert_eq!(outcome1.state.revision, 1);

    let page2 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 1,
        items: vec![observation_item("pr-rev-2", 21, "PR 21", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_rev_2".to_string()),
        observed_at: BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
    };
    let outcome2 = store::ingest_pull_request_page(&mut connection, &page2).expect("ingest 2");
    assert_eq!(outcome2.state.revision, 2);

    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        2,
        PullRequestSyncFailure::RateLimited { reset_at: None },
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3),
    )
    .expect("fail");

    let resumed = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 4),
    )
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
    let outcome3 = store::ingest_pull_request_page(&mut connection, &page3).expect("ingest 3");
    assert_eq!(outcome3.state.revision, 1);
}

#[test]
fn a_stale_generation_page_is_still_refused_after_a_resume() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("begin 1");
    let page1 = PullRequestPage {
        scope: scope.clone(),
        generation: started.generation,
        expected_revision: 0,
        items: vec![observation_item("pr-fence-1", 30, "PR 30", PullRequestState::Open, &head)],
        next_cursor: Some("cursor_fence_1".to_string()),
        observed_at: BASE_TIMESTAMP + TIME_STEP_SECONDS,
    };
    store::ingest_pull_request_page(&mut connection, &page1).expect("ingest 1");

    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        1,
        PullRequestSyncFailure::Offline,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
    )
    .expect("fail 1");

    let resumed = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3),
    )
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
    let err = store::ingest_pull_request_page(&mut connection, &stale_page)
        .expect_err("stale generation page must be refused");

    match err {
        Error::Validation { reason } => {
            assert!(reason.contains("generation fence mismatch"));
        }
        other => panic!("expected Validation error, got {other:?}"),
    }

    let current = store::find_pull_request_sync_state(&mut connection, &scope)
        .expect("find")
        .expect("exists");
    assert_eq!(current.generation, 2);
    assert_eq!(current.revision, 0);

    let prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("list prs");
    let expected_prs_count = 2;
    assert_eq!(prs.len(), expected_prs_count);
    assert_eq!(prs[0].remote_pull_request_id, "pr-fence-1");
}

#[test]
fn a_resumed_walk_does_not_remove_pull_requests_ingested_before_the_interruption() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(FIRST_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let scope = primary_sync_scope();

    let started = store::begin_pull_request_refresh(&mut connection, &scope, BASE_TIMESTAMP)
        .expect("begin 1");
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
    store::ingest_pull_request_page(&mut connection, &page1).expect("ingest page 1");

    let initial_prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("list prs before interruption");
    let expected_initial_count = 3;
    assert_eq!(initial_prs.len(), expected_initial_count);
    let mut initial_ids: Vec<String> = initial_prs.iter().map(|pr| pr.id.to_string()).collect();
    initial_ids.sort();

    store::fail_pull_request_refresh(
        &mut connection,
        &scope,
        started.generation,
        1,
        PullRequestSyncFailure::PageCap,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 2),
    )
    .expect("fail with page cap");

    let resumed = store::begin_pull_request_refresh(
        &mut connection,
        &scope,
        BASE_TIMESTAMP + (TIME_STEP_SECONDS * 3),
    )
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
    store::ingest_pull_request_page(&mut connection, &page2).expect("ingest page 2");

    let final_prs = store::list_pull_requests(&mut connection, &scope.provider_repository_id)
        .expect("list prs after complete resume");
    let expected_final_count = 4;
    assert_eq!(final_prs.len(), expected_final_count);

    let final_ids: Vec<String> = final_prs.iter().map(|pr| pr.id.to_string()).collect();
    for id in &initial_ids {
        assert!(final_ids.contains(id));
    }
}

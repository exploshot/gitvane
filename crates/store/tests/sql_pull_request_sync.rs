#[path = "support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

// see NGG-226

use shared_errors::Error;
use shared_types::pull_request_change_size::ChangeSizeStatus;
use store::{
    AnchorState, CommitOid, OutboxState, PullRequestObservation, PullRequestPage, PullRequestState,
    PullRequestSyncFailure, PullRequestSyncScope, PullRequestSyncStatus, SqlStore,
    StoredProviderKind,
};

use crate::sql_support::{
    BASE_TIMESTAMP, DRAFT_COMMENT_ID_SEED, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED,
    PULL_REQUEST_ID_SEED, draft_comment, open_store, provider_account, provider_repository,
    repository, review_draft, scratch, seed_chain, seeded_id, seeded_oid,
};

const FIRST_HEAD_SEED: &str = "aa";
const SECOND_HEAD_SEED: &str = "bb";
const TIME_STEP_SECONDS: i64 = 10;
const FUTURE_RETRY_TIMESTAMP: i64 = i64::MAX;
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

#[tokio::test]
async fn existing_drafting_submitted_and_comment_reconciliation_under_refresh() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first_head = seeded_oid(FIRST_HEAD_SEED);
    let second_head = seeded_oid(SECOND_HEAD_SEED);
    seed_chain(&store, &first_head).await;

    let drafting_draft = review_draft(&first_head, OutboxState::Queued);
    let comments = [draft_comment(DRAFT_COMMENT_ID_SEED, &first_head)];
    store
        .save_review_draft(drafting_draft.clone(), comments.to_vec())
        .await
        .expect("drafting review saved");

    let submitted_id = seeded_id("55");
    let mut submitted_draft = review_draft(&first_head, OutboxState::Queued);
    submitted_draft.id = submitted_id.clone();
    store.save_review_draft(submitted_draft.clone(), vec![]).await.expect("submitted review saved");
    store
        .transition_review_draft_state(
            submitted_id.clone(),
            OutboxState::Queued,
            OutboxState::Sending,
            BASE_TIMESTAMP + 1,
        )
        .await
        .expect("drafting to submitting");
    store
        .transition_review_draft_state(
            submitted_id.clone(),
            OutboxState::Sending,
            OutboxState::Sent,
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
        .seed_provider_repository(second_provider_repo.clone())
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
    store.seed_repository(repository()).await.expect("repo written");

    let acc1 = provider_account();
    store.upsert_provider_account(acc1.clone()).await.expect("acc1 written");
    let mut repo1 = provider_repository();
    repo1.id = seeded_id("11");
    repo1.provider_account_id = acc1.id.clone();
    repo1.remote_repository_id = "shared-slug".to_string();
    store.seed_provider_repository(repo1.clone()).await.expect("repo1 written");

    let mut acc2 = provider_account();
    acc2.id = seeded_id("22");
    acc2.remote_account_id = "second-account".to_string();
    store.upsert_provider_account(acc2.clone()).await.expect("acc2 written");
    let mut repo2 = provider_repository();
    repo2.id = seeded_id("33");
    repo2.provider_account_id = acc2.id.clone();
    repo2.remote_repository_id = "shared-slug".to_string();
    store.seed_provider_repository(repo2.clone()).await.expect("repo2 written");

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

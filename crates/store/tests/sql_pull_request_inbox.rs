use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_inbox::PrInboxStateScope;

use shared_errors::Result;
use shared_types::{PR_INBOX_LIST_LIMIT, PrInboxFilter, PrQuery};
use store::{
    CredentialReference, FIRST_INBOX_SWEEP_GENERATION, ProviderAccountRecord,
    PullRequestInboxBucket, PullRequestInboxListing, PullRequestInboxObservation,
    PullRequestInboxPageOutcome, PullRequestInboxStatus, PullRequestInboxSweep,
    PullRequestInboxSweepFinish, PullRequestInboxSweepOutcome, PullRequestObservation,
    PullRequestState, PullRequestSyncScope, RecordId, SqlStore, StoredProviderKind,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, open_store, provider_account, scratch, seeded_id,
    seeded_oid,
};

const SECOND_ACCOUNT_ID_SEED: &str = "c4";
const SECOND_ACCOUNT_REMOTE_ID: &str = "4712";
const SECOND_ACCOUNT_CREDENTIAL: &str = "keychain:github.com/ngg-second";
const HEAD_SEED: &str = "aa";
const FIRST_REPOSITORY_REMOTE_ID: &str = "repo-1";
const FIRST_REPOSITORY_FULL_PATH: &str = "exploshot/ngg";
const SECOND_ACCOUNT_REPOSITORY_REMOTE_ID: &str = "repo-3";
const SECOND_ACCOUNT_REPOSITORY_FULL_PATH: &str = "octo/elsewhere";
const STEP: i64 = 10;
const LIST_LIMIT: u32 = PR_INBOX_LIST_LIMIT;
const FIRST_SWEEP_POPULATION: usize = 3;
const SHRUNK_SWEEP_POPULATION: usize = 2;
const NEWER_TITLE: &str = "newer title";
const OLDER_TITLE: &str = "older title";
const NEWER_UPDATED_AT: i64 = 2_000;
const OLDER_UPDATED_AT: i64 = 1_000;
const TITLE_NEEDLE: &str = "needle";
const MIN_POLL_SECONDS: u32 = 60;
const EXTENDED_POLL_SECONDS: i64 = 300;

fn second_account() -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: seeded_id(SECOND_ACCOUNT_ID_SEED),
        remote_account_id: SECOND_ACCOUNT_REMOTE_ID.to_string(),
        credential_reference: CredentialReference::parse(SECOND_ACCOUNT_CREDENTIAL)
            .expect("second credential reference"),
        ..provider_account()
    }
}

async fn open_with_accounts(directory: &std::path::Path) -> SqlStore {
    let store = open_store(directory);
    store.upsert_provider_account(provider_account()).await.expect("first account");
    store.upsert_provider_account(second_account()).await.expect("second account");
    store
}

async fn make_first_account_gitlab(store: &SqlStore) {
    store
        .upsert_provider_account(ProviderAccountRecord {
            provider_kind: StoredProviderKind::GitLab,
            ..provider_account()
        })
        .await
        .expect("GitLab account");
}

fn first_account_id() -> RecordId {
    seeded_id(PROVIDER_ACCOUNT_ID_SEED)
}

fn second_account_id() -> RecordId {
    seeded_id(SECOND_ACCOUNT_ID_SEED)
}

fn no_filter() -> PrInboxFilter {
    PrInboxFilter { query: None, include_drafts: false }
}

struct Item<'a> {
    repository_remote_id: &'a str,
    repository_full_path: &'a str,
    key: &'a str,
    number: i32,
    title: &'a str,
    state: PullRequestState,
    updated_at: Option<i64>,
    is_draft: bool,
}

fn open_item<'a>(key: &'a str, number: i32, updated_at: i64) -> Item<'a> {
    Item {
        repository_remote_id: FIRST_REPOSITORY_REMOTE_ID,
        repository_full_path: FIRST_REPOSITORY_FULL_PATH,
        key,
        number,
        title: key,
        state: PullRequestState::Open,
        updated_at: Some(updated_at),
        is_draft: false,
    }
}

fn observe(item: &Item<'_>) -> PullRequestInboxObservation {
    PullRequestInboxObservation {
        repository_remote_id: item.repository_remote_id.to_string(),
        repository_full_path: item.repository_full_path.to_string(),
        is_draft: item.is_draft,
        pull_request: PullRequestObservation {
            remote_pull_request_id: item.key.to_string(),
            number: item.number,
            title: item.title.to_string(),
            state: item.state,
            head_oid: seeded_oid(HEAD_SEED),
            base_oid: None,
            author: None,
            labels: None,
            review_decision: None,
            provider_updated_at: item.updated_at,
            reviewers: None,
            facts: Default::default(),

            display: Default::default(),
        },
    }
}

async fn begin(
    store: &SqlStore,
    account: &RecordId,
    bucket: PullRequestInboxBucket,
    at: i64,
) -> PullRequestInboxSweep {
    store
        .begin_pull_request_inbox_sweep(account.clone(), bucket, PrInboxStateScope::Open, at)
        .await
        .expect("inbox sweep begun")
}

async fn apply(
    store: &SqlStore,
    sweep: &PullRequestInboxSweep,
    observations: &[PullRequestInboxObservation],
    at: i64,
) -> Result<PullRequestInboxPageOutcome> {
    store.apply_pull_request_inbox_page(sweep.clone(), observations.to_vec(), at).await
}

async fn finish(
    store: &SqlStore,
    sweep: &PullRequestInboxSweep,
    outcome: PullRequestInboxSweepOutcome,
    at: i64,
) -> Result<PullRequestInboxSweepFinish> {
    store.finish_pull_request_inbox_sweep(sweep.clone(), outcome, at).await
}

async fn sweep(
    store: &SqlStore,
    account: &RecordId,
    bucket: PullRequestInboxBucket,
    items: &[Item<'_>],
    outcome: PullRequestInboxSweepOutcome,
    at: i64,
) -> usize {
    let begun = begin(store, account, bucket, at).await;
    let observations: Vec<PullRequestInboxObservation> = items.iter().map(observe).collect();
    apply(store, &begun, &observations, at + 1).await.expect("inbox page applied");
    finish(store, &begun, outcome, at + 2).await.expect("inbox sweep finished").evicted
}

async fn list(
    store: &SqlStore,
    accounts: &[RecordId],
    bucket: PullRequestInboxBucket,
    filter: &PrInboxFilter,
    limit: u32,
) -> PullRequestInboxListing {
    store
        .list_pull_request_inbox(
            accounts.to_vec(),
            bucket,
            PrQueryState::Open,
            filter.clone(),
            limit,
        )
        .await
        .expect("inbox listed")
}

fn titles(listing: &PullRequestInboxListing) -> Vec<String> {
    listing.rows.iter().map(|row| row.pull_request.title.clone()).collect()
}

async fn first_repository_has_sync_state(store: &SqlStore, account: &RecordId) -> bool {
    let repository = store
        .find_provider_repository_by_remote_id(
            account.clone(),
            FIRST_REPOSITORY_REMOTE_ID.to_string(),
        )
        .await
        .expect("repository lookup")
        .expect("seeded repository");
    store
        .find_pull_request_sync_state(PullRequestSyncScope {
            provider_account_id: account.clone(),
            provider_repository_id: repository.id,
        })
        .await
        .expect("sync state lookup")
        .is_some()
}

#[tokio::test]
async fn account_poll_claims_persist_and_serialize_across_store_handles() {
    let directory = scratch();
    open_with_accounts(directory.path()).await.close().await.expect("close seeding store");
    let first = store::open_app_sql_store(directory.path()).expect("app store");
    let peer = store::open_peer_sql_store(directory.path()).expect("peer store");
    let first_account = first_account_id();
    let second_account = second_account_id();
    let first_claim = first
        .claim_pull_request_inbox_poll(first_account.clone(), BASE_TIMESTAMP, MIN_POLL_SECONDS)
        .await
        .expect("first claim");
    assert!(first_claim.claimed);
    assert_eq!(first_claim.next_poll_at, BASE_TIMESTAMP + i64::from(MIN_POLL_SECONDS));
    let duplicate = peer
        .claim_pull_request_inbox_poll(first_account.clone(), BASE_TIMESTAMP, MIN_POLL_SECONDS)
        .await
        .expect("duplicate claim");
    assert!(!duplicate.claimed);
    assert_eq!(duplicate.next_poll_at, first_claim.next_poll_at);
    let independent = peer
        .claim_pull_request_inbox_poll(second_account, BASE_TIMESTAMP, MIN_POLL_SECONDS)
        .await
        .expect("second account claim");
    assert!(independent.claimed);
    let extended = first
        .extend_pull_request_inbox_poll(
            first_account.clone(),
            BASE_TIMESTAMP + EXTENDED_POLL_SECONDS,
        )
        .await
        .expect("extended schedule");
    assert_eq!(extended, BASE_TIMESTAMP + EXTENDED_POLL_SECONDS);
    drop(peer);
    first.close().await.expect("close first owner");

    let reopened = store::open_app_sql_store(directory.path()).expect("reopened store");
    let delayed = reopened
        .claim_pull_request_inbox_poll(
            first_account.clone(),
            BASE_TIMESTAMP + i64::from(MIN_POLL_SECONDS),
            MIN_POLL_SECONDS,
        )
        .await
        .expect("delayed claim");
    assert!(!delayed.claimed);
    assert_eq!(delayed.next_poll_at, BASE_TIMESTAMP + EXTENDED_POLL_SECONDS);
    let due = reopened
        .claim_pull_request_inbox_poll(
            first_account,
            BASE_TIMESTAMP + EXTENDED_POLL_SECONDS,
            MIN_POLL_SECONDS,
        )
        .await
        .expect("due claim");
    assert!(due.claimed);
}

#[tokio::test]
async fn pending_gitlab_conflict_stays_unknown_and_queued_until_settled() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let account = first_account_id();
    make_first_account_gitlab(&store).await;

    let mut item = observe(&open_item("pending-conflict", 1, NEWER_UPDATED_AT));
    item.pull_request.facts.presence.has_conflict = true;
    item.pull_request.facts.presence.additions = true;
    item.pull_request.facts.presence.deletions = true;
    item.pull_request.facts.additions = Some(2);
    item.pull_request.facts.deletions = Some(1);
    item.pull_request.facts.change_size_head_oid = Some(item.pull_request.head_oid.clone());
    item.pull_request.facts.change_size_status =
        Some(shared_types::pull_request_change_size::ChangeSizeStatus::Counted);
    let mut cached = item.clone();
    cached.pull_request.facts.has_conflict = Some(false);
    let seeded =
        begin(&store, &account, PullRequestInboxBucket::Authored, BASE_TIMESTAMP - STEP).await;
    apply(&store, &seeded, &[cached], BASE_TIMESTAMP - STEP).await.expect("cached stored");
    finish(&store, &seeded, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP - STEP)
        .await
        .expect("cached inbox sweep finished");
    let first = begin(&store, &account, PullRequestInboxBucket::Authored, BASE_TIMESTAMP).await;
    apply(&store, &first, std::slice::from_ref(&item), BASE_TIMESTAMP)
        .await
        .expect("pending conflict stored");
    finish(&store, &first, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP)
        .await
        .expect("first inbox sweep finished");

    let pending = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    let population = pending.rows.len();
    assert_eq!(population, 1);
    assert_eq!(pending.rows[0].pull_request.facts.has_conflict, None);
    let targets = store.list_pull_request_cache_targets(None).await.expect("pending targets");
    let target_population = targets.targets.len();
    assert!(target_population >= 1);
    assert!(targets.targets.iter().any(|target| target.needs_fact_refresh));
    let false_matches = store
        .list_pull_requests_matching_filter(PrQuery::HasConflict(false))
        .await
        .expect("clean merge requests");
    assert!(false_matches.pull_requests.is_empty());

    item.pull_request.facts.has_conflict = Some(true);
    let second =
        begin(&store, &account, PullRequestInboxBucket::Authored, BASE_TIMESTAMP + STEP).await;
    apply(&store, &second, &[item], BASE_TIMESTAMP + STEP).await.expect("settled stored");
    finish(&store, &second, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP + STEP)
        .await
        .expect("second inbox sweep finished");

    let settled = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    assert_eq!(settled.rows.len(), population);
    assert_eq!(settled.rows[0].pull_request.facts.has_conflict, Some(true));
    let matches = store
        .list_pull_requests_matching_filter(PrQuery::HasConflict(true))
        .await
        .expect("conflicting merge requests");
    assert_eq!(matches.pull_requests.len(), 1);
    let settled_targets = store.list_pull_request_cache_targets(None).await.expect("settled");
    assert_eq!(settled_targets.targets.len(), target_population);
    assert!(settled_targets.targets.iter().all(|target| !target.needs_fact_refresh));
}

#[tokio::test]
async fn a_complete_sweep_evicts_absent_entries_while_a_truncated_sweep_keeps_them() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let account = first_account_id();
    let all = [open_item("pr-1", 1, 100), open_item("pr-2", 2, 200), open_item("pr-3", 3, 300)];
    let shrunk = [open_item("pr-1", 1, 100), open_item("pr-2", 2, 200)];

    let first = sweep(
        &store,
        &account,
        PullRequestInboxBucket::Authored,
        &all,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    )
    .await;
    assert_eq!(first, 0);
    let listed = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    assert_eq!(listed.rows.len(), FIRST_SWEEP_POPULATION);
    assert_eq!(listed.authored_count, 3);
    assert_eq!(listed.review_requested_count, 0);
    assert!(!listed.truncated);

    let truncated = sweep(
        &store,
        &account,
        PullRequestInboxBucket::Authored,
        &shrunk,
        PullRequestInboxSweepOutcome::Truncated,
        BASE_TIMESTAMP + STEP,
    )
    .await;
    assert_eq!(truncated, 0);
    let after_truncated = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    assert_eq!(after_truncated.rows.len(), FIRST_SWEEP_POPULATION);
    assert_eq!(after_truncated.states.len(), 1);
    assert_eq!(after_truncated.states[0].status, PullRequestInboxStatus::Truncated);
    assert_eq!(after_truncated.states[0].last_complete_at, Some(BASE_TIMESTAMP + 2));

    let complete = sweep(
        &store,
        &account,
        PullRequestInboxBucket::Authored,
        &shrunk,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + 2 * STEP,
    )
    .await;
    assert_eq!(complete, 1);
    let after_complete = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    assert_eq!(after_complete.rows.len(), SHRUNK_SWEEP_POPULATION);
    assert_eq!(titles(&after_complete), vec!["pr-2".to_string(), "pr-1".to_string()]);
    assert_eq!(after_complete.states.len(), 1);
    assert_eq!(after_complete.states[0].status, PullRequestInboxStatus::Complete);
    assert_eq!(after_complete.states[0].sweep_generation, FIRST_INBOX_SWEEP_GENERATION + 2);
    assert!(!first_repository_has_sync_state(&store, &account).await);
}

#[tokio::test]
async fn a_superseded_or_finished_sweep_is_fenced_and_closed_pull_requests_are_excluded() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let account = first_account_id();

    let stale =
        begin(&store, &account, PullRequestInboxBucket::ReviewRequested, BASE_TIMESTAMP).await;
    assert_eq!(stale.generation, FIRST_INBOX_SWEEP_GENERATION);
    let current =
        begin(&store, &account, PullRequestInboxBucket::ReviewRequested, BASE_TIMESTAMP + STEP)
            .await;
    assert_eq!(current.generation, FIRST_INBOX_SWEEP_GENERATION + 1);

    let open = open_item("pr-open", 1, 100);
    let closed = Item { state: PullRequestState::Closed, ..open_item("pr-closed", 2, 200) };
    let page = vec![observe(&open), observe(&closed)];
    assert_eq!(page.len(), 2);

    assert!(apply(&store, &stale, &page, BASE_TIMESTAMP).await.is_err());
    assert!(
        finish(&store, &stale, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP)
            .await
            .is_err()
    );

    let applied =
        apply(&store, &current, &page, BASE_TIMESTAMP).await.expect("current page applied");
    assert_eq!(applied.applied, 2);
    assert_eq!(applied.skipped_stale, 0);
    assert_eq!(applied.skipped_path_conflict, 0);
    finish(&store, &current, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP + STEP)
        .await
        .expect("current sweep finished");
    assert!(apply(&store, &current, &page, BASE_TIMESTAMP).await.is_err());

    let listed =
        list(&store, &[account], PullRequestInboxBucket::ReviewRequested, &no_filter(), LIST_LIMIT)
            .await;
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(titles(&listed), vec!["pr-open".to_string()]);
    assert_eq!(listed.review_requested_count, 1);
    assert_eq!(listed.authored_count, 0);
}

#[tokio::test]
async fn an_account_set_scopes_rows_counts_drafts_and_the_query() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let first = first_account_id();
    let second = second_account_id();

    let first_authored = [
        Item { title: "needle one", ..open_item("pr-1", 1, 100) },
        Item { is_draft: true, title: "draft needle", ..open_item("pr-2", 2, 200) },
        Item { title: "plain", ..open_item("pr-3", 3, 300) },
    ];
    let first_review = [open_item("pr-9", 9, 400)];
    let second_authored = [Item {
        repository_remote_id: SECOND_ACCOUNT_REPOSITORY_REMOTE_ID,
        repository_full_path: SECOND_ACCOUNT_REPOSITORY_FULL_PATH,
        title: "second needle",
        ..open_item("pr-1", 1, 500)
    }];
    for (account, bucket, items) in [
        (&first, PullRequestInboxBucket::Authored, &first_authored[..]),
        (&first, PullRequestInboxBucket::ReviewRequested, &first_review[..]),
        (&second, PullRequestInboxBucket::Authored, &second_authored[..]),
    ] {
        sweep(
            &store,
            account,
            bucket,
            items,
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP,
        )
        .await;
    }

    let both = [first.clone(), second.clone(), first.clone()];
    let combined =
        list(&store, &both, PullRequestInboxBucket::Authored, &no_filter(), LIST_LIMIT).await;
    assert_eq!(combined.rows.len(), 3);
    assert_eq!(combined.authored_count, 3);
    assert_eq!(combined.review_requested_count, 1);
    assert_eq!(combined.states.len(), 3);
    assert_eq!(combined.rows.iter().filter(|row| row.provider_account_id == second).count(), 1);
    assert!(combined.rows.iter().all(|row| !row.is_draft));

    let with_drafts = PrInboxFilter { query: None, include_drafts: true };
    let drafted =
        list(&store, &both, PullRequestInboxBucket::Authored, &with_drafts, LIST_LIMIT).await;
    assert_eq!(drafted.rows.len(), 4);
    assert_eq!(drafted.authored_count, 4);
    assert_eq!(drafted.rows.iter().filter(|row| row.is_draft).count(), 1);

    let only_first = list(
        &store,
        std::slice::from_ref(&first),
        PullRequestInboxBucket::Authored,
        &with_drafts,
        LIST_LIMIT,
    )
    .await;
    assert_eq!(only_first.rows.len(), 3);
    assert!(only_first.rows.iter().all(|row| row.provider_account_id == first));

    let needle = PrInboxFilter {
        query: Some(PrQuery::TitleContains(TITLE_NEEDLE.to_string())),
        include_drafts: false,
    };
    let queried = list(&store, &both, PullRequestInboxBucket::Authored, &needle, LIST_LIMIT).await;
    assert_eq!(queried.rows.len(), 2);
    assert_eq!(titles(&queried), vec!["second needle".to_string(), "needle one".to_string()]);
    assert_eq!(queried.authored_count, 2);
    assert_eq!(queried.review_requested_count, 0);

    let empty = list(&store, &[], PullRequestInboxBucket::Authored, &no_filter(), LIST_LIMIT).await;
    assert!(empty.rows.is_empty());
    assert!(empty.states.is_empty());
    assert!(
        store
            .list_pull_request_inbox(
                both.to_vec(),
                PullRequestInboxBucket::Authored,
                PrQueryState::Open,
                no_filter(),
                0,
            )
            .await
            .is_err()
    );
    assert!(
        store
            .list_pull_request_inbox(
                both.to_vec(),
                PullRequestInboxBucket::Authored,
                PrQueryState::Open,
                no_filter(),
                PR_INBOX_LIST_LIMIT + 1,
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_older_provider_update_never_overwrites_a_newer_row() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let account = first_account_id();
    let newer = Item { title: NEWER_TITLE, ..open_item("pr-1", 1, NEWER_UPDATED_AT) };
    sweep(
        &store,
        &account,
        PullRequestInboxBucket::Authored,
        &[newer],
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    )
    .await;
    let listed = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    assert_eq!(listed.rows.len(), 1);
    let pull_request_id = listed.rows[0].pull_request.id.clone();

    let begun =
        begin(&store, &account, PullRequestInboxBucket::Authored, BASE_TIMESTAMP + STEP).await;
    let older = Item { title: OLDER_TITLE, ..open_item("pr-1", 1, OLDER_UPDATED_AT) };
    let unknown_time = Item { title: OLDER_TITLE, updated_at: None, ..open_item("pr-1", 1, 0) };
    let stale_outcome = apply(&store, &begun, &[observe(&older)], BASE_TIMESTAMP + STEP)
        .await
        .expect("stale page applied");
    assert_eq!(stale_outcome.applied, 0);
    assert_eq!(stale_outcome.skipped_stale, 1);
    let undated_outcome = apply(&store, &begun, &[observe(&unknown_time)], BASE_TIMESTAMP + STEP)
        .await
        .expect("undated page applied");
    assert_eq!(undated_outcome.skipped_stale, 1);

    let kept = store
        .find_pull_request(pull_request_id.clone())
        .await
        .expect("pull request lookup")
        .expect("pull request present");
    assert_eq!(kept.title, NEWER_TITLE);
    assert_eq!(kept.provider_updated_at, Some(NEWER_UPDATED_AT));

    let same_time = Item { title: OLDER_TITLE, ..open_item("pr-1", 1, NEWER_UPDATED_AT) };
    let equal_outcome = apply(&store, &begun, &[observe(&same_time)], BASE_TIMESTAMP + STEP)
        .await
        .expect("equal-time page applied");
    assert_eq!(equal_outcome.applied, 1);
    let finished =
        finish(&store, &begun, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP + 2 * STEP)
            .await
            .expect("second sweep finished");
    assert_eq!(finished.evicted, 0);

    let refreshed = list(
        &store,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    )
    .await;
    assert_eq!(refreshed.rows.len(), 1);
    assert_eq!(titles(&refreshed), vec![OLDER_TITLE.to_string()]);
    assert_eq!(refreshed.rows[0].pull_request.id, pull_request_id);
    assert!(!first_repository_has_sync_state(&store, &account).await);
}

#[tokio::test]
async fn first_pull_requests_of_a_repository_registered_in_the_same_page_are_readable() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let account = first_account_id();
    let items = [open_item("pr-first", 1, 100), open_item("pr-second", 2, 200)];
    sweep(
        &store,
        &account,
        PullRequestInboxBucket::Authored,
        &items,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    )
    .await;

    let repository = store
        .find_provider_repository_by_remote_id(
            account.clone(),
            FIRST_REPOSITORY_REMOTE_ID.to_string(),
        )
        .await
        .expect("repository lookup")
        .expect("repository registered by the page");
    let cached = store
        .read_pull_request_cache(
            PullRequestSyncScope {
                provider_account_id: account,
                provider_repository_id: repository.id,
            },
            None,
        )
        .await
        .expect("cache revision readable after the first page");
    let mut cached_titles: Vec<&str> =
        cached.items.iter().map(|item| item.title.as_str()).collect();
    cached_titles.sort_unstable();
    assert_eq!(cached_titles.len(), items.len());
    assert_eq!(cached_titles, vec!["pr-first", "pr-second"]);
}

#[tokio::test]
async fn inbox_pages_keep_the_cap_and_reach_every_row_in_each_bucket() {
    let directory = scratch();
    let store = open_with_accounts(directory.path()).await;
    let account = first_account_id();
    let population = usize::try_from(PR_INBOX_LIST_LIMIT).expect("page size") + 1;
    let keys = (1..=population).map(|number| format!("pr-{number}")).collect::<Vec<_>>();
    let observations = keys
        .iter()
        .enumerate()
        .map(|(index, key)| {
            observe(&open_item(
                key,
                i32::try_from(index + 1).expect("number"),
                i64::try_from(index + 1).expect("updated"),
            ))
        })
        .collect::<Vec<_>>();
    assert!(observations.len() > usize::try_from(PR_INBOX_LIST_LIMIT).expect("page cap"));
    let buckets = [PullRequestInboxBucket::Authored, PullRequestInboxBucket::ReviewRequested];
    for bucket in buckets {
        let begun = begin(&store, &account, bucket, BASE_TIMESTAMP).await;
        for chunk in observations.chunks(store::MAX_PULL_REQUEST_PAGE_SIZE) {
            let applied =
                apply(&store, &begun, chunk, BASE_TIMESTAMP + 1).await.expect("page applied");
            assert_eq!(applied.applied, chunk.len());
        }
        finish(&store, &begun, PullRequestInboxSweepOutcome::Complete, BASE_TIMESTAMP + 2)
            .await
            .expect("complete");
    }
    for bucket in buckets {
        let first = store
            .list_pull_request_inbox_page(
                vec![account.clone()],
                bucket,
                PrQueryState::Open,
                no_filter(),
                PR_INBOX_LIST_LIMIT,
                0,
            )
            .await
            .expect("first page");
        assert_eq!(first.rows.len(), usize::try_from(PR_INBOX_LIST_LIMIT).expect("page cap"));
        assert!(first.truncated);
        assert_eq!(first.authored_count, observations.len());
        assert_eq!(first.review_requested_count, observations.len());
        let second = store
            .list_pull_request_inbox_page(
                vec![account.clone()],
                bucket,
                PrQueryState::Open,
                no_filter(),
                PR_INBOX_LIST_LIMIT,
                first.rows.len(),
            )
            .await
            .expect("second page");
        assert_eq!(second.rows.len(), observations.len() - first.rows.len());
        assert!(!second.truncated);
        assert_eq!(second.all_count, first.all_count);
        let numbers = first
            .rows
            .iter()
            .chain(&second.rows)
            .map(|row| row.pull_request.number)
            .collect::<Vec<_>>();
        assert_eq!(
            numbers,
            (1..=i32::try_from(observations.len()).expect("population")).rev().collect::<Vec<_>>()
        );
        assert!(
            store
                .list_pull_request_inbox_page(
                    vec![account.clone()],
                    bucket,
                    PrQueryState::Open,
                    no_filter(),
                    PR_INBOX_LIST_LIMIT + 1,
                    population
                )
                .await
                .is_err()
        );
    }
}

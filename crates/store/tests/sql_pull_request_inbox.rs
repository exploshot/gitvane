// see NGG-329

use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use shared_types::{PR_INBOX_LIST_LIMIT, PrInboxFilter, PrQuery};
use store::{
    CredentialReference, FIRST_INBOX_SWEEP_GENERATION, ProviderAccountRecord,
    PullRequestInboxBucket, PullRequestInboxListing, PullRequestInboxObservation,
    PullRequestInboxStatus, PullRequestInboxSweep, PullRequestInboxSweepOutcome,
    PullRequestObservation, PullRequestState, PullRequestSyncFailure, PullRequestSyncScope,
    RecordId, StoredProviderKind,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, open_in, provider_account, scratch, seeded_id,
    seeded_oid,
};

const SECOND_ACCOUNT_ID_SEED: &str = "c4";
const SECOND_ACCOUNT_REMOTE_ID: &str = "4712";
const SECOND_ACCOUNT_CREDENTIAL: &str = "keychain:github.com/ngg-second";
const GITLAB_ACCOUNT_ID_SEED: &str = "c5";
const OTHER_HOST_ACCOUNT_ID_SEED: &str = "c6";
const GITLAB_HOST: &str = "gitlab.com";
const OTHER_GITHUB_HOST: &str = "github.example.com";
const HEAD_SEED: &str = "aa";
const FIRST_REPOSITORY_REMOTE_ID: &str = "repo-1";
const FIRST_REPOSITORY_FULL_PATH: &str = "exploshot/ngg";
const MIXED_FIRST_REPOSITORY_FULL_PATH: &str = "ExploShot/NGG";
const SECOND_REPOSITORY_REMOTE_ID: &str = "repo-2";
const SECOND_REPOSITORY_FULL_PATH: &str = "exploshot/second";
const SECOND_ACCOUNT_REPOSITORY_REMOTE_ID: &str = "repo-3";
const SECOND_ACCOUNT_REPOSITORY_FULL_PATH: &str = "octo/elsewhere";
const RECREATED_REPOSITORY_REMOTE_ID: &str = "repo-9";
const REASSIGNED_REPOSITORY_REMOTE_ID: &str = "43";
const STEP: i64 = 10;
const LIST_LIMIT: u32 = PR_INBOX_LIST_LIMIT;
const NARROW_LIMIT: u32 = 2;
const FIRST_SWEEP_POPULATION: usize = 3;
const SHRUNK_SWEEP_POPULATION: usize = 2;
const NEWER_TITLE: &str = "newer title";
const OLDER_TITLE: &str = "older title";
const NEWER_UPDATED_AT: i64 = 2_000;
const OLDER_UPDATED_AT: i64 = 1_000;
const TITLE_NEEDLE: &str = "needle";
const MIN_POLL_SECONDS: u32 = 60;
const EXTENDED_POLL_SECONDS: i64 = 300;
const SQLITE_MAX_BIND_VARIABLES: usize = 32_766;
const BULK_STALE_ROWS: usize = SQLITE_MAX_BIND_VARIABLES + 1;
const BULK_PR_ID_PREFIX: &str = "bulk-pr-";

fn second_account() -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: seeded_id(SECOND_ACCOUNT_ID_SEED),
        remote_account_id: SECOND_ACCOUNT_REMOTE_ID.to_string(),
        credential_reference: CredentialReference::parse(SECOND_ACCOUNT_CREDENTIAL)
            .expect("second credential reference"),
        ..provider_account()
    }
}

fn open_with_accounts(directory: &std::path::Path) -> SqliteConnection {
    let mut connection = open_in(directory);
    store::upsert_provider_account(&mut connection, &provider_account()).expect("first account");
    store::upsert_provider_account(&mut connection, &second_account()).expect("second account");
    connection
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

fn sweep(
    connection: &mut SqliteConnection,
    account: &RecordId,
    bucket: PullRequestInboxBucket,
    items: &[Item<'_>],
    outcome: PullRequestInboxSweepOutcome,
    at: i64,
) -> usize {
    let begun = store::begin_pull_request_inbox_sweep(connection, account, bucket, at)
        .expect("inbox sweep begun");
    let observations: Vec<PullRequestInboxObservation> = items.iter().map(observe).collect();
    store::apply_pull_request_inbox_page(connection, &begun, &observations, at + 1)
        .expect("inbox page applied");
    store::finish_pull_request_inbox_sweep(connection, &begun, outcome, at + 2)
        .expect("inbox sweep finished")
        .evicted
}

fn list(
    connection: &mut SqliteConnection,
    accounts: &[RecordId],
    bucket: PullRequestInboxBucket,
    filter: &PrInboxFilter,
    limit: u32,
) -> PullRequestInboxListing {
    store::list_pull_request_inbox(
        connection,
        accounts,
        bucket,
        filter,
        limit,
        &store::StackBranchIndex::new(),
    )
    .expect("inbox listed")
}

fn titles(listing: &PullRequestInboxListing) -> Vec<String> {
    listing.rows.iter().map(|row| row.pull_request.title.clone()).collect()
}

fn sync_state_rows(connection: &mut SqliteConnection) -> i64 {
    use store::sql_schema::pull_request_sync_state::dsl as sync;

    sync::pull_request_sync_state.count().get_result(connection).expect("sync state count")
}

#[test]
fn superseded_project_leaves_inbox_without_deleting_pull_request_history() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account_id = first_account_id();
    let item = open_item("pr-42", 42, NEWER_UPDATED_AT);
    sweep(
        &mut connection,
        &account_id,
        PullRequestInboxBucket::Authored,
        &[item],
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );
    let before = list(
        &mut connection,
        std::slice::from_ref(&account_id),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert!(!before.rows.is_empty(), "the old project must appear before supersession");
    let cached = store::find_provider_repository_by_remote_id(
        &mut connection,
        &account_id,
        FIRST_REPOSITORY_REMOTE_ID,
    )
    .expect("old project lookup")
    .expect("old project row");

    store::supersede_provider_repository_path(
        &mut connection,
        &cached,
        REASSIGNED_REPOSITORY_REMOTE_ID,
        FIRST_REPOSITORY_FULL_PATH,
    )
    .expect("replacement project registered");
    let after = list(
        &mut connection,
        std::slice::from_ref(&account_id),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert!(after.rows.is_empty(), "retained PRs must not claim the replacement path");
    let history = store::list_pull_requests(&mut connection, &cached.id)
        .expect("retained old project history");
    assert!(!history.is_empty(), "the old project history must remain readable");
}

#[tokio::test]
async fn account_poll_claims_persist_and_serialize_across_store_handles() {
    let directory = scratch();
    drop(open_with_accounts(directory.path()));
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

#[test]
fn gitlab_inbox_size_gap_remains_a_fact_refresh_target() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(&account))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");

    let mut item = observe(&open_item("size-gap", 1, NEWER_UPDATED_AT));
    item.pull_request.facts.ci_status = Some("failure".to_string());
    item.pull_request.facts.presence.ci_status = true;
    let first = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("first inbox sweep");
    store::apply_pull_request_inbox_page(
        &mut connection,
        &first,
        std::slice::from_ref(&item),
        BASE_TIMESTAMP,
    )
    .expect("inbox observation stored");
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &first,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    )
    .expect("first inbox sweep finished");

    let targets =
        store::list_pull_request_cache_targets(&mut connection, None).expect("cache targets");
    let population = targets.targets.len();
    assert!(population >= 1);
    let target = targets
        .targets
        .iter()
        .find(|target| target.provider_account_id == account)
        .expect("GitLab target");
    assert!(target.needs_fact_refresh);
    let scope = PullRequestSyncScope {
        provider_account_id: account.clone(),
        provider_repository_id: target.provider_repository_id.clone(),
    };
    let snapshot =
        store::read_pull_request_cache(&mut connection, &scope, None).expect("cache snapshot");
    assert_eq!(snapshot.items.len(), 1);
    assert!(snapshot.needs_fact_refresh);
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let refreshed_fact_rows: i64 = pr_dsl::pull_request
        .filter(pr_dsl::provider_repository_id.eq(&scope.provider_repository_id))
        .filter(pr_dsl::facts_refreshed_at.is_not_null())
        .count()
        .get_result(&mut connection)
        .expect("fact refresh marker");
    assert_eq!(refreshed_fact_rows, 1);
    assert_eq!(snapshot.items[0].facts.ci_status.as_deref(), Some("failure"));
    assert_eq!(snapshot.items[0].facts.additions, None);
    assert_eq!(snapshot.items[0].facts.deletions, None);

    item.pull_request.facts.additions = Some(2);
    item.pull_request.facts.deletions = Some(1);
    item.pull_request.facts.change_size_head_oid = Some(item.pull_request.head_oid.clone());
    item.pull_request.facts.change_size_status =
        Some(shared_types::pull_request_change_size::ChangeSizeStatus::Counted);
    item.pull_request.facts.presence.additions = true;
    item.pull_request.facts.presence.deletions = true;
    let second = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second inbox sweep");
    store::apply_pull_request_inbox_page(&mut connection, &second, &[item], BASE_TIMESTAMP + STEP)
        .expect("complete size stored");
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &second,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second inbox sweep finished");

    let complete = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("complete cache targets");
    let refreshed = complete
        .targets
        .iter()
        .find(|target| target.provider_repository_id == scope.provider_repository_id)
        .expect("refreshed target");
    assert!(refreshed.needs_fact_refresh);
}

#[test]
fn pending_gitlab_conflict_stays_unknown_and_queued_until_settled() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(&account))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");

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
    let seeded = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP - STEP,
    )
    .expect("cached inbox sweep");
    store::apply_pull_request_inbox_page(
        &mut connection,
        &seeded,
        &[cached],
        BASE_TIMESTAMP - STEP,
    )
    .expect("cached conflict stored");
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &seeded,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP - STEP,
    )
    .expect("cached inbox sweep finished");
    let first = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("first inbox sweep");
    store::apply_pull_request_inbox_page(
        &mut connection,
        &first,
        std::slice::from_ref(&item),
        BASE_TIMESTAMP,
    )
    .expect("pending conflict stored");
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &first,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    )
    .expect("first inbox sweep finished");

    use store::sql_schema::pull_request::dsl as pr_dsl;
    let rows: Vec<(Option<bool>, Option<i64>)> = pr_dsl::pull_request
        .select((pr_dsl::has_conflict, pr_dsl::facts_refreshed_at))
        .load(&mut connection)
        .expect("pending conflict rows");
    let population = rows.len();
    assert_eq!(population, 1);
    assert_eq!(rows[0], (None, None));
    let targets = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("pending refresh targets");
    let target_population = targets.targets.len();
    assert!(target_population >= 1);
    assert!(targets.targets.iter().any(|target| target.needs_fact_refresh));
    let false_matches = store::list_pull_requests_matching_filter(
        &mut connection,
        &PrQuery::HasConflict(false),
        &store::StackBranchIndex::new(),
    )
    .expect("clean merge requests");
    assert!(false_matches.pull_requests.is_empty());

    item.pull_request.facts.has_conflict = Some(true);
    let second = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second inbox sweep");
    store::apply_pull_request_inbox_page(&mut connection, &second, &[item], BASE_TIMESTAMP + STEP)
        .expect("settled conflict stored");
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &second,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second inbox sweep finished");

    let settled_rows: Vec<(Option<bool>, Option<i64>)> = pr_dsl::pull_request
        .select((pr_dsl::has_conflict, pr_dsl::facts_refreshed_at))
        .load(&mut connection)
        .expect("settled conflict rows");
    assert_eq!(settled_rows.len(), population);
    assert_eq!(settled_rows[0], (Some(true), Some(BASE_TIMESTAMP + STEP)));
    let matches = store::list_pull_requests_matching_filter(
        &mut connection,
        &PrQuery::HasConflict(true),
        &store::StackBranchIndex::new(),
    )
    .expect("conflicting merge requests");
    assert_eq!(matches.pull_requests.len(), 1);
    let settled_targets = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("settled refresh targets");
    assert_eq!(settled_targets.targets.len(), target_population);
    assert!(settled_targets.targets.iter().all(|target| !target.needs_fact_refresh));
}

#[test]
fn gitlab_inbox_page_derives_stack_membership_without_repository_sync() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    use store::sql_schema::provider_account::dsl as account_dsl;
    diesel::update(account_dsl::provider_account.find(&account))
        .set(account_dsl::provider_kind.eq(StoredProviderKind::GitLab))
        .execute(&mut connection)
        .expect("GitLab account");

    let begun = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("inbox sweep begun");
    let mut parent = observe(&open_item("parent", 1, NEWER_UPDATED_AT));
    parent.pull_request.facts.head_ref_name = Some("parent-branch".to_string());
    parent.pull_request.facts.base_ref_name = Some("main".to_string());
    let mut child = observe(&open_item("child", 2, NEWER_UPDATED_AT));
    child.pull_request.facts.head_ref_name = Some("child-branch".to_string());
    child.pull_request.facts.base_ref_name = Some("parent-branch".to_string());
    let page = [parent, child];
    assert_eq!(page.len(), 2);
    let applied =
        store::apply_pull_request_inbox_page(&mut connection, &begun, &page, BASE_TIMESTAMP + STEP)
            .expect("inbox page applied");
    assert_eq!(applied.applied, page.len());
    let all = list(
        &mut connection,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert!(all.rows.len() >= 2);
    let stacked = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &PrInboxFilter { query: Some(PrQuery::IsStacked(true)), include_drafts: false },
        LIST_LIMIT,
    );
    assert_eq!(titles(&stacked), vec!["child".to_string()]);
}

#[test]
fn equal_timestamp_inbox_unknown_facts_preserve_cached_values() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let begun = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("begin sweep");
    let mut rich = observe(&open_item("pr-facts", 1, NEWER_UPDATED_AT));
    rich.pull_request.facts.assignees = Some(vec!["octocat".to_string()]);
    rich.pull_request.facts.ci_status = Some("failure".to_string());
    rich.pull_request.facts.has_conflict = Some(true);
    rich.pull_request.facts.is_stacked = Some(true);
    rich.pull_request.facts.additions = Some(12);
    rich.pull_request.facts.deletions = Some(3);
    rich.pull_request.facts.changes_count = Some(4);
    rich.pull_request.facts.head_ref_name = Some("feature".to_string());
    rich.pull_request.facts.base_ref_name = Some("main".to_string());
    rich.pull_request.facts.presence.assignees = true;
    rich.pull_request.facts.presence.ci_status = true;
    rich.pull_request.facts.presence.has_conflict = true;
    rich.pull_request.facts.presence.is_stacked = true;
    rich.pull_request.facts.presence.additions = true;
    rich.pull_request.facts.presence.deletions = true;
    rich.pull_request.facts.presence.changes_count = true;
    rich.pull_request.facts.presence.head_ref_name = true;
    rich.pull_request.facts.presence.base_ref_name = true;
    store::apply_pull_request_inbox_page(
        &mut connection,
        &begun,
        std::slice::from_ref(&rich),
        BASE_TIMESTAMP,
    )
    .expect("rich page");
    let unknown = observe(&open_item("pr-facts", 1, NEWER_UPDATED_AT));
    store::apply_pull_request_inbox_page(
        &mut connection,
        &begun,
        &[unknown],
        BASE_TIMESTAMP + STEP,
    )
    .expect("unknown page");
    let rows = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert!(!rows.rows.is_empty());
    assert_eq!(rows.rows[0].pull_request.facts, rich.pull_request.facts);
}

#[test]
fn quiet_inbox_page_reports_only_data_or_membership_changes() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let item = open_item("quiet-pr", 1, NEWER_UPDATED_AT);
    let first = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("first sweep");
    let inserted = store::apply_pull_request_inbox_page(
        &mut connection,
        &first,
        &[observe(&item)],
        BASE_TIMESTAMP,
    )
    .expect("inserted page");
    assert_eq!(inserted.changed_remote_ids, vec![FIRST_REPOSITORY_REMOTE_ID]);
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &first,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    )
    .expect("first sweep finished");

    let second = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep");
    let unchanged = store::apply_pull_request_inbox_page(
        &mut connection,
        &second,
        &[observe(&item)],
        BASE_TIMESTAMP + STEP,
    )
    .expect("unchanged page");
    assert_eq!(unchanged.applied, 1);
    assert!(unchanged.changed_remote_ids.is_empty());

    let draft = Item { is_draft: true, ..item };
    let membership = store::apply_pull_request_inbox_page(
        &mut connection,
        &second,
        &[observe(&draft)],
        BASE_TIMESTAMP + STEP,
    )
    .expect("draft page");
    assert_eq!(membership.changed_remote_ids, vec![FIRST_REPOSITORY_REMOTE_ID]);

    let renamed = Item { title: NEWER_TITLE, ..draft };
    let metadata = store::apply_pull_request_inbox_page(
        &mut connection,
        &second,
        &[observe(&renamed)],
        BASE_TIMESTAMP + STEP,
    )
    .expect("renamed page");
    assert_eq!(metadata.changed_remote_ids, vec![FIRST_REPOSITORY_REMOTE_ID]);

    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &second,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep finished");
    assert_eq!(
        sweep(
            &mut connection,
            &account,
            PullRequestInboxBucket::Authored,
            &[],
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP + 2 * STEP,
        ),
        1,
    );
    let restored = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + 3 * STEP,
    )
    .expect("restored sweep");
    let stale = Item { updated_at: Some(OLDER_UPDATED_AT), ..renamed };
    let reentered = store::apply_pull_request_inbox_page(
        &mut connection,
        &restored,
        &[observe(&stale)],
        BASE_TIMESTAMP + 3 * STEP,
    )
    .expect("stale membership restored");
    assert_eq!(reentered.skipped_stale, 1);
    assert_eq!(reentered.changed_remote_ids, vec![FIRST_REPOSITORY_REMOTE_ID]);
}

#[test]
fn complete_sweep_evicts_more_rows_than_sqlite_can_bind() {
    use store::sql_schema::pull_request_inbox_entry::dsl as entry;

    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let initial = open_item("initial-pr", 1, NEWER_UPDATED_AT);
    sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &[initial],
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );
    let repository = store::find_provider_repository_by_remote_id(
        &mut connection,
        &account,
        FIRST_REPOSITORY_REMOTE_ID,
    )
    .expect("repository lookup")
    .expect("seeded repository");
    let bulk_count = i64::try_from(BULK_STALE_ROWS).expect("bulk row count");
    let head = seeded_oid(HEAD_SEED);
    diesel::sql_query(
        "WITH RECURSIVE numbered(value) AS (\
            SELECT 0 UNION ALL SELECT value + 1 FROM numbered WHERE value + 1 < ?\
         ) INSERT INTO pull_request (\
            id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, fetched_at\
         ) SELECT ? || value, ?, ? || value, value + 1, ? || value, 'open', ?, ? FROM numbered",
    )
    .bind::<BigInt, _>(bulk_count)
    .bind::<Text, _>(BULK_PR_ID_PREFIX)
    .bind::<Text, _>(repository.id.as_str())
    .bind::<Text, _>(BULK_PR_ID_PREFIX)
    .bind::<Text, _>(BULK_PR_ID_PREFIX)
    .bind::<Text, _>(head.as_str())
    .bind::<BigInt, _>(BASE_TIMESTAMP)
    .execute(&mut connection)
    .expect("bulk pull requests inserted");
    diesel::sql_query(
        "WITH RECURSIVE numbered(value) AS (\
            SELECT 0 UNION ALL SELECT value + 1 FROM numbered WHERE value + 1 < ?\
         ) INSERT INTO pull_request_inbox_entry (\
            provider_account_id, bucket, pull_request_id, is_draft, sweep_generation\
         ) SELECT ?, 'authored', ? || value, 0, ? FROM numbered",
    )
    .bind::<BigInt, _>(bulk_count)
    .bind::<Text, _>(account.as_str())
    .bind::<Text, _>(BULK_PR_ID_PREFIX)
    .bind::<BigInt, _>(FIRST_INBOX_SWEEP_GENERATION)
    .execute(&mut connection)
    .expect("bulk inbox entries inserted");
    let population: i64 = entry::pull_request_inbox_entry
        .filter(entry::provider_account_id.eq(&account))
        .filter(entry::bucket.eq(PullRequestInboxBucket::Authored))
        .count()
        .get_result(&mut connection)
        .expect("seeded inbox count");
    assert!(population > i64::try_from(SQLITE_MAX_BIND_VARIABLES).expect("variable limit"));
    assert_eq!(population, bulk_count + 1);

    let second = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep begun");
    let finished = store::finish_pull_request_inbox_sweep(
        &mut connection,
        &second,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP,
    )
    .expect("large sweep finished");
    assert_eq!(finished.evicted, usize::try_from(population).expect("evicted count"));
    assert_eq!(finished.changed_remote_ids, vec![FIRST_REPOSITORY_REMOTE_ID]);
    let remaining: i64 = entry::pull_request_inbox_entry
        .filter(entry::provider_account_id.eq(&account))
        .filter(entry::bucket.eq(PullRequestInboxBucket::Authored))
        .count()
        .get_result(&mut connection)
        .expect("remaining inbox count");
    assert_eq!(remaining, 0);
}

#[test]
fn a_complete_sweep_evicts_absent_entries_while_a_truncated_sweep_keeps_them() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let all = [open_item("pr-1", 1, 100), open_item("pr-2", 2, 200), open_item("pr-3", 3, 300)];
    let shrunk = [open_item("pr-1", 1, 100), open_item("pr-2", 2, 200)];

    let first = sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &all,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );
    assert_eq!(first, 0);
    let listed = list(
        &mut connection,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), FIRST_SWEEP_POPULATION);
    assert_eq!(listed.authored_count, 3);
    assert_eq!(listed.review_requested_count, 0);
    assert!(!listed.truncated);

    let truncated = sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &shrunk,
        PullRequestInboxSweepOutcome::Truncated,
        BASE_TIMESTAMP + STEP,
    );
    assert_eq!(truncated, 0);
    let after_truncated = list(
        &mut connection,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(after_truncated.rows.len(), FIRST_SWEEP_POPULATION);
    assert_eq!(after_truncated.states.len(), 1);
    assert_eq!(after_truncated.states[0].status, PullRequestInboxStatus::Truncated);
    assert_eq!(after_truncated.states[0].last_complete_at, Some(BASE_TIMESTAMP + 2));

    let complete = sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &shrunk,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + 2 * STEP,
    );
    assert_eq!(complete, 1);
    let after_complete = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(after_complete.rows.len(), SHRUNK_SWEEP_POPULATION);
    assert_eq!(titles(&after_complete), vec!["pr-2".to_string(), "pr-1".to_string()]);
    assert_eq!(after_complete.states.len(), 1);
    assert_eq!(after_complete.states[0].status, PullRequestInboxStatus::Complete);
    assert_eq!(after_complete.states[0].sweep_generation, FIRST_INBOX_SWEEP_GENERATION + 2);
    assert_eq!(sync_state_rows(&mut connection), 0);
}

#[test]
fn a_superseded_or_finished_sweep_is_fenced_and_closed_pull_requests_are_excluded() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();

    let stale = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::ReviewRequested,
        BASE_TIMESTAMP,
    )
    .expect("first sweep begun");
    assert_eq!(stale.generation, FIRST_INBOX_SWEEP_GENERATION);
    let current = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::ReviewRequested,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep begun");
    assert_eq!(current.generation, FIRST_INBOX_SWEEP_GENERATION + 1);

    let open = open_item("pr-open", 1, 100);
    let closed = Item { state: PullRequestState::Closed, ..open_item("pr-closed", 2, 200) };
    let page = vec![observe(&open), observe(&closed)];
    assert_eq!(page.len(), 2);

    assert!(
        store::apply_pull_request_inbox_page(&mut connection, &stale, &page, BASE_TIMESTAMP)
            .is_err()
    );
    assert!(
        store::finish_pull_request_inbox_sweep(
            &mut connection,
            &stale,
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP
        )
        .is_err()
    );

    let applied =
        store::apply_pull_request_inbox_page(&mut connection, &current, &page, BASE_TIMESTAMP)
            .expect("current sweep page applied");
    assert_eq!(applied.applied, 2);
    assert_eq!(applied.skipped_stale, 0);
    assert_eq!(applied.skipped_path_conflict, 0);
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &current,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP,
    )
    .expect("current sweep finished");
    assert!(
        store::apply_pull_request_inbox_page(&mut connection, &current, &page, BASE_TIMESTAMP)
            .is_err()
    );

    let listed = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::ReviewRequested,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(titles(&listed), vec!["pr-open".to_string()]);
    assert_eq!(listed.review_requested_count, 1);
    assert_eq!(listed.authored_count, 0);
}

#[test]
fn a_failed_sweep_records_its_failure_and_keeps_the_last_complete_time() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let items = [open_item("pr-1", 1, 100)];

    sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &items,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );
    let begun = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep begun");
    let finished = store::finish_pull_request_inbox_sweep(
        &mut connection,
        &begun,
        PullRequestInboxSweepOutcome::Failed(PullRequestSyncFailure::RateLimited {
            reset_at: None,
        }),
        BASE_TIMESTAMP + 2 * STEP,
    )
    .expect("failed sweep finished");

    assert_eq!(finished.evicted, 0);
    assert_eq!(finished.state.status, PullRequestInboxStatus::Failed);
    assert_eq!(
        finished.state.failure,
        Some(PullRequestSyncFailure::RateLimited { reset_at: None })
    );
    assert_eq!(finished.state.last_complete_at, Some(BASE_TIMESTAMP + 2));
    let listed = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), 1);
}

#[test]
fn rows_are_ordered_newest_first_across_repositories_and_tagged_with_their_source() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let items = [
        open_item("pr-old", 1, 100),
        Item {
            repository_remote_id: SECOND_REPOSITORY_REMOTE_ID,
            repository_full_path: SECOND_REPOSITORY_FULL_PATH,
            ..open_item("pr-middle", 7, 200)
        },
        open_item("pr-new", 2, 300),
    ];
    sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &items,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );

    let listed = list(
        &mut connection,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), 3);
    assert_eq!(
        titles(&listed),
        vec!["pr-new".to_string(), "pr-middle".to_string(), "pr-old".to_string()]
    );
    let sources: Vec<(&str, &str)> = listed
        .rows
        .iter()
        .map(|row| (row.repository_remote_id.as_str(), row.repository_full_path.as_str()))
        .collect();
    assert_eq!(
        sources,
        vec![
            (FIRST_REPOSITORY_REMOTE_ID, FIRST_REPOSITORY_FULL_PATH),
            (SECOND_REPOSITORY_REMOTE_ID, SECOND_REPOSITORY_FULL_PATH),
            (FIRST_REPOSITORY_REMOTE_ID, FIRST_REPOSITORY_FULL_PATH),
        ]
    );
    assert!(listed.rows.iter().all(|row| row.provider_account_id == account));
    assert!(listed.rows.iter().all(|row| row.bucket == PullRequestInboxBucket::Authored));

    let narrow = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        NARROW_LIMIT,
    );
    assert_eq!(narrow.rows.len(), 2);
    assert!(narrow.truncated);
    assert_eq!(narrow.authored_count, 3);
}

#[test]
fn an_account_set_scopes_rows_counts_drafts_and_the_query() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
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
            &mut connection,
            account,
            bucket,
            items,
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP,
        );
    }

    let both = [first.clone(), second.clone(), first.clone()];
    let combined =
        list(&mut connection, &both, PullRequestInboxBucket::Authored, &no_filter(), LIST_LIMIT);
    assert_eq!(combined.rows.len(), 3);
    assert_eq!(combined.authored_count, 3);
    assert_eq!(combined.review_requested_count, 1);
    assert_eq!(combined.states.len(), 3);
    assert_eq!(combined.rows.iter().filter(|row| row.provider_account_id == second).count(), 1);
    assert!(combined.rows.iter().all(|row| !row.is_draft));

    let with_drafts = PrInboxFilter { query: None, include_drafts: true };
    let drafted =
        list(&mut connection, &both, PullRequestInboxBucket::Authored, &with_drafts, LIST_LIMIT);
    assert_eq!(drafted.rows.len(), 4);
    assert_eq!(drafted.authored_count, 4);
    assert_eq!(drafted.rows.iter().filter(|row| row.is_draft).count(), 1);

    let only_first = list(
        &mut connection,
        std::slice::from_ref(&first),
        PullRequestInboxBucket::Authored,
        &with_drafts,
        LIST_LIMIT,
    );
    assert_eq!(only_first.rows.len(), 3);
    assert!(only_first.rows.iter().all(|row| row.provider_account_id == first));

    let needle = PrInboxFilter {
        query: Some(PrQuery::TitleContains(TITLE_NEEDLE.to_string())),
        include_drafts: false,
    };
    let queried =
        list(&mut connection, &both, PullRequestInboxBucket::Authored, &needle, LIST_LIMIT);
    assert_eq!(queried.rows.len(), 2);
    assert_eq!(titles(&queried), vec!["second needle".to_string(), "needle one".to_string()]);
    assert_eq!(queried.authored_count, 2);
    assert_eq!(queried.review_requested_count, 0);

    let empty =
        list(&mut connection, &[], PullRequestInboxBucket::Authored, &no_filter(), LIST_LIMIT);
    assert!(empty.rows.is_empty());
    assert!(empty.states.is_empty());
    assert!(
        store::list_pull_request_inbox(
            &mut connection,
            &both,
            PullRequestInboxBucket::Authored,
            &no_filter(),
            0,
            &store::StackBranchIndex::new()
        )
        .is_err()
    );
    assert!(
        store::list_pull_request_inbox(
            &mut connection,
            &both,
            PullRequestInboxBucket::Authored,
            &no_filter(),
            PR_INBOX_LIST_LIMIT + 1,
            &store::StackBranchIndex::new()
        )
        .is_err()
    );
}

#[test]
fn duplicate_requests_across_accounts_count_once_before_and_after_filtering() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let first = first_account_id();
    let second = second_account_id();
    let duplicate = open_item("same-request", 1, BASE_TIMESTAMP);
    for account in [&first, &second] {
        sweep(
            &mut connection,
            account,
            PullRequestInboxBucket::ReviewRequested,
            std::slice::from_ref(&duplicate),
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP,
        );
    }

    let accounts = [first, second];
    let unfiltered = list(
        &mut connection,
        &accounts,
        PullRequestInboxBucket::ReviewRequested,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(unfiltered.rows.len(), 2);
    assert_eq!(unfiltered.review_requested_count, 1);

    let filtered = list(
        &mut connection,
        &accounts,
        PullRequestInboxBucket::ReviewRequested,
        &PrInboxFilter {
            query: Some(PrQuery::TitleContains("different".to_string())),
            include_drafts: false,
        },
        LIST_LIMIT,
    );
    assert_eq!(filtered.review_requested_count, 0);
    assert_eq!(unfiltered.review_requested_count - filtered.review_requested_count, 1);
}

#[test]
fn inbox_counts_distinct_identities_beyond_the_page_and_across_buckets() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let first = first_account_id();
    let second = second_account_id();
    let expected_count = store::MAX_PULL_REQUEST_PAGE_SIZE + 1;
    let observations: Vec<_> = (0..expected_count)
        .map(|index| {
            let key = format!("counted-request-{index}");
            let item = open_item(
                &key,
                i32::try_from(index + 1).expect("request number"),
                BASE_TIMESTAMP + i64::try_from(index).expect("timestamp"),
            );
            observe(&item)
        })
        .collect();
    let authored = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &first,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("authored sweep begun");
    for page in observations.chunks(store::MAX_PULL_REQUEST_PAGE_SIZE) {
        store::apply_pull_request_inbox_page(
            &mut connection,
            &authored,
            page,
            BASE_TIMESTAMP + STEP,
        )
        .expect("authored page applied");
    }
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &authored,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP + 1,
    )
    .expect("authored sweep finished");
    for account in [&first, &second] {
        let reviewed = store::begin_pull_request_inbox_sweep(
            &mut connection,
            account,
            PullRequestInboxBucket::ReviewRequested,
            BASE_TIMESTAMP,
        )
        .expect("review sweep begun");
        store::apply_pull_request_inbox_page(
            &mut connection,
            &reviewed,
            &observations[..1],
            BASE_TIMESTAMP + STEP,
        )
        .expect("review page applied");
        store::finish_pull_request_inbox_sweep(
            &mut connection,
            &reviewed,
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP + STEP + 1,
        )
        .expect("review sweep finished");
    }

    let listing = list(
        &mut connection,
        &[first, second],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        NARROW_LIMIT,
    );
    assert!(observations.len() > listing.rows.len());
    assert_eq!(listing.rows.len(), usize::try_from(NARROW_LIMIT).expect("narrow limit"));
    assert_eq!(listing.authored_count, u32::try_from(expected_count).expect("count"));
    assert_eq!(listing.review_requested_count, 1);
    assert_eq!(listing.all_count, u32::try_from(expected_count).expect("count"));
    assert!(listing.truncated);
}

#[test]
fn requests_with_matching_repository_ids_paths_and_numbers_remain_distinct_across_provider_instances()
 {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let gitlab = ProviderAccountRecord {
        id: seeded_id(GITLAB_ACCOUNT_ID_SEED),
        provider_kind: StoredProviderKind::GitLab,
        host: store::ProviderHost::parse(GITLAB_HOST).expect("gitlab host"),
        origin: format!("https://{GITLAB_HOST}:443"),
        ..second_account()
    };
    let other_host = ProviderAccountRecord {
        id: seeded_id(OTHER_HOST_ACCOUNT_ID_SEED),
        host: store::ProviderHost::parse(OTHER_GITHUB_HOST).expect("other github host"),
        origin: format!("https://{OTHER_GITHUB_HOST}:443"),
        ..second_account()
    };
    for account in [&gitlab, &other_host] {
        store::upsert_provider_account(&mut connection, account).expect("provider account");
    }
    let request = open_item("shared-request", 1, BASE_TIMESTAMP);
    let accounts = [first_account_id(), second_account_id(), gitlab.id, other_host.id];
    for account in &accounts {
        sweep(
            &mut connection,
            account,
            PullRequestInboxBucket::ReviewRequested,
            std::slice::from_ref(&request),
            PullRequestInboxSweepOutcome::Complete,
            BASE_TIMESTAMP,
        );
    }

    let listed = list(
        &mut connection,
        &accounts,
        PullRequestInboxBucket::ReviewRequested,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), accounts.len());
    assert_eq!(listed.review_requested_count, accounts.len() as u32 - 1);
}

#[test]
fn an_older_provider_update_never_overwrites_a_newer_row() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let newer = Item { title: NEWER_TITLE, ..open_item("pr-1", 1, NEWER_UPDATED_AT) };
    sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &[newer],
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );
    let listed = list(
        &mut connection,
        std::slice::from_ref(&account),
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), 1);
    let pull_request_id = listed.rows[0].pull_request.id.clone();

    let begun = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep begun");
    let older = Item { title: OLDER_TITLE, ..open_item("pr-1", 1, OLDER_UPDATED_AT) };
    let unknown_time = Item { title: OLDER_TITLE, updated_at: None, ..open_item("pr-1", 1, 0) };
    let stale_outcome = store::apply_pull_request_inbox_page(
        &mut connection,
        &begun,
        &[observe(&older)],
        BASE_TIMESTAMP + STEP,
    )
    .expect("stale page applied");
    assert_eq!(stale_outcome.applied, 0);
    assert_eq!(stale_outcome.skipped_stale, 1);
    let undated_outcome = store::apply_pull_request_inbox_page(
        &mut connection,
        &begun,
        &[observe(&unknown_time)],
        BASE_TIMESTAMP + STEP,
    )
    .expect("undated page applied");
    assert_eq!(undated_outcome.skipped_stale, 1);

    let kept = store::find_pull_request(&mut connection, &pull_request_id)
        .expect("pull request lookup")
        .expect("pull request present");
    assert_eq!(kept.title, NEWER_TITLE);
    assert_eq!(kept.provider_updated_at, Some(NEWER_UPDATED_AT));

    let same_time = Item { title: OLDER_TITLE, ..open_item("pr-1", 1, NEWER_UPDATED_AT) };
    let equal_outcome = store::apply_pull_request_inbox_page(
        &mut connection,
        &begun,
        &[observe(&same_time)],
        BASE_TIMESTAMP + STEP,
    )
    .expect("equal-time page applied");
    assert_eq!(equal_outcome.applied, 1);
    let finished = store::finish_pull_request_inbox_sweep(
        &mut connection,
        &begun,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + 2 * STEP,
    )
    .expect("second sweep finished");
    assert_eq!(finished.evicted, 0);

    let refreshed = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(refreshed.rows.len(), 1);
    assert_eq!(titles(&refreshed), vec![OLDER_TITLE.to_string()]);
    assert_eq!(refreshed.rows[0].pull_request.id, pull_request_id);
    assert_eq!(sync_state_rows(&mut connection), 0);
}

#[test]
fn a_page_with_a_duplicate_natural_key_is_rejected_before_any_write() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    let begun: PullRequestInboxSweep = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP,
    )
    .expect("sweep begun");
    let page = vec![observe(&open_item("pr-1", 1, 100)), observe(&open_item("pr-1", 1, 200))];
    assert_eq!(page.len(), 2);

    assert!(
        store::apply_pull_request_inbox_page(&mut connection, &begun, &page, BASE_TIMESTAMP)
            .is_err()
    );
    store::finish_pull_request_inbox_sweep(
        &mut connection,
        &begun,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + STEP,
    )
    .expect("sweep finished");
    let listed = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.states.len(), 1);
    assert!(listed.rows.is_empty());
}

#[test]
fn a_full_path_still_owned_by_another_remote_skips_only_that_item() {
    let directory = scratch();
    let mut connection = open_with_accounts(directory.path());
    let account = first_account_id();
    sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        &[open_item("pr-renamed-away", 1, 100)],
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP,
    );

    let recreated = Item {
        repository_remote_id: RECREATED_REPOSITORY_REMOTE_ID,
        repository_full_path: MIXED_FIRST_REPOSITORY_FULL_PATH,
        ..open_item("pr-recreated", 1, 200)
    };
    let unrelated = Item {
        repository_remote_id: SECOND_REPOSITORY_REMOTE_ID,
        repository_full_path: SECOND_REPOSITORY_FULL_PATH,
        ..open_item("pr-unrelated", 2, 300)
    };
    let page = vec![observe(&recreated), observe(&unrelated)];
    assert_eq!(page.len(), 2);
    let begun = store::begin_pull_request_inbox_sweep(
        &mut connection,
        &account,
        PullRequestInboxBucket::Authored,
        BASE_TIMESTAMP + STEP,
    )
    .expect("second sweep begun");
    let outcome =
        store::apply_pull_request_inbox_page(&mut connection, &begun, &page, BASE_TIMESTAMP + STEP)
            .expect("a path conflict does not fail the page");
    assert_eq!(outcome.applied, 1);
    assert_eq!(outcome.skipped_path_conflict, 1);
    assert_eq!(outcome.skipped_stale, 0);
    assert_eq!(outcome.changed_remote_ids, vec![SECOND_REPOSITORY_REMOTE_ID]);
    let finished = store::finish_pull_request_inbox_sweep(
        &mut connection,
        &begun,
        PullRequestInboxSweepOutcome::Complete,
        BASE_TIMESTAMP + 2 * STEP,
    )
    .expect("second sweep finished");
    assert_eq!(finished.evicted, 1);
    assert_eq!(finished.changed_remote_ids, vec![FIRST_REPOSITORY_REMOTE_ID]);

    let listed = list(
        &mut connection,
        &[account],
        PullRequestInboxBucket::Authored,
        &no_filter(),
        LIST_LIMIT,
    );
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(titles(&listed), vec!["pr-unrelated".to_string()]);
    assert_eq!(listed.rows[0].repository_remote_id, SECOND_REPOSITORY_REMOTE_ID);
}

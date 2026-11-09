use diesel::prelude::*;
use shared_types::{PrQuery, PrQueryState};
use store::{PROVIDER_REPOSITORY_LIST_LIMIT, ProviderRepositoryRecord, RecordId};

use crate::sql_support::{
    open_in, provider_account, provider_repository, scratch, seed_chain, seeded_id, seeded_oid,
};

const OTHER_REPOSITORY_SEED: &str = "e7";
const OTHER_REMOTE_REPOSITORY_ID: &str = "99002";
const DELETED_REMOTE_REPOSITORY_ID: &str = "42";
const REASSIGNED_REMOTE_REPOSITORY_ID: &str = "43";
const HISTORY_HEAD_SEED: &str = "aa";
const OTHER_FULL_PATH: &str = "exploshot/other-repo";
const SINGLE_ROW: usize = 1;
const STORED_ROWS: usize = 2;
const OVERFLOW_ROWS: usize = 1;
const SECOND_ACCOUNT_SEED: &str = "c4";
const CONCURRENT_OUTCOMES: usize = 2;
const CONCURRENT_SUCCESS_COUNT: usize = 1;
const CONCURRENT_FAILURE_COUNT: usize = 1;
const CONCURRENT_PATH_FIRST: &str = "Exploshot/Shared-Repo";
const CONCURRENT_PATH_SECOND: &str = "exploshot/shared-repo";
const CONCURRENT_REMOTE_ID_FIRST: &str = "concurrent-first";
const CONCURRENT_REMOTE_ID_SECOND: &str = "concurrent-second";
const HOVER_MAPPED_PATH: &str = "exploshot/hover-target";

fn seeded_account(connection: &mut SqliteConnection) -> RecordId {
    let account = provider_account();
    store::upsert_provider_account(connection, &account).expect("provider account written");
    account.id
}

#[test]
fn mapped_repository_cache_makes_a_browser_target_available() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let source = provider_repository();
    let before = store::find_provider_repository_by_remote_id(
        &mut connection,
        &account_id,
        &source.remote_repository_id,
    )
    .expect("cache lookup");
    assert!(before.is_none());

    let cached = store::cache_provider_repository(
        &mut connection,
        &account_id,
        &source.remote_repository_id,
        HOVER_MAPPED_PATH,
    )
    .expect("mapped repository cached");
    assert_eq!(cached.full_path, HOVER_MAPPED_PATH);
    let found = store::find_provider_repository_by_remote_id(
        &mut connection,
        &account_id,
        &source.remote_repository_id,
    )
    .expect("browser lookup")
    .expect("browser target");
    assert_eq!(found.id, cached.id);
    assert_eq!(found.full_path, HOVER_MAPPED_PATH);
    let again = store::cache_provider_repository(
        &mut connection,
        &account_id,
        &source.remote_repository_id,
        HOVER_MAPPED_PATH,
    )
    .expect("repeated mapping");
    assert_eq!(again.id, cached.id);
    assert_eq!(stored_full_paths(&mut connection, &account_id).len(), SINGLE_ROW);
}

fn stored_full_paths(connection: &mut SqliteConnection, account_id: &RecordId) -> Vec<String> {
    use store::sql_schema::provider_repository::dsl;

    dsl::provider_repository
        .filter(dsl::provider_account_id.eq(account_id))
        .order(dsl::full_path.asc())
        .select(dsl::full_path)
        .load::<String>(connection)
        .expect("stored full paths")
}

fn insert_raw_repositories(
    connection: &mut SqliteConnection,
    account_id: &RecordId,
    range: std::ops::RangeInclusive<usize>,
) {
    use store::sql_schema::provider_repository::dsl;

    connection
        .transaction::<(), diesel::result::Error, _>(|conn| {
            for index in range {
                let id = RecordId::generate().expect("record id");
                let remote_repository_id = format!("remote-{index:06}");
                let full_path = format!("account/repo-{index:06}");
                diesel::insert_into(dsl::provider_repository)
                    .values((
                        dsl::id.eq(id),
                        dsl::provider_account_id.eq(account_id),
                        dsl::remote_repository_id.eq(remote_repository_id),
                        dsl::display_name.eq(full_path.clone()),
                        dsl::full_path.eq(full_path),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
        .expect("raw provider repositories inserted");
}

// see NGG-344: C2 - full_path is the second natural key, so a second record may
// not claim a full path an existing record owns.
#[test]
fn upsert_refuses_a_full_path_owned_by_another_record() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);

    let first = provider_repository();
    store::upsert_provider_repository(&mut connection, &first)
        .expect("first provider repository written");
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), SINGLE_ROW, "the refusal needs an owning row to collide with");

    let colliding = ProviderRepositoryRecord {
        id: seeded_id(OTHER_REPOSITORY_SEED),
        provider_account_id: account_id.clone(),
        remote_repository_id: OTHER_REMOTE_REPOSITORY_ID.to_string(),
        display_name: OTHER_FULL_PATH.to_string(),
        full_path: first.full_path.clone(),
    };
    let refused = store::upsert_provider_repository(&mut connection, &colliding);
    assert!(refused.is_err(), "a duplicate full path must be refused: {refused:?}");
    assert_eq!(stored_full_paths(&mut connection, &account_id), population);

    let distinct = ProviderRepositoryRecord { full_path: OTHER_FULL_PATH.to_string(), ..colliding };
    store::upsert_provider_repository(&mut connection, &distinct)
        .expect("a distinct full path is accepted");
    assert_eq!(stored_full_paths(&mut connection, &account_id).len(), STORED_ROWS);
}

#[test]
fn superseding_a_repository_path_rolls_back_when_the_replacement_is_invalid() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let cached = provider_repository();
    store::upsert_provider_repository(&mut connection, &cached)
        .expect("cached provider repository written");
    let existing = store::find_provider_repository_by_full_path(
        &mut connection,
        &account_id,
        &cached.full_path,
    )
    .expect("path lookup")
    .expect("cached path owner");
    assert_eq!(existing.id, cached.id);

    let refused =
        store::supersede_provider_repository_path(&mut connection, &cached, "", &cached.full_path);
    assert!(refused.is_err(), "invalid replacement must be refused: {refused:?}");
    let after = store::find_provider_repository_by_full_path(
        &mut connection,
        &account_id,
        &cached.full_path,
    )
    .expect("path lookup after refusal")
    .expect("original owner retained");
    assert_eq!(after, cached);
    assert_eq!(stored_full_paths(&mut connection, &account_id).len(), SINGLE_ROW);
}

#[test]
fn superseding_a_repository_path_refuses_a_changed_cached_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let cached = provider_repository();
    store::upsert_provider_repository(&mut connection, &cached)
        .expect("cached provider repository written");
    let stale =
        ProviderRepositoryRecord { display_name: OTHER_FULL_PATH.to_owned(), ..cached.clone() };
    let recorded = store::find_provider_repository_by_full_path(
        &mut connection,
        &account_id,
        &cached.full_path,
    )
    .expect("path lookup")
    .expect("cached path owner");
    assert_eq!(recorded, cached);

    let refused = store::supersede_provider_repository_path(
        &mut connection,
        &stale,
        OTHER_REMOTE_REPOSITORY_ID,
        &cached.full_path,
    );
    assert!(matches!(refused, Err(shared_errors::Error::ProviderRepositoryIdentityChanged { .. })));
    let after = store::find_provider_repository_by_full_path(
        &mut connection,
        &account_id,
        &cached.full_path,
    )
    .expect("path lookup after refusal")
    .expect("original owner retained");
    assert_eq!(after, cached);
    assert_eq!(stored_full_paths(&mut connection, &account_id).len(), SINGLE_ROW);
}

#[test]
fn superseded_project_keeps_history_but_leaves_pr_sync_and_active_lookups() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let head = seeded_oid(HISTORY_HEAD_SEED);
    seed_chain(&mut connection, &head);
    let mut cached = provider_repository();
    cached.remote_repository_id = DELETED_REMOTE_REPOSITORY_ID.to_owned();
    store::upsert_provider_repository(&mut connection, &cached)
        .expect("project 42 keeps the existing pull request history");
    let before = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("existing sync targets");
    assert!(!before.targets.is_empty(), "the fixture must start with a sync target");
    assert_eq!(before.targets.len(), SINGLE_ROW);
    assert_eq!(before.targets[0].provider_repository_id, cached.id);
    assert_eq!(before.targets[0].remote_repository_id, DELETED_REMOTE_REPOSITORY_ID);
    let history_before = store::list_pull_requests(&mut connection, &cached.id)
        .expect("existing pull request history");
    assert!(!history_before.is_empty(), "the fixture must include retained history");
    let open_filter = PrQuery::State(PrQueryState::Open);
    let view_before = store::list_pull_requests_matching_filter(
        &mut connection,
        &open_filter,
        &store::StackBranchIndex::new(),
    )
    .expect("existing pull request view");
    assert!(!view_before.pull_requests.is_empty(), "the fixture must appear in the active view");

    let replacement = store::supersede_provider_repository_path(
        &mut connection,
        &cached,
        REASSIGNED_REMOTE_REPOSITORY_ID,
        &cached.full_path,
    )
    .expect("replacement project registered");
    let after = store::list_pull_request_cache_targets(&mut connection, None)
        .expect("sync targets after supersession");
    assert!(!after.targets.is_empty(), "the replacement must remain syncable");
    assert_eq!(after.targets.len(), SINGLE_ROW);
    assert_eq!(after.targets[0].provider_repository_id, replacement.id);
    assert_eq!(after.targets[0].remote_repository_id, REASSIGNED_REMOTE_REPOSITORY_ID);
    assert_eq!(after.targets[0].full_path, cached.full_path);

    let listing = store::list_provider_repositories(&mut connection, &cached.provider_account_id)
        .expect("active repository listing");
    assert!(!listing.repositories.is_empty(), "the replacement must remain listed");
    assert_eq!(listing.repositories.len(), SINGLE_ROW);
    assert_eq!(listing.repositories[0].id, replacement.id);
    assert!(
        store::find_provider_repository(&mut connection, &cached.id)
            .expect("active lookup")
            .is_none()
    );
    let owner = store::find_provider_repository_by_full_path(
        &mut connection,
        &cached.provider_account_id,
        &cached.full_path,
    )
    .expect("current path owner")
    .expect("replacement path owner");
    assert_eq!(owner.id, replacement.id);

    use store::sql_schema::provider_repository::dsl;
    let retained: (String, bool) = dsl::provider_repository
        .find(&cached.id)
        .select((dsl::full_path, dsl::superseded))
        .first(&mut connection)
        .expect("retained repository row");
    assert_eq!(retained, (cached.full_path.clone(), true));
    let stale_update =
        ProviderRepositoryRecord { full_path: OTHER_FULL_PATH.to_owned(), ..cached.clone() };
    assert!(matches!(
        store::upsert_provider_repository(&mut connection, &stale_update),
        Err(shared_errors::Error::ProviderRepositoryIdentityChanged { .. })
    ));
    let retained_after: (String, bool) = dsl::provider_repository
        .find(&cached.id)
        .select((dsl::full_path, dsl::superseded))
        .first(&mut connection)
        .expect("retained row after stale update");
    assert_eq!(retained_after, retained);
    let history_after = store::list_pull_requests(&mut connection, &cached.id)
        .expect("retained pull request history");
    assert!(!history_after.is_empty(), "supersession must retain the prior pull request");
    assert_eq!(history_after, history_before);
    let view_after = store::list_pull_requests_matching_filter(
        &mut connection,
        &open_filter,
        &store::StackBranchIndex::new(),
    )
    .expect("active pull request view after supersession");
    assert!(
        view_after.pull_requests.is_empty(),
        "retained history must not claim the replacement path"
    );
}

#[test]
fn active_and_history_accessors_distinguish_a_superseded_repository() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let mut cached = provider_repository();
    cached.remote_repository_id = DELETED_REMOTE_REPOSITORY_ID.to_owned();
    store::upsert_provider_repository(&mut connection, &cached).expect("cached repository");
    let active_before = store::find_provider_repository(&mut connection, &cached.id)
        .expect("active lookup before supersession");
    assert_eq!(active_before, Some(cached.clone()));
    let history_before = store::find_provider_repository_history(&mut connection, &cached.id)
        .expect("history lookup before supersession")
        .expect("history row before supersession");
    assert_eq!(history_before.repository, cached);
    assert!(!history_before.superseded);

    let replacement = store::supersede_provider_repository_path(
        &mut connection,
        &cached,
        REASSIGNED_REMOTE_REPOSITORY_ID,
        &cached.full_path,
    )
    .expect("replacement cached");
    let active_after = store::find_provider_repository(&mut connection, &cached.id)
        .expect("active lookup after supersession");
    assert!(active_after.is_none());
    let active_remote = store::find_provider_repository_by_remote_id(
        &mut connection,
        &account_id,
        DELETED_REMOTE_REPOSITORY_ID,
    )
    .expect("active remote lookup after supersession");
    assert!(active_remote.is_none());
    let history_after = store::find_provider_repository_history(&mut connection, &cached.id)
        .expect("history lookup after supersession")
        .expect("retained history row");
    assert_eq!(history_after.repository, cached);
    assert!(history_after.superseded);
    let active_replacement = store::find_provider_repository(&mut connection, &replacement.id)
        .expect("replacement active lookup");
    assert_eq!(active_replacement, Some(replacement));
}

#[test]
fn upsert_still_refuses_a_remote_repository_id_owned_by_another_record() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);

    let first = provider_repository();
    store::upsert_provider_repository(&mut connection, &first)
        .expect("first provider repository written");
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), SINGLE_ROW, "the refusal needs an owning row to collide with");

    let colliding = ProviderRepositoryRecord {
        id: seeded_id(OTHER_REPOSITORY_SEED),
        provider_account_id: account_id.clone(),
        remote_repository_id: first.remote_repository_id.clone(),
        display_name: OTHER_FULL_PATH.to_string(),
        full_path: OTHER_FULL_PATH.to_string(),
    };
    let refused = store::upsert_provider_repository(&mut connection, &colliding);
    assert!(refused.is_err(), "a duplicate remote repository id must be refused: {refused:?}");
    assert_eq!(stored_full_paths(&mut connection, &account_id), population);
}

#[test]
fn concurrent_upserts_from_two_connections_cannot_claim_one_case_insensitive_path() {
    let directory = scratch();
    let mut first_connection = open_in(directory.path());
    let mut second_connection = open_in(directory.path());
    let mut verification_connection = open_in(directory.path());
    let account_id = seeded_account(&mut first_connection);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(CONCURRENT_OUTCOMES));
    let mut first = provider_repository();
    first.id = RecordId::generate().expect("first repository id");
    first.provider_account_id = account_id.clone();
    first.remote_repository_id = CONCURRENT_REMOTE_ID_FIRST.to_string();
    first.full_path = CONCURRENT_PATH_FIRST.to_string();
    first.display_name = CONCURRENT_PATH_FIRST.to_string();
    let mut second = provider_repository();
    second.id = RecordId::generate().expect("second repository id");
    second.provider_account_id = account_id.clone();
    second.remote_repository_id = CONCURRENT_REMOTE_ID_SECOND.to_string();
    second.full_path = CONCURRENT_PATH_SECOND.to_string();
    second.display_name = CONCURRENT_PATH_SECOND.to_string();

    let first_barrier = barrier.clone();
    let first_worker = std::thread::spawn(move || -> shared_errors::Result<()> {
        first_barrier.wait();
        store::upsert_provider_repository(&mut first_connection, &first)
    });
    let second_barrier = barrier.clone();
    let second_worker = std::thread::spawn(move || -> shared_errors::Result<()> {
        second_barrier.wait();
        store::upsert_provider_repository(&mut second_connection, &second)
    });
    let outcomes = [
        first_worker.join().expect("first repository worker"),
        second_worker.join().expect("second repository worker"),
    ];
    assert_eq!(outcomes.len(), CONCURRENT_OUTCOMES);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), CONCURRENT_SUCCESS_COUNT);
    assert_eq!(
        outcomes.iter().filter(|outcome| outcome.is_err()).count(),
        CONCURRENT_FAILURE_COUNT
    );

    let stored = stored_full_paths(&mut verification_connection, &account_id);
    assert_eq!(stored.len(), CONCURRENT_SUCCESS_COUNT);
    assert!(
        stored[0].eq_ignore_ascii_case(CONCURRENT_PATH_FIRST)
            || stored[0].eq_ignore_ascii_case(CONCURRENT_PATH_SECOND)
    );
}

// see NGG-344: G2 - a full page must report overflow, or the caller cannot tell
// a complete account from a truncated one.
#[test]
fn listing_provider_repositories_signals_page_overflow() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);

    let page_rows = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT).expect("page limit");
    insert_raw_repositories(&mut connection, &account_id, 1..=page_rows);
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), page_rows, "the boundary needs exactly one full page stored");

    let exact = store::list_provider_repositories(&mut connection, &account_id)
        .expect("exact page listing");
    assert_eq!(exact.repositories.len(), page_rows);
    assert!(!exact.has_more, "an exactly full page is not an overflow");

    insert_raw_repositories(
        &mut connection,
        &account_id,
        page_rows + 1..=page_rows + OVERFLOW_ROWS,
    );
    let overflowed_population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(overflowed_population.len(), page_rows + OVERFLOW_ROWS);

    let overflowed = store::list_provider_repositories(&mut connection, &account_id)
        .expect("overflowed page listing");
    assert_eq!(overflowed.repositories.len(), page_rows, "the page must stay bounded");
    assert!(overflowed.has_more, "one row past the page must signal overflow");
    assert_eq!(
        overflowed.repositories.last().map(|record| record.full_path.clone()),
        population.last().cloned(),
        "the truncated page must keep the ordered prefix"
    );
}

#[test]
fn batch_full_path_lookup_reaches_beyond_the_repository_list_page() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let mut second_account = provider_account();
    second_account.id = seeded_id(SECOND_ACCOUNT_SEED);
    second_account.remote_account_id = "second-account".to_string();
    store::upsert_provider_account(&mut connection, &second_account)
        .expect("second provider account written");

    let page_rows = usize::try_from(PROVIDER_REPOSITORY_LIST_LIMIT).expect("page limit");
    let row_count = page_rows + OVERFLOW_ROWS;
    insert_raw_repositories(&mut connection, &account_id, 1..=row_count);
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), row_count, "the target must be beyond the list page");
    let target = format!("account/repo-{row_count:06}");
    assert_eq!(population.last(), Some(&target));

    let accounts = [account_id.clone(), second_account.id];
    assert_eq!(accounts.len(), STORED_ROWS, "the lookup must span multiple accounts");
    let matches = store::find_provider_repositories_by_accounts_and_full_path(
        &mut connection,
        &accounts,
        &target,
    )
    .expect("batched full path lookup");
    assert_eq!(matches.len(), SINGLE_ROW, "only the account owning the target may match");
    assert_eq!(matches[0].provider_account_id, account_id);
    assert_eq!(matches[0].full_path, target);
}

const RENAMED_FULL_PATH: &str = "exploshot/renamed-repo";
const MISSING_REMOTE_REPOSITORY_ID: &str = "99999";

#[test]
fn rename_rewrites_the_path_of_the_row_named_by_remote_id() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let recorded = provider_repository();
    store::upsert_provider_repository(&mut connection, &recorded).expect("repository written");
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), SINGLE_ROW);

    let renamed = store::rename_provider_repository(
        &mut connection,
        &account_id,
        &recorded.remote_repository_id,
        RENAMED_FULL_PATH,
    )
    .expect("rename applied");

    assert_eq!(renamed.id, recorded.id);
    assert_eq!(renamed.full_path, RENAMED_FULL_PATH);
    assert_eq!(renamed.display_name, RENAMED_FULL_PATH);
    assert_eq!(stored_full_paths(&mut connection, &account_id), vec![RENAMED_FULL_PATH]);
}

#[test]
fn rename_of_an_unrecorded_remote_id_is_not_found() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    store::upsert_provider_repository(&mut connection, &provider_repository())
        .expect("repository written");
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), SINGLE_ROW);

    let refused = store::rename_provider_repository(
        &mut connection,
        &account_id,
        MISSING_REMOTE_REPOSITORY_ID,
        RENAMED_FULL_PATH,
    );

    assert!(matches!(refused, Err(shared_errors::Error::RecordNotFound { .. })), "{refused:?}");
    assert_eq!(stored_full_paths(&mut connection, &account_id), population);
}

#[test]
fn rename_onto_a_path_owned_by_another_repository_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account_id = seeded_account(&mut connection);
    let first = provider_repository();
    store::upsert_provider_repository(&mut connection, &first).expect("first written");
    let second = ProviderRepositoryRecord {
        id: seeded_id(OTHER_REPOSITORY_SEED),
        provider_account_id: account_id.clone(),
        remote_repository_id: OTHER_REMOTE_REPOSITORY_ID.to_string(),
        display_name: OTHER_FULL_PATH.to_string(),
        full_path: OTHER_FULL_PATH.to_string(),
    };
    store::upsert_provider_repository(&mut connection, &second).expect("second written");
    let population = stored_full_paths(&mut connection, &account_id);
    assert_eq!(population.len(), STORED_ROWS);

    let refused = store::rename_provider_repository(
        &mut connection,
        &account_id,
        &first.remote_repository_id,
        OTHER_FULL_PATH,
    );

    assert!(refused.is_err(), "a rename onto an owned path must be refused: {refused:?}");
    assert_eq!(stored_full_paths(&mut connection, &account_id), population);
}

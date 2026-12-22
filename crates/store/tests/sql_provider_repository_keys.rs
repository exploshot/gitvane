use shared_types::{PrQuery, PrQueryState};
use store::{ProviderRepositoryRecord, RecordId, SqlStore};

use crate::sql_support::{
    open_store, provider_account, provider_repository, scratch, seed_chain, seeded_id, seeded_oid,
};

const OTHER_REPOSITORY_SEED: &str = "e7";
const OTHER_REMOTE_REPOSITORY_ID: &str = "99002";
const DELETED_REMOTE_REPOSITORY_ID: &str = "42";
const REASSIGNED_REMOTE_REPOSITORY_ID: &str = "43";
const HISTORY_HEAD_SEED: &str = "aa";
const OTHER_FULL_PATH: &str = "exploshot/other-repo";
const SINGLE_ROW: usize = 1;
const STORED_ROWS: usize = 2;
const CONCURRENT_OUTCOMES: usize = 2;
const CONCURRENT_SUCCESS_COUNT: usize = 1;
const CONCURRENT_FAILURE_COUNT: usize = 1;
const CONCURRENT_PATH_FIRST: &str = "Exploshot/Shared-Repo";
const CONCURRENT_PATH_SECOND: &str = "exploshot/shared-repo";
const CONCURRENT_REMOTE_ID_FIRST: &str = "concurrent-first";
const CONCURRENT_REMOTE_ID_SECOND: &str = "concurrent-second";

async fn seeded_account(store: &SqlStore) -> RecordId {
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("provider account written");
    account.id
}

async fn stored_full_paths(store: &SqlStore, account_id: &RecordId) -> Vec<String> {
    let mut paths: Vec<String> = store
        .list_provider_repositories(account_id.clone())
        .await
        .expect("stored full paths")
        .repositories
        .into_iter()
        .map(|record| record.full_path)
        .collect();
    paths.sort();
    paths
}

// see NGG-344: C2 - full_path is the second natural key, so a second record may
// not claim a full path an existing record owns.
#[tokio::test]
async fn upsert_refuses_a_full_path_owned_by_another_record() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account_id = seeded_account(&store).await;

    let first = provider_repository();
    store
        .upsert_provider_repository(first.clone())
        .await
        .expect("first provider repository written");
    let population = stored_full_paths(&store, &account_id).await;
    assert_eq!(population.len(), SINGLE_ROW, "the refusal needs an owning row to collide with");

    let colliding = ProviderRepositoryRecord {
        id: seeded_id(OTHER_REPOSITORY_SEED),
        provider_account_id: account_id.clone(),
        remote_repository_id: OTHER_REMOTE_REPOSITORY_ID.to_string(),
        display_name: OTHER_FULL_PATH.to_string(),
        full_path: first.full_path.clone(),
    };
    let refused = store.upsert_provider_repository(colliding.clone()).await;
    assert!(refused.is_err(), "a duplicate full path must be refused: {refused:?}");
    assert_eq!(stored_full_paths(&store, &account_id).await, population);

    let distinct = ProviderRepositoryRecord { full_path: OTHER_FULL_PATH.to_string(), ..colliding };
    store.upsert_provider_repository(distinct).await.expect("a distinct full path is accepted");
    assert_eq!(stored_full_paths(&store, &account_id).await.len(), STORED_ROWS);
}

#[tokio::test]
async fn superseding_a_repository_path_rolls_back_when_the_replacement_is_invalid() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account_id = seeded_account(&store).await;
    let cached = provider_repository();
    store
        .upsert_provider_repository(cached.clone())
        .await
        .expect("cached provider repository written");
    let existing = store
        .find_provider_repository_by_full_path(account_id.clone(), cached.full_path.clone())
        .await
        .expect("path lookup")
        .expect("cached path owner");
    assert_eq!(existing.id, cached.id);

    let refused = store
        .supersede_provider_repository_path(cached.clone(), String::new(), cached.full_path.clone())
        .await;
    assert!(refused.is_err(), "invalid replacement must be refused: {refused:?}");
    let after = store
        .find_provider_repository_by_full_path(account_id.clone(), cached.full_path.clone())
        .await
        .expect("path lookup after refusal")
        .expect("original owner retained");
    assert_eq!(after, cached);
    assert_eq!(stored_full_paths(&store, &account_id).await.len(), SINGLE_ROW);
}

#[tokio::test]
async fn superseded_project_keeps_history_but_leaves_pr_sync_and_active_lookups() {
    let directory = scratch();
    let store = open_store(directory.path());
    let head = seeded_oid(HISTORY_HEAD_SEED);
    seed_chain(&store, &head).await;
    let mut cached = provider_repository();
    cached.remote_repository_id = DELETED_REMOTE_REPOSITORY_ID.to_owned();
    store
        .upsert_provider_repository(cached.clone())
        .await
        .expect("project 42 keeps the existing pull request history");
    let before = store.list_pull_request_cache_targets(None).await.expect("existing sync targets");
    assert!(!before.targets.is_empty(), "the fixture must start with a sync target");
    assert_eq!(before.targets.len(), SINGLE_ROW);
    assert_eq!(before.targets[0].provider_repository_id, cached.id);
    assert_eq!(before.targets[0].remote_repository_id, DELETED_REMOTE_REPOSITORY_ID);
    let history_before =
        store.list_pull_requests(cached.id.clone()).await.expect("existing pull request history");
    assert!(!history_before.is_empty(), "the fixture must include retained history");
    let open_filter = PrQuery::State(PrQueryState::Open);
    let view_before = store
        .list_pull_requests_matching_filter(open_filter.clone())
        .await
        .expect("existing pull request view");
    assert!(!view_before.pull_requests.is_empty(), "the fixture must appear in the active view");

    let replacement = store
        .supersede_provider_repository_path(
            cached.clone(),
            REASSIGNED_REMOTE_REPOSITORY_ID.to_string(),
            cached.full_path.clone(),
        )
        .await
        .expect("replacement project registered");
    let after =
        store.list_pull_request_cache_targets(None).await.expect("sync targets after supersession");
    assert!(!after.targets.is_empty(), "the replacement must remain syncable");
    assert_eq!(after.targets.len(), SINGLE_ROW);
    assert_eq!(after.targets[0].provider_repository_id, replacement.id);
    assert_eq!(after.targets[0].remote_repository_id, REASSIGNED_REMOTE_REPOSITORY_ID);
    assert_eq!(after.targets[0].full_path, cached.full_path);

    let listing = store
        .list_provider_repositories(cached.provider_account_id.clone())
        .await
        .expect("active repository listing");
    assert!(!listing.repositories.is_empty(), "the replacement must remain listed");
    assert_eq!(listing.repositories.len(), SINGLE_ROW);
    assert_eq!(listing.repositories[0].id, replacement.id);
    assert!(
        store.find_provider_repository(cached.id.clone()).await.expect("active lookup").is_none()
    );
    let owner = store
        .find_provider_repository_by_full_path(
            cached.provider_account_id.clone(),
            cached.full_path.clone(),
        )
        .await
        .expect("current path owner")
        .expect("replacement path owner");
    assert_eq!(owner.id, replacement.id);

    let retained = store
        .find_provider_repository_history(cached.id.clone())
        .await
        .expect("retained repository row")
        .expect("retained history row");
    assert_eq!(retained.repository.full_path, cached.full_path);
    assert!(retained.superseded);
    let stale_update =
        ProviderRepositoryRecord { full_path: OTHER_FULL_PATH.to_owned(), ..cached.clone() };
    assert!(matches!(
        store.upsert_provider_repository(stale_update).await,
        Err(shared_errors::Error::ProviderRepositoryIdentityChanged { .. })
    ));
    let retained_after = store
        .find_provider_repository_history(cached.id.clone())
        .await
        .expect("retained row after stale update")
        .expect("retained history row after stale update");
    assert_eq!(retained_after, retained);
    let history_after =
        store.list_pull_requests(cached.id.clone()).await.expect("retained pull request history");
    assert!(!history_after.is_empty(), "supersession must retain the prior pull request");
    assert_eq!(history_after, history_before);
    let view_after = store
        .list_pull_requests_matching_filter(open_filter)
        .await
        .expect("active pull request view after supersession");
    assert!(
        view_after.pull_requests.is_empty(),
        "retained history must not claim the replacement path"
    );
}

#[tokio::test]
async fn concurrent_upserts_cannot_claim_one_case_insensitive_path() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account_id = seeded_account(&store).await;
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

    let outcomes = {
        let (first_outcome, second_outcome) = tokio::join!(
            store.upsert_provider_repository(first),
            store.upsert_provider_repository(second)
        );
        [first_outcome, second_outcome]
    };
    assert_eq!(outcomes.len(), CONCURRENT_OUTCOMES);
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), CONCURRENT_SUCCESS_COUNT);
    assert_eq!(
        outcomes.iter().filter(|outcome| outcome.is_err()).count(),
        CONCURRENT_FAILURE_COUNT
    );

    let stored = stored_full_paths(&store, &account_id).await;
    assert_eq!(stored.len(), CONCURRENT_SUCCESS_COUNT);
    assert!(
        stored[0].eq_ignore_ascii_case(CONCURRENT_PATH_FIRST)
            || stored[0].eq_ignore_ascii_case(CONCURRENT_PATH_SECOND)
    );
}

const RENAMED_FULL_PATH: &str = "exploshot/renamed-repo";

#[tokio::test]
async fn rename_rewrites_the_path_of_the_row_named_by_remote_id() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account_id = seeded_account(&store).await;
    let recorded = provider_repository();
    store.upsert_provider_repository(recorded.clone()).await.expect("repository written");
    let population = stored_full_paths(&store, &account_id).await;
    assert_eq!(population.len(), SINGLE_ROW);

    let renamed = store
        .rename_provider_repository(
            account_id.clone(),
            recorded.remote_repository_id.clone(),
            RENAMED_FULL_PATH.to_string(),
        )
        .await
        .expect("rename applied");

    assert_eq!(renamed.id, recorded.id);
    assert_eq!(renamed.full_path, RENAMED_FULL_PATH);
    assert_eq!(renamed.display_name, RENAMED_FULL_PATH);
    assert_eq!(stored_full_paths(&store, &account_id).await, vec![RENAMED_FULL_PATH]);
}

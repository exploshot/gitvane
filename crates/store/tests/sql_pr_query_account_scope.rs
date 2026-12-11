// see NGG-338

use shared_types::{PrQuery, PrQueryState};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord,
    PullRequestState, RecordId, SqlStore, StoredDeployment, StoredProviderKind,
};

use crate::sql_support::{
    PROVIDER_ACCOUNT_ID_SEED, PROVIDER_REPOSITORY_ID_SEED, open_store, provider_account,
    provider_repository, pull_request, scratch, seeded_id, seeded_oid,
};

const SECOND_ACCOUNT_ID_SEED: &str = "c4";
const SECOND_PROVIDER_REPOSITORY_ID_SEED: &str = "d6";
const SECOND_REMOTE_ACCOUNT_ID: &str = "9832";
const SECOND_REMOTE_REPOSITORY_ID: &str = "99010";
const SECOND_ACCOUNT_HOST: &str = "github.com";
const SECOND_REPOSITORY_DISPLAY_NAME: &str = "exploshot/second-account";
const SECOND_ACCOUNT_CREDENTIAL: &str = "keychain:github.com/second-account";
const SECOND_ACCOUNT_LOGIN: &str = "hubot";
const FIRST_PR_ID_SEED: &str = "e5";
const SECOND_PR_ID_SEED: &str = "e6";
const FIRST_PR_NUMBER: i32 = 22;
const SECOND_PR_NUMBER: i32 = 41;
const NO_ROWS: usize = 0;
const ONE_ROW: usize = 1;
const TWO_ROWS: usize = 2;
const NO_MATCHES: i64 = 0;

fn second_account() -> ProviderAccountRecord {
    ProviderAccountRecord {
        id: seeded_id(SECOND_ACCOUNT_ID_SEED),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: store::ProviderHost::parse(SECOND_ACCOUNT_HOST).expect("fixture provider host"),
        origin: format!("https://{}:443", SECOND_ACCOUNT_HOST),
        remote_account_id: SECOND_REMOTE_ACCOUNT_ID.to_string(),
        credential_reference: CredentialReference::parse(SECOND_ACCOUNT_CREDENTIAL)
            .expect("second account credential reference"),
        login: Some(SECOND_ACCOUNT_LOGIN.to_string()),
    }
}

fn second_provider_repository() -> ProviderRepositoryRecord {
    ProviderRepositoryRecord {
        id: seeded_id(SECOND_PROVIDER_REPOSITORY_ID_SEED),
        provider_account_id: seeded_id(SECOND_ACCOUNT_ID_SEED),
        remote_repository_id: SECOND_REMOTE_REPOSITORY_ID.to_string(),
        display_name: SECOND_REPOSITORY_DISPLAY_NAME.to_string(),
        full_path: SECOND_REPOSITORY_DISPLAY_NAME.to_string(),
    }
}

fn pull_request_for(id_seed: &str, number: i32, repository_id: &RecordId) -> PullRequestRecord {
    let mut record = pull_request(&seeded_oid("aa"));
    record.id = seeded_id(id_seed);
    record.provider_repository_id = repository_id.clone();
    record.remote_pull_request_id = format!("pr-{id_seed}");
    record.number = number;
    record.title = format!("pull request {number}");
    record.state = PullRequestState::Open;
    record
}

async fn seed_two_accounts_with_one_pull_request_each(store: &SqlStore) -> (RecordId, RecordId) {
    store.upsert_provider_account(provider_account()).await.expect("first account written");
    store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("first provider repository written");
    store.upsert_provider_account(second_account()).await.expect("second account written");
    store
        .upsert_provider_repository(second_provider_repository())
        .await
        .expect("second provider repository written");

    let first_account_id = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    let second_account_id = seeded_id(SECOND_ACCOUNT_ID_SEED);

    let first_pull_request = pull_request_for(
        FIRST_PR_ID_SEED,
        FIRST_PR_NUMBER,
        &seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    );
    let second_pull_request = pull_request_for(
        SECOND_PR_ID_SEED,
        SECOND_PR_NUMBER,
        &seeded_id(SECOND_PROVIDER_REPOSITORY_ID_SEED),
    );
    store.upsert_pull_request(first_pull_request).await.expect("first pull request written");
    store.upsert_pull_request(second_pull_request).await.expect("second pull request written");

    (first_account_id, second_account_id)
}

async fn seeded_pull_request_population(store: &SqlStore) -> usize {
    let first = store
        .list_pull_requests(seeded_id(PROVIDER_REPOSITORY_ID_SEED))
        .await
        .expect("first repository pull requests");
    let second = store
        .list_pull_requests(seeded_id(SECOND_PROVIDER_REPOSITORY_ID_SEED))
        .await
        .expect("second repository pull requests");
    first.len() + second.len()
}

#[tokio::test]
async fn a_multi_account_scope_returns_rows_from_every_listed_account() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (first_account_id, second_account_id) =
        seed_two_accounts_with_one_pull_request_each(&store).await;

    let population = seeded_pull_request_population(&store).await;
    assert_eq!(population, TWO_ROWS);

    let result = store
        .list_pull_requests_matching_filter_for_accounts(
            vec![first_account_id, second_account_id],
            PrQuery::State(PrQueryState::Open),
        )
        .await
        .expect("multi account matches");

    assert!(!result.truncated);
    assert_eq!(result.pull_requests.len(), TWO_ROWS);
    let numbers: Vec<i32> = result.pull_requests.iter().map(|row| row.number).collect();
    assert!(numbers.contains(&FIRST_PR_NUMBER));
    assert!(numbers.contains(&SECOND_PR_NUMBER));

    let count = store
        .count_pull_requests_matching_filter_for_accounts(
            vec![seeded_id(PROVIDER_ACCOUNT_ID_SEED), seeded_id(SECOND_ACCOUNT_ID_SEED)],
            PrQuery::State(PrQueryState::Open),
        )
        .await
        .expect("multi account count");
    assert_eq!(count.matched, i64::try_from(TWO_ROWS).expect("two rows as i64"));
    assert!(!count.truncated);
}

#[tokio::test]
async fn a_single_element_account_scope_matches_the_pre_change_single_account_behaviour() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (first_account_id, _second_account_id) =
        seed_two_accounts_with_one_pull_request_each(&store).await;

    let population = seeded_pull_request_population(&store).await;
    assert_eq!(population, TWO_ROWS);

    let result = store
        .list_pull_requests_matching_filter_for_accounts(
            vec![first_account_id.clone()],
            PrQuery::State(PrQueryState::Open),
        )
        .await
        .expect("single account matches");

    assert!(!result.truncated);
    assert_eq!(result.pull_requests.len(), ONE_ROW);
    assert_eq!(result.pull_requests[0].number, FIRST_PR_NUMBER);

    let count = store
        .count_pull_requests_matching_filter_for_accounts(
            vec![first_account_id],
            PrQuery::State(PrQueryState::Open),
        )
        .await
        .expect("single account count");
    assert_eq!(count.matched, i64::try_from(ONE_ROW).expect("one row as i64"));
    assert!(!count.truncated);
}

#[tokio::test]
async fn an_empty_account_scope_matches_no_rows_rather_than_falling_back_to_unscoped() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_two_accounts_with_one_pull_request_each(&store).await;

    let population = seeded_pull_request_population(&store).await;
    assert_eq!(population, TWO_ROWS);

    let unscoped = store
        .list_pull_requests_matching_filter(PrQuery::State(PrQueryState::Open))
        .await
        .expect("unscoped matches");
    assert_eq!(unscoped.pull_requests.len(), TWO_ROWS);

    let result = store
        .list_pull_requests_matching_filter_for_accounts(
            Vec::new(),
            PrQuery::State(PrQueryState::Open),
        )
        .await
        .expect("empty scope matches");
    assert!(!result.truncated);
    assert_eq!(result.pull_requests.len(), NO_ROWS);

    let count = store
        .count_pull_requests_matching_filter_for_accounts(
            Vec::new(),
            PrQuery::State(PrQueryState::Open),
        )
        .await
        .expect("empty scope count");
    assert_eq!(count.matched, NO_MATCHES);
    assert!(!count.truncated);
}

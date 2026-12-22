#[path = "support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

// see NGG-339

use shared_errors::Error;
use shared_types::PrQuery;
use store::{
    CommitOid, PullRequestObservation, PullRequestPage, PullRequestRecord, PullRequestReviewer,
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, PullRequestSyncScope,
    SqlStore,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_ACCOUNT_LOGIN, PROVIDER_REPOSITORY_ID_SEED,
    open_store, provider_account, provider_repository, scratch, seeded_id, seeded_oid,
};

const ACCOUNT_LOGIN: &str = PROVIDER_ACCOUNT_LOGIN;
const OTHER_LOGIN: &str = "hubot";
const HEAD_SEED: &str = "aa";
const TIME_STEP_SECONDS: i64 = 10;
const REQUESTED_NUMBER: i32 = 1;
const AUTHOR_ONLY_NUMBER: i32 = 2;
const TEAM_ONLY_NUMBER: i32 = 3;
const APPROVED_NUMBER: i32 = 4;
const PENDING_NUMBER: i32 = 5;
const SEEDED_POPULATION: usize = 5;
const MATCHING_POPULATION: usize = 2;
const PATH_SHAPED_LOGIN: &str = "../etc/passwd";
async fn seed_provider(store: &SqlStore) {
    store.upsert_provider_account(provider_account()).await.expect("account written");
    store
        .seed_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
}

fn scope() -> PullRequestSyncScope {
    PullRequestSyncScope {
        provider_account_id: seeded_id(PROVIDER_ACCOUNT_ID_SEED),
        provider_repository_id: seeded_id(PROVIDER_REPOSITORY_ID_SEED),
    }
}

fn reviewer(
    login: &str,
    kind: PullRequestReviewerKind,
    state: PullRequestReviewerState,
) -> PullRequestReviewer {
    PullRequestReviewer { login: login.to_string(), kind, state }
}

fn observation(
    number: i32,
    head: &CommitOid,
    author: Option<&str>,
    reviewers: Option<Vec<PullRequestReviewer>>,
) -> PullRequestObservation {
    PullRequestObservation {
        remote_pull_request_id: format!("pr-{number}"),
        number,
        title: format!("pull request {number}"),
        state: PullRequestState::Open,
        head_oid: head.clone(),
        base_oid: None,
        author: author.map(str::to_string),
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers,
        facts: Default::default(),

        display: Default::default(),
    }
}

async fn ingest(
    store: &SqlStore,
    generation: i64,
    items: Vec<PullRequestObservation>,
) -> store::PullRequestPageOutcome {
    let started_at = BASE_TIMESTAMP + generation * TIME_STEP_SECONDS;
    let state = store.begin_pull_request_refresh(scope(), started_at).await.expect("refresh begun");
    assert_eq!(state.generation, generation);

    let page = PullRequestPage {
        scope: scope(),
        generation,
        expected_revision: 0,
        items,
        next_cursor: None,
        observed_at: started_at + 1,
    };
    store.ingest_pull_request_page(page).await.expect("page ingested")
}

async fn record_for(store: &SqlStore, number: i32) -> PullRequestRecord {
    store
        .list_pull_requests(seeded_id(PROVIDER_REPOSITORY_ID_SEED))
        .await
        .expect("pull requests listed")
        .into_iter()
        .find(|record| record.number == number)
        .expect("pull request for number")
}

async fn matching_numbers(store: &SqlStore, login: &str) -> Vec<i32> {
    let mut numbers: Vec<i32> = store
        .list_pull_requests_matching_filter(PrQuery::ReviewRequested(login.to_string()))
        .await
        .expect("review requested filter")
        .pull_requests
        .into_iter()
        .map(|record| record.number)
        .collect();
    numbers.sort_unstable();
    numbers
}

#[tokio::test]
async fn review_requested_matches_only_outstanding_requests_whose_reviewer_set_names_the_login() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let head = seeded_oid(HEAD_SEED);

    let outcome = ingest(
        &store,
        1,
        vec![
            observation(
                REQUESTED_NUMBER,
                &head,
                Some(OTHER_LOGIN),
                Some(vec![reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                )]),
            ),
            observation(
                AUTHOR_ONLY_NUMBER,
                &head,
                Some(ACCOUNT_LOGIN),
                Some(vec![reviewer(
                    OTHER_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                )]),
            ),
            observation(
                TEAM_ONLY_NUMBER,
                &head,
                Some(OTHER_LOGIN),
                Some(vec![reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::Team,
                    PullRequestReviewerState::Requested,
                )]),
            ),
            observation(
                APPROVED_NUMBER,
                &head,
                Some(OTHER_LOGIN),
                Some(vec![reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Approved,
                )]),
            ),
            observation(
                PENDING_NUMBER,
                &head,
                Some(OTHER_LOGIN),
                Some(vec![reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Pending,
                )]),
            ),
        ],
    )
    .await;
    assert_eq!(outcome.inserted, SEEDED_POPULATION);
    assert_eq!(outcome.reviewer_replacement.inserted, SEEDED_POPULATION);
    assert_eq!(outcome.reviewer_replacement.removed, 0);

    let population = store
        .list_pull_requests(seeded_id(PROVIDER_REPOSITORY_ID_SEED))
        .await
        .expect("pull requests listed");
    assert_eq!(population.len(), SEEDED_POPULATION);

    let matched = matching_numbers(&store, ACCOUNT_LOGIN).await;
    assert_eq!(matched.len(), MATCHING_POPULATION);
    assert_eq!(matched, vec![REQUESTED_NUMBER, PENDING_NUMBER]);
    assert!(
        !matched.contains(&APPROVED_NUMBER),
        "an answered review must not read as an outstanding request"
    );

    let author_only = record_for(&store, AUTHOR_ONLY_NUMBER).await;
    assert_eq!(author_only.author.as_deref(), Some(ACCOUNT_LOGIN));
    assert!(!matched.contains(&AUTHOR_ONLY_NUMBER), "an author must not match a reviewer request");
    assert!(
        !matched.contains(&TEAM_ONLY_NUMBER),
        "a team-routed request must not match a user login"
    );

    assert_eq!(record_for(&store, TEAM_ONLY_NUMBER).await.number, TEAM_ONLY_NUMBER);
}

// see NGG-339: an absent reviewer field means the provider said nothing, which
// is not the same claim as an empty set and must not clear the cache.
#[tokio::test]
async fn a_page_without_a_reviewer_field_keeps_the_cached_set_and_an_empty_set_clears_it() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let head = seeded_oid(HEAD_SEED);

    ingest(
        &store,
        1,
        vec![observation(
            REQUESTED_NUMBER,
            &head,
            None,
            Some(vec![reviewer(
                ACCOUNT_LOGIN,
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )]),
        )],
    )
    .await;
    let seeded = matching_numbers(&store, ACCOUNT_LOGIN).await;
    assert_eq!(seeded, vec![REQUESTED_NUMBER]);

    let silent = ingest(&store, 2, vec![observation(REQUESTED_NUMBER, &head, None, None)]).await;
    assert_eq!(silent.reviewer_replacement.removed, 0);
    assert_eq!(silent.reviewer_replacement.inserted, 0);
    let retained = matching_numbers(&store, ACCOUNT_LOGIN).await;
    assert_eq!(retained, seeded);

    let cleared =
        ingest(&store, 3, vec![observation(REQUESTED_NUMBER, &head, None, Some(Vec::new()))]).await;
    assert_eq!(cleared.reviewer_replacement.removed, retained.len());
    assert_eq!(cleared.reviewer_replacement.inserted, 0);
    let emptied = matching_numbers(&store, ACCOUNT_LOGIN).await;
    assert!(
        emptied.is_empty(),
        "an explicitly empty reviewer set must clear every row, found {emptied:?}"
    );
}

#[tokio::test]
async fn a_reviewer_login_shaped_like_a_path_is_rejected_before_it_is_persisted() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let head = seeded_oid(HEAD_SEED);

    let started_at = BASE_TIMESTAMP;
    store.begin_pull_request_refresh(scope(), started_at).await.expect("refresh begun");
    let page = PullRequestPage {
        scope: scope(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation(
            REQUESTED_NUMBER,
            &head,
            None,
            Some(vec![reviewer(
                PATH_SHAPED_LOGIN,
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )]),
        )],
        next_cursor: None,
        observed_at: started_at + 1,
    };

    let rejected = store.ingest_pull_request_page(page).await;
    match rejected {
        Err(Error::Validation { .. }) => (),
        other => panic!("a path-shaped reviewer login must be rejected, got {other:?}"),
    }
    let stored = store
        .list_pull_requests(seeded_id(PROVIDER_REPOSITORY_ID_SEED))
        .await
        .expect("pull requests listed");
    assert!(stored.is_empty(), "a rejected page must persist nothing, found {}", stored.len());
}

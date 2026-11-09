// see NGG-339

use std::cell::Cell;

use diesel::connection::{Instrumentation, InstrumentationEvent, set_default_instrumentation};
use shared_errors::Error;
use shared_types::{PrQuery, PrQueryState};
use store::{
    CommitOid, MAX_PULL_REQUEST_REVIEWERS, PullRequestObservation, PullRequestPage,
    PullRequestRecord, PullRequestReviewer, PullRequestReviewerKind, PullRequestReviewerState,
    PullRequestState, PullRequestSyncScope, RecordId,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_ID_SEED, PROVIDER_ACCOUNT_LOGIN, PROVIDER_REPOSITORY_ID_SEED,
    open_in, provider_account, provider_repository, scratch, seeded_id, seeded_oid,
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
const PRESET_SEEDED_POPULATION: usize = 2;
const MIXED_CASE_ACCOUNT_LOGIN: &str = "OctoCat";
const MIXED_PAGE_ITEMS: usize = 5;
const CHUNKED_REVIEWER_NUMBER: i32 = 6;
const REVIEWER_INSERT_CHUNK_ROWS: usize = 200;
const REVIEWERS_ACROSS_CHUNKS: usize = REVIEWER_INSERT_CHUNK_ROWS + 1;
const REVIEWER_INSERT_TABLE: &str = "pull_request_reviewer";

thread_local! {
    static REVIEWER_INSERT_QUERIES: Cell<usize> = const { Cell::new(0) };
}

fn count_reviewer_insert_queries() -> Option<Box<dyn Instrumentation>> {
    Some(Box::new(|event: InstrumentationEvent<'_>| {
        if let InstrumentationEvent::StartQuery { query, .. } = event {
            let sql = query.to_string();
            if sql.starts_with("INSERT") && sql.contains(REVIEWER_INSERT_TABLE) {
                REVIEWER_INSERT_QUERIES.with(|count| count.set(count.get() + 1));
            }
        }
    }))
}

fn seed_provider(connection: &mut diesel::SqliteConnection) {
    store::upsert_provider_account(connection, &provider_account()).expect("account written");
    store::upsert_provider_repository(connection, &provider_repository())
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

fn chunk_reviewers(start: usize, count: usize) -> Vec<PullRequestReviewer> {
    (start..start + count)
        .map(|index| {
            reviewer(
                &format!("chunk-reviewer-{index:03}"),
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )
        })
        .collect()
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

fn ingest(
    connection: &mut diesel::SqliteConnection,
    generation: i64,
    items: Vec<PullRequestObservation>,
) -> store::PullRequestPageOutcome {
    let started_at = BASE_TIMESTAMP + generation * TIME_STEP_SECONDS;
    let state =
        store::begin_pull_request_refresh(connection, &scope(), started_at).expect("refresh begun");
    assert_eq!(state.generation, generation);

    let page = PullRequestPage {
        scope: scope(),
        generation,
        expected_revision: 0,
        items,
        next_cursor: None,
        observed_at: started_at + 1,
    };
    store::ingest_pull_request_page(connection, &page).expect("page ingested")
}

fn record_for(connection: &mut diesel::SqliteConnection, number: i32) -> PullRequestRecord {
    store::list_pull_requests(connection, &seeded_id(PROVIDER_REPOSITORY_ID_SEED))
        .expect("pull requests listed")
        .into_iter()
        .find(|record| record.number == number)
        .expect("pull request for number")
}

fn reviewers_of(connection: &mut diesel::SqliteConnection, id: &RecordId) -> Vec<String> {
    store::list_pull_request_reviewers(connection, id)
        .expect("reviewers listed")
        .into_iter()
        .map(|entry| entry.login)
        .collect()
}

fn matching_numbers(connection: &mut diesel::SqliteConnection, login: &str) -> Vec<i32> {
    let mut numbers: Vec<i32> = store::list_pull_requests_matching_filter(
        connection,
        &PrQuery::ReviewRequested(login.to_string()),
        &store::StackBranchIndex::new(),
    )
    .expect("review requested filter")
    .pull_requests
    .into_iter()
    .map(|record| record.number)
    .collect();
    numbers.sort_unstable();
    numbers
}

#[test]
fn review_requested_matches_only_outstanding_requests_whose_reviewer_set_names_the_login() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    let outcome = ingest(
        &mut connection,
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
    );
    assert_eq!(outcome.inserted, SEEDED_POPULATION);
    assert_eq!(outcome.reviewer_replacement.inserted, SEEDED_POPULATION);
    assert_eq!(outcome.reviewer_replacement.removed, 0);

    let population =
        store::list_pull_requests(&mut connection, &seeded_id(PROVIDER_REPOSITORY_ID_SEED))
            .expect("pull requests listed");
    assert_eq!(population.len(), SEEDED_POPULATION);

    let matched = matching_numbers(&mut connection, ACCOUNT_LOGIN);
    assert_eq!(matched.len(), MATCHING_POPULATION);
    assert_eq!(matched, vec![REQUESTED_NUMBER, PENDING_NUMBER]);
    assert!(
        !matched.contains(&APPROVED_NUMBER),
        "an answered review must not read as an outstanding request"
    );

    let author_only = record_for(&mut connection, AUTHOR_ONLY_NUMBER);
    assert_eq!(author_only.author.as_deref(), Some(ACCOUNT_LOGIN));
    assert!(!matched.contains(&AUTHOR_ONLY_NUMBER), "an author must not match a reviewer request");
    assert!(
        !matched.contains(&TEAM_ONLY_NUMBER),
        "a team-routed request must not match a user login"
    );

    let team_id = record_for(&mut connection, TEAM_ONLY_NUMBER).id;
    let team_reviewers = reviewers_of(&mut connection, &team_id);
    assert_eq!(team_reviewers, vec![ACCOUNT_LOGIN.to_string()]);
}

// see NGG-339: the provider response owns the whole reviewer set, so a shrunk
// set must delete the rows it dropped rather than leaving a phantom request.
#[test]
fn a_shrunk_reviewer_set_leaves_no_stale_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    let first = ingest(
        &mut connection,
        1,
        vec![observation(
            REQUESTED_NUMBER,
            &head,
            Some("someone-else"),
            Some(vec![
                reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                ),
                reviewer(
                    OTHER_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                ),
            ]),
        )],
    );
    assert_eq!(first.reviewer_replacement.inserted, 2);

    let id = record_for(&mut connection, REQUESTED_NUMBER).id;
    let before = reviewers_of(&mut connection, &id);
    assert_eq!(before.len(), 2);
    assert_eq!(matching_numbers(&mut connection, ACCOUNT_LOGIN), vec![REQUESTED_NUMBER]);

    let second = ingest(
        &mut connection,
        2,
        vec![observation(
            REQUESTED_NUMBER,
            &head,
            Some("someone-else"),
            Some(vec![reviewer(
                OTHER_LOGIN,
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )]),
        )],
    );
    assert_eq!(second.reviewer_replacement.removed, before.len());
    assert_eq!(second.reviewer_replacement.inserted, 1);

    let after = reviewers_of(&mut connection, &id);
    assert_eq!(after, vec![OTHER_LOGIN.to_string()]);
    assert!(
        !after.is_empty() && !after.contains(&ACCOUNT_LOGIN.to_string()),
        "the dropped reviewer must not survive the replace: {after:?}"
    );
    assert!(matching_numbers(&mut connection, ACCOUNT_LOGIN).is_empty());
    assert_eq!(matching_numbers(&mut connection, OTHER_LOGIN), vec![REQUESTED_NUMBER]);
}

// see NGG-339: an absent reviewer field means the provider said nothing, which
// is not the same claim as an empty set and must not clear the cache.
#[test]
fn a_page_without_a_reviewer_field_keeps_the_cached_set_and_an_empty_set_clears_it() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    ingest(
        &mut connection,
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
    );
    let id = record_for(&mut connection, REQUESTED_NUMBER).id;
    let seeded = reviewers_of(&mut connection, &id);
    assert_eq!(seeded, vec![ACCOUNT_LOGIN.to_string()]);

    let silent = ingest(&mut connection, 2, vec![observation(REQUESTED_NUMBER, &head, None, None)]);
    assert_eq!(silent.reviewer_replacement.removed, 0);
    assert_eq!(silent.reviewer_replacement.inserted, 0);
    let retained = reviewers_of(&mut connection, &id);
    assert_eq!(retained, seeded);

    let cleared = ingest(
        &mut connection,
        3,
        vec![observation(REQUESTED_NUMBER, &head, None, Some(Vec::new()))],
    );
    assert_eq!(cleared.reviewer_replacement.removed, retained.len());
    assert_eq!(cleared.reviewer_replacement.inserted, 0);
    let emptied = reviewers_of(&mut connection, &id);
    assert!(
        emptied.is_empty(),
        "an explicitly empty reviewer set must clear every row, found {emptied:?}"
    );
    assert!(matching_numbers(&mut connection, ACCOUNT_LOGIN).is_empty());
}

#[test]
fn multi_item_page_replaces_only_present_reviewer_sets() {
    set_default_instrumentation(count_reviewer_insert_queries)
        .expect("install reviewer insert query counter");
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    ingest(
        &mut connection,
        1,
        vec![
            observation(
                REQUESTED_NUMBER,
                &head,
                None,
                Some(vec![reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                )]),
            ),
            observation(
                AUTHOR_ONLY_NUMBER,
                &head,
                None,
                Some(vec![reviewer(
                    OTHER_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                )]),
            ),
        ],
    );
    let first_id = record_for(&mut connection, REQUESTED_NUMBER).id;
    let second_id = record_for(&mut connection, AUTHOR_ONLY_NUMBER).id;

    let page_items = vec![
        observation(
            REQUESTED_NUMBER,
            &head,
            None,
            Some(chunk_reviewers(0, MAX_PULL_REQUEST_REVIEWERS)),
        ),
        observation(AUTHOR_ONLY_NUMBER, &head, None, None),
        observation(
            TEAM_ONLY_NUMBER,
            &head,
            None,
            Some(chunk_reviewers(MAX_PULL_REQUEST_REVIEWERS, MAX_PULL_REQUEST_REVIEWERS)),
        ),
        observation(APPROVED_NUMBER, &head, None, Some(Vec::new())),
        observation(
            CHUNKED_REVIEWER_NUMBER,
            &head,
            None,
            Some(chunk_reviewers(REVIEWERS_ACROSS_CHUNKS - 1, 1)),
        ),
    ];
    assert_eq!(page_items.len(), MIXED_PAGE_ITEMS);
    REVIEWER_INSERT_QUERIES.with(|count| count.set(0));
    let outcome = ingest(&mut connection, 2, page_items);

    assert_eq!(outcome.inserted, 3);
    assert_eq!(outcome.updated, 2);
    assert_eq!(outcome.reviewer_replacement.removed, 1);
    assert_eq!(outcome.reviewer_replacement.inserted, REVIEWERS_ACROSS_CHUNKS);
    assert!(outcome.reviewer_replacement.inserted > REVIEWER_INSERT_CHUNK_ROWS);
    REVIEWER_INSERT_QUERIES.with(|count| assert_eq!(count.get(), 2));
    assert_eq!(record_for(&mut connection, REQUESTED_NUMBER).id, first_id);
    assert_eq!(record_for(&mut connection, AUTHOR_ONLY_NUMBER).id, second_id);
    assert_eq!(
        store::list_pull_request_reviewers(&mut connection, &first_id)
            .expect("first reviewer set listed"),
        chunk_reviewers(0, MAX_PULL_REQUEST_REVIEWERS)
    );
    assert_eq!(reviewers_of(&mut connection, &second_id), vec![OTHER_LOGIN.to_string()]);
    let third_id = record_for(&mut connection, TEAM_ONLY_NUMBER).id;
    assert_eq!(
        store::list_pull_request_reviewers(&mut connection, &third_id)
            .expect("third reviewer set listed"),
        chunk_reviewers(MAX_PULL_REQUEST_REVIEWERS, MAX_PULL_REQUEST_REVIEWERS)
    );
    let fourth_id = record_for(&mut connection, APPROVED_NUMBER).id;
    assert!(reviewers_of(&mut connection, &fourth_id).is_empty());
    let fifth_id = record_for(&mut connection, CHUNKED_REVIEWER_NUMBER).id;
    assert_eq!(
        store::list_pull_request_reviewers(&mut connection, &fifth_id)
            .expect("fifth reviewer set listed"),
        chunk_reviewers(REVIEWERS_ACROSS_CHUNKS - 1, 1)
    );
}

#[test]
fn a_reviewer_login_shaped_like_a_path_is_rejected_before_it_is_persisted() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    let started_at = BASE_TIMESTAMP;
    store::begin_pull_request_refresh(&mut connection, &scope(), started_at)
        .expect("refresh begun");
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

    let rejected = store::ingest_pull_request_page(&mut connection, &page);
    match rejected {
        Err(Error::Validation { .. }) => (),
        other => panic!("a path-shaped reviewer login must be rejected, got {other:?}"),
    }
    let stored =
        store::list_pull_requests(&mut connection, &seeded_id(PROVIDER_REPOSITORY_ID_SEED))
            .expect("pull requests listed");
    assert!(stored.is_empty(), "a rejected page must persist nothing, found {}", stored.len());
}

#[test]
fn more_reviewers_than_the_cap_are_rejected() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    let oversized: Vec<PullRequestReviewer> = (0..=MAX_PULL_REQUEST_REVIEWERS)
        .map(|index| {
            reviewer(
                &format!("reviewer-{index}"),
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )
        })
        .collect();
    assert_eq!(oversized.len(), MAX_PULL_REQUEST_REVIEWERS + 1);

    let started_at = BASE_TIMESTAMP;
    store::begin_pull_request_refresh(&mut connection, &scope(), started_at)
        .expect("refresh begun");
    let page = PullRequestPage {
        scope: scope(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation(REQUESTED_NUMBER, &head, None, Some(oversized))],
        next_cursor: None,
        observed_at: started_at + 1,
    };

    match store::ingest_pull_request_page(&mut connection, &page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("an oversized reviewer set must be rejected, got {other:?}"),
    }
}

#[test]
fn a_duplicate_reviewer_entry_is_rejected() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);

    let started_at = BASE_TIMESTAMP;
    store::begin_pull_request_refresh(&mut connection, &scope(), started_at)
        .expect("refresh begun");
    let page = PullRequestPage {
        scope: scope(),
        generation: 1,
        expected_revision: 0,
        items: vec![observation(
            REQUESTED_NUMBER,
            &head,
            None,
            Some(vec![
                reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Requested,
                ),
                reviewer(
                    ACCOUNT_LOGIN,
                    PullRequestReviewerKind::User,
                    PullRequestReviewerState::Approved,
                ),
            ]),
        )],
        next_cursor: None,
        observed_at: started_at + 1,
    };

    match store::ingest_pull_request_page(&mut connection, &page) {
        Err(Error::Validation { .. }) => (),
        other => panic!("a duplicated reviewer must be rejected, got {other:?}"),
    }
}

// see NGG-339: the seeded preset names the account login, so an outstanding
// request for that login has to match through the stored filter.
#[test]
fn the_seeded_review_requested_preset_matches_a_request_for_the_account_login() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);
    let account = provider_account();
    assert_eq!(account.login.as_deref(), Some(ACCOUNT_LOGIN));

    let outcome = ingest(
        &mut connection,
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
        ],
    );
    assert_eq!(outcome.inserted, PRESET_SEEDED_POPULATION);

    let population =
        store::list_pull_requests(&mut connection, &seeded_id(PROVIDER_REPOSITORY_ID_SEED))
            .expect("pull requests listed");
    assert_eq!(population.len(), PRESET_SEEDED_POPULATION);

    let seeded = store::seed_default_presets(&mut connection, &account).expect("presets seeded");
    assert_eq!(seeded.seeded.len(), store::DEFAULT_PRESET_COUNT);

    let review_id =
        store::preset_id(&account.id, store::PRESET_REVIEW_REQUESTED_SLOT).expect("preset id");
    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("saved views loaded");
    let review = loaded
        .views
        .iter()
        .find(|view| view.id == review_id)
        .expect("review requested preset loads");
    assert_eq!(
        review.filter,
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::ReviewRequested(store::CURRENT_ACCOUNT_IDENTITY.to_string()),
        ])
    );

    let matched = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &review_id,
        &store::StackBranchIndex::new(),
    )
    .expect("preset matched");
    let numbers: Vec<i32> = matched.pull_requests.iter().map(|record| record.number).collect();
    assert_eq!(numbers, vec![REQUESTED_NUMBER]);
}

// see NGG-362
#[test]
fn a_case_different_reviewer_login_still_matches_the_review_requested_preset() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);
    let account = provider_account();
    assert_eq!(account.login.as_deref(), Some(ACCOUNT_LOGIN));

    let mixed_case_login = MIXED_CASE_ACCOUNT_LOGIN;
    let outcome = ingest(
        &mut connection,
        1,
        vec![observation(
            REQUESTED_NUMBER,
            &head,
            Some(OTHER_LOGIN),
            Some(vec![reviewer(
                mixed_case_login,
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )]),
        )],
    );
    assert_eq!(outcome.inserted, 1);

    let seeded = store::seed_default_presets(&mut connection, &account).expect("presets seeded");
    assert_eq!(seeded.seeded.len(), store::DEFAULT_PRESET_COUNT);

    let review_id =
        store::preset_id(&account.id, store::PRESET_REVIEW_REQUESTED_SLOT).expect("preset id");

    let matched = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &review_id,
        &store::StackBranchIndex::new(),
    )
    .expect("preset matched");
    let numbers: Vec<i32> = matched.pull_requests.iter().map(|record| record.number).collect();
    assert_eq!(numbers, vec![REQUESTED_NUMBER]);
}

// see NGG-362
#[test]
fn a_mixed_case_login_in_the_filter_matches_the_folded_reviewer_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let head = seeded_oid(HEAD_SEED);
    let outcome = ingest(
        &mut connection,
        1,
        vec![observation(
            REQUESTED_NUMBER,
            &head,
            Some(OTHER_LOGIN),
            Some(vec![reviewer(
                MIXED_CASE_ACCOUNT_LOGIN,
                PullRequestReviewerKind::User,
                PullRequestReviewerState::Requested,
            )]),
        )],
    );
    assert_eq!(outcome.inserted, 1);
    let recorded = record_for(&mut connection, REQUESTED_NUMBER).id;
    assert_eq!(reviewers_of(&mut connection, &recorded), vec![ACCOUNT_LOGIN.to_string()]);

    assert_eq!(matching_numbers(&mut connection, MIXED_CASE_ACCOUNT_LOGIN), vec![REQUESTED_NUMBER]);
    assert_eq!(matching_numbers(&mut connection, ACCOUNT_LOGIN), vec![REQUESTED_NUMBER]);
}

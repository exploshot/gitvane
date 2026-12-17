// see NGG-236

use shared_errors::{Error, SavedPrViewRejection};
use shared_types::{PrQuery, PrQueryRange, PrQueryReview, PrQueryState};
use store::{
    CURRENT_ACCOUNT_IDENTITY, DEFAULT_PRESET_COUNT, MAX_LABEL_BYTES, PRESET_ASSIGNED_TO_ME_NAME,
    PRESET_ASSIGNED_TO_ME_SLOT, PRESET_FAILING_CI_NAME, PRESET_FAILING_CI_SLOT, PRESET_ID_PREFIX,
    PRESET_REVIEW_REQUESTED_SLOT, PRESET_STACKED_ON_MY_BRANCHES_SLOT, PULL_REQUEST_LIST_LIMIT,
    PresetSeedOutcome, ProviderAccountRecord, ProviderRepositoryRecord, PullRequestObservation,
    PullRequestPage, PullRequestRecord, PullRequestReviewDecision, PullRequestReviewer,
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, PullRequestSyncScope,
    RecordId, SAVED_PR_VIEW_LIST_LIMIT, SAVED_VIEW_FILTER_MAX_CLAUSES, SAVED_VIEW_FILTER_MAX_DEPTH,
    SAVED_VIEW_FILTER_MAX_TEXT_BYTES, SavedViewFilter, SqlStore, parse_persisted_filter, preset_id,
};

use crate::sql_support::{
    BASE_TIMESTAMP, open_store, provider_account, provider_repository, pull_request, repository,
    saved_pr_view, scratch, seeded_id, seeded_oid, stack, stack_node,
};

const FIRST_REPOSITORY_SEED: &str = "d4";
const SECOND_REPOSITORY_SEED: &str = "d5";
const SECOND_REMOTE_REPOSITORY_ID: &str = "99002";
const SECOND_REPOSITORY_DISPLAY_NAME: &str = "exploshot/other";
const THIRD_REPOSITORY_SEED: &str = "d6";
const THIRD_REMOTE_REPOSITORY_ID: &str = "99003";
const THIRD_REPOSITORY_DISPLAY_NAME: &str = "exploshot/unlisted";
const MATCHING_REPOSITORY_PATTERN: &str = "exploshot/";
const NARROWED_REPOSITORY_PATTERN: &str = "exploshot/other";
const OTHER_ACCOUNT_SEED: &str = "e2";
const OTHER_REMOTE_ACCOUNT_ID: &str = "other-account";
const ONE_ROW: usize = 1;
const LOWER_ID_SEED: &str = "87";
const HIGHER_ID_SEED: &str = "88";
const TIED_NUMBER: i32 = 7;
const RENAMED_PRESET_NAME: &str = "Renamed Failing CI";
const RENAMED_PRESET_SORT_ORDER: i32 = 9;
const REVIEW_OBSERVED_OFFSET: i64 = 1;

async fn seed_provider(store: &SqlStore) {
    store.upsert_provider_account(provider_account()).await.expect("provider account written");
    store
        .upsert_provider_repository(provider_repository())
        .await
        .expect("provider repository written");
}

async fn seed_two_accounts(store: &SqlStore) -> (ProviderAccountRecord, ProviderAccountRecord) {
    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id(OTHER_ACCOUNT_SEED);
    account2.remote_account_id = OTHER_REMOTE_ACCOUNT_ID.to_string();
    store.upsert_provider_account(account1.clone()).await.expect("account1");
    store.upsert_provider_account(account2.clone()).await.expect("account2");
    (account1, account2)
}

async fn owned_view_count(store: &SqlStore, account_id: &RecordId) -> usize {
    let owned = store
        .load_saved_pr_views_owned_by_account(account_id.clone())
        .await
        .expect("owned views listed");
    owned.views.len() + owned.rejected.len()
}

fn second_repository() -> ProviderRepositoryRecord {
    let mut record = provider_repository();
    record.id = seeded_id(SECOND_REPOSITORY_SEED);
    record.remote_repository_id = SECOND_REMOTE_REPOSITORY_ID.to_string();
    record.display_name = SECOND_REPOSITORY_DISPLAY_NAME.to_string();
    record.full_path = SECOND_REPOSITORY_DISPLAY_NAME.to_string();
    record
}

fn third_repository() -> ProviderRepositoryRecord {
    let mut record = provider_repository();
    record.id = seeded_id(THIRD_REPOSITORY_SEED);
    record.remote_repository_id = THIRD_REMOTE_REPOSITORY_ID.to_string();
    record.display_name = THIRD_REPOSITORY_DISPLAY_NAME.to_string();
    record.full_path = THIRD_REPOSITORY_DISPLAY_NAME.to_string();
    record
}

fn pull_request_for(
    id_seed: &str,
    number: i32,
    author: Option<&str>,
    labels: Option<&[&str]>,
    state: PullRequestState,
    repository_id: &RecordId,
) -> PullRequestRecord {
    let mut record = pull_request(&seeded_oid("aa"));
    record.id = seeded_id(id_seed);
    record.provider_repository_id = repository_id.clone();
    record.remote_pull_request_id = format!("pr-{id_seed}");
    record.number = number;
    record.title = format!("pull request {number}");
    record.state = state;
    record.author = author.map(str::to_string);
    record.labels = labels.map(|values| values.iter().map(|value| value.to_string()).collect());
    record
}

async fn write(store: &SqlStore, record: &PullRequestRecord) {
    store.upsert_pull_request(record.clone()).await.expect("pull request written");
}

async fn matching(store: &SqlStore, filter: &PrQuery) -> Vec<PullRequestRecord> {
    store
        .list_pull_requests_matching_filter(filter.clone())
        .await
        .expect("filtered pull requests")
        .pull_requests
}

async fn population(store: &SqlStore, repository_id: &RecordId) -> usize {
    store.list_pull_requests(repository_id.clone()).await.expect("population").len()
}

async fn population_exceeds_list_limit(store: &SqlStore, repository_id: &RecordId) -> bool {
    let overflow = format!("list exceeds {PULL_REQUEST_LIST_LIMIT} records");
    matches!(
        store.list_pull_requests(repository_id.clone()).await,
        Err(Error::Store { detail, .. }) if detail == overflow
    )
}

async fn seed_many(store: &SqlStore, repository_id: &RecordId, count: usize) {
    let head = seeded_oid("aa");
    for index in 1..=count {
        let mut record = pull_request(&head);
        record.id = RecordId::parse(&format!("{index:032x}")).expect("record id");
        record.provider_repository_id = repository_id.clone();
        record.remote_pull_request_id = format!("pr-{index}");
        record.number = i32::try_from(index).expect("number");
        record.title = format!("pull request {index}");
        write(store, &record).await;
    }
}

async fn seed_presets(store: &SqlStore, account: &ProviderAccountRecord, seeded_at: i64) -> usize {
    match store.seed_default_presets_once(account.clone(), seeded_at).await.expect("presets seeded")
    {
        PresetSeedOutcome::Performed(seed) => seed.seeded.len(),
        other => panic!("default presets must be seeded for a fresh account, got {other:?}"),
    }
}

async fn request_review(store: &SqlStore, record: &PullRequestRecord, login: &str) {
    let scope = PullRequestSyncScope {
        provider_account_id: provider_account().id,
        provider_repository_id: record.provider_repository_id.clone(),
    };
    let state = store
        .begin_pull_request_refresh(scope.clone(), BASE_TIMESTAMP)
        .await
        .expect("refresh begun");
    let observation = PullRequestObservation {
        remote_pull_request_id: record.remote_pull_request_id.clone(),
        number: record.number,
        title: record.title.clone(),
        state: record.state,
        head_oid: record.head_oid.clone(),
        base_oid: record.base_oid.clone(),
        author: record.author.clone(),
        labels: record.labels.clone(),
        review_decision: record.review_decision,
        provider_updated_at: record.provider_updated_at,
        reviewers: Some(vec![PullRequestReviewer {
            login: login.to_string(),
            kind: PullRequestReviewerKind::User,
            state: PullRequestReviewerState::Requested,
        }]),
        facts: record.facts.clone(),
        display: record.display.clone(),
    };
    store
        .ingest_pull_request_page(PullRequestPage {
            scope,
            generation: state.generation,
            expected_revision: state.revision,
            items: vec![observation],
            next_cursor: None,
            observed_at: BASE_TIMESTAMP + REVIEW_OBSERVED_OFFSET,
        })
        .await
        .expect("reviewer page ingested");
}

#[tokio::test]
async fn an_author_predicate_matches_only_that_author() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let authors = ["alice", "bob", "carol"];
    for (index, author) in authors.into_iter().enumerate() {
        let number = i32::try_from(index).expect("index") + 1;
        let record = pull_request_for(
            &format!("{:02x}", index + 1),
            number,
            Some(author),
            None,
            PullRequestState::Open,
            &repository_id,
        );
        write(&store, &record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= authors.len());

    let matched = matching(&store, &PrQuery::Author("alice".to_string())).await;
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().and_then(|row| row.author.as_deref()), Some("alice"));
}

#[tokio::test]
async fn a_null_author_never_matches_an_author_predicate() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let authors = [Some("alice"), None, Some("bob")];
    for (index, author) in authors.into_iter().enumerate() {
        let number = i32::try_from(index).expect("index") + 1;
        let record = pull_request_for(
            &format!("{:02x}", index + 11),
            number,
            author,
            None,
            PullRequestState::Open,
            &repository_id,
        );
        write(&store, &record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= authors.len());
    assert!(all.iter().any(|row| row.author.is_none()));

    let matched = matching(&store, &PrQuery::Author("alice".to_string())).await;
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().and_then(|row| row.author.as_deref()), Some("alice"));
}

#[tokio::test]
async fn a_state_predicate_matches_only_that_state() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let states = [PullRequestState::Open, PullRequestState::Merged, PullRequestState::Closed];
    for (index, state) in states.into_iter().enumerate() {
        let number = i32::try_from(index).expect("index") + 1;
        let record = pull_request_for(
            &format!("{:02x}", index + 21),
            number,
            None,
            None,
            state,
            &repository_id,
        );
        write(&store, &record).await;
    }

    assert!(population(&store, &repository_id).await >= states.len());

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= ONE_ROW);
    assert!(all.iter().all(|row| row.state == PullRequestState::Open));

    let merged = matching(&store, &PrQuery::State(PrQueryState::Merged)).await;
    assert_eq!(merged.len(), ONE_ROW);
    assert_eq!(merged.first().map(|row| row.state), Some(PullRequestState::Merged));
}

#[tokio::test]
async fn a_label_predicate_matches_a_single_label_in_the_json_array() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first = pull_request_for(
        "31",
        1,
        None,
        Some(&["blocked", "triage"]),
        PullRequestState::Open,
        &repository_id,
    );
    let second =
        pull_request_for("32", 2, None, Some(&["other"]), PullRequestState::Open, &repository_id);
    let seeded = [&first, &second];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len());

    let matched = matching(&store, &PrQuery::Label("triage".to_string())).await;
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));

    let blocked = matching(&store, &PrQuery::Label("blocked".to_string())).await;
    assert_eq!(blocked.len(), ONE_ROW);
    assert_eq!(blocked.first().map(|row| row.number), Some(1));
}

#[tokio::test]
async fn a_label_predicate_does_not_match_a_label_that_is_only_a_substring() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first =
        pull_request_for("33", 1, None, Some(&["review"]), PullRequestState::Open, &repository_id);
    let second = pull_request_for(
        "34",
        2,
        None,
        Some(&["reviewer"]),
        PullRequestState::Open,
        &repository_id,
    );
    let seeded = [&first, &second];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len());

    let matched = matching(&store, &PrQuery::Label("review".to_string())).await;
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));
}

#[tokio::test]
async fn a_label_needle_containing_percent_is_treated_literally() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first =
        pull_request_for("35", 1, None, Some(&["bug%fix"]), PullRequestState::Open, &repository_id);
    let second =
        pull_request_for("36", 2, None, Some(&["bugXfix"]), PullRequestState::Open, &repository_id);
    let seeded = [&first, &second];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len());

    let matched = matching(&store, &PrQuery::Label("bug%fix".to_string())).await;
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));
}

#[tokio::test]
async fn a_repo_pattern_predicate_matches_by_display_name_across_repositories() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    store
        .upsert_provider_repository(second_repository())
        .await
        .expect("second provider repository written");

    let first_repository_id = seeded_id(FIRST_REPOSITORY_SEED);
    let second_repository_id = seeded_id(SECOND_REPOSITORY_SEED);
    let first = pull_request_for("37", 1, None, None, PullRequestState::Open, &first_repository_id);
    let second =
        pull_request_for("38", 2, None, None, PullRequestState::Open, &second_repository_id);
    let seeded = [&first, &second];
    for record in &seeded {
        write(&store, record).await;
    }

    let pattern = PrQuery::RepoPattern(MATCHING_REPOSITORY_PATTERN.to_string());
    let all = matching(&store, &pattern).await;
    assert!(all.len() >= seeded.len());
    assert_eq!(all.iter().map(|row| row.number).collect::<Vec<i32>>(), vec![2, 1]);

    let narrowed = PrQuery::RepoPattern(NARROWED_REPOSITORY_PATTERN.to_string());
    let matches = matching(&store, &narrowed).await;
    assert_eq!(matches.len(), ONE_ROW);
    assert_eq!(
        matches.first().map(|row| row.provider_repository_id.clone()),
        Some(second_repository_id)
    );
}

#[tokio::test]
async fn a_compound_query_combines_or_inside_and() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first = pull_request_for(
        "41",
        1,
        Some("alice"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repository_id,
    );
    let second = pull_request_for(
        "42",
        2,
        Some("bob"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repository_id,
    );
    let merged = pull_request_for(
        "43",
        3,
        Some("alice"),
        Some(&["blocked"]),
        PullRequestState::Merged,
        &repository_id,
    );
    let unlabeled = pull_request_for(
        "44",
        4,
        Some("alice"),
        Some(&["other"]),
        PullRequestState::Open,
        &repository_id,
    );
    let outsider = pull_request_for(
        "45",
        5,
        Some("carol"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repository_id,
    );
    let seeded = [&first, &second, &merged, &unlabeled, &outsider];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len() - 1);

    let filter = PrQuery::And(vec![
        PrQuery::Or(vec![PrQuery::Author("alice".to_string()), PrQuery::Author("bob".to_string())]),
        PrQuery::State(PrQueryState::Open),
        PrQuery::Label("blocked".to_string()),
    ]);
    let matched = matching(&store, &filter).await;
    assert_eq!(matched.len(), 2);
    let mut authors: Vec<&str> = matched.iter().filter_map(|row| row.author.as_deref()).collect();
    authors.sort();
    assert_eq!(authors, vec!["alice", "bob"]);
}

#[tokio::test]
async fn a_not_predicate_excludes_matching_rows() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let authors = ["alice", "bob", "carol"];
    for (index, author) in authors.into_iter().enumerate() {
        let number = i32::try_from(index).expect("index") + 1;
        let record = pull_request_for(
            &format!("{:02x}", index + 51),
            number,
            Some(author),
            None,
            PullRequestState::Open,
            &repository_id,
        );
        write(&store, &record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= authors.len());

    let filter = PrQuery::Not(Box::new(PrQuery::Author("alice".to_string())));
    let matched = matching(&store, &filter).await;
    assert_eq!(matched.len(), authors.len() - ONE_ROW);
    let mut remaining: Vec<&str> = matched.iter().filter_map(|row| row.author.as_deref()).collect();
    remaining.sort();
    assert_eq!(remaining, vec!["bob", "carol"]);
}

#[tokio::test]
async fn a_not_predicate_includes_a_null_author_row() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let authors = [Some("alice"), None, Some("bob")];
    for (index, author) in authors.into_iter().enumerate() {
        let number = i32::try_from(index).expect("index") + 1;
        let record = pull_request_for(
            &format!("{:02x}", index + 81),
            number,
            author,
            None,
            PullRequestState::Open,
            &repository_id,
        );
        write(&store, &record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= authors.len());
    assert!(all.iter().any(|row| row.author.is_none()));

    let filter = PrQuery::Not(Box::new(PrQuery::Author("alice".to_string())));
    let matched = matching(&store, &filter).await;
    assert_eq!(matched.len(), authors.len() - ONE_ROW);
    assert!(matched.iter().any(|row| row.author.is_none()));
    assert!(matched.iter().all(|row| row.author.as_deref() != Some("alice")));
}

#[tokio::test]
async fn a_not_predicate_includes_a_null_label_row() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let seeded = [
        pull_request_for("84", 1, None, Some(&["blocked"]), PullRequestState::Open, &repository_id),
        pull_request_for("85", 2, None, None, PullRequestState::Open, &repository_id),
        pull_request_for("86", 3, None, Some(&["other"]), PullRequestState::Open, &repository_id),
    ];
    for record in &seeded {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(all.len() >= seeded.len());
    assert!(all.iter().any(|row| row.labels.is_none()));

    let filter = PrQuery::Not(Box::new(PrQuery::Label("blocked".to_string())));
    let matched = matching(&store, &filter).await;
    assert_eq!(matched.len(), seeded.len() - ONE_ROW);
    assert!(matched.iter().any(|row| row.labels.is_none()));
    assert!(matched.iter().all(|row| row.number != 1));
}

#[tokio::test]
async fn results_are_ordered_by_number_descending() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let numbers = [30, 10, 20];
    for number in numbers {
        let record = pull_request_for(
            &format!("{number:02x}"),
            number,
            None,
            None,
            PullRequestState::Open,
            &repository_id,
        );
        write(&store, &record).await;
    }

    let matched = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(matched.len() >= numbers.len());
    assert_eq!(matched.iter().map(|row| row.number).collect::<Vec<i32>>(), vec![30, 20, 10]);
}

#[tokio::test]
async fn rows_with_equal_numbers_are_ordered_by_record_id_descending() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let seeded = [
        pull_request_for(
            LOWER_ID_SEED,
            TIED_NUMBER,
            None,
            None,
            PullRequestState::Open,
            &repository_id,
        ),
        pull_request_for(
            HIGHER_ID_SEED,
            TIED_NUMBER,
            None,
            None,
            PullRequestState::Open,
            &repository_id,
        ),
    ];
    for record in &seeded {
        write(&store, record).await;
    }

    let matched = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert!(matched.len() >= seeded.len());
    assert!(matched.iter().all(|row| row.number == TIED_NUMBER));
    let ordered: Vec<RecordId> = matched.iter().map(|row| row.id.clone()).collect();
    assert_eq!(ordered, vec![seeded_id(HIGHER_ID_SEED), seeded_id(LOWER_ID_SEED)]);
}

#[tokio::test]
async fn a_result_set_is_bounded_by_the_list_limit() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit");
    let seeded = limit + 1;
    seed_many(&store, &repository_id, seeded).await;

    let matched = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert_eq!(matched.len(), limit);
    assert!(matched.len() < seeded);
    assert_eq!(matched.first().map(|row| row.number), Some(i32::try_from(seeded).expect("number")));
    assert_eq!(matched.last().map(|row| row.number), Some(2));
    assert!(!matched.iter().any(|row| row.number == 1));
}

#[tokio::test]
async fn the_plain_filter_path_reports_truncation_over_the_list_limit() {
    const TRUNCATION_MARGIN: usize = 3;

    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit");
    seed_many(&store, &repository_id, limit + TRUNCATION_MARGIN).await;
    assert!(population_exceeds_list_limit(&store, &repository_id).await);

    let result = store
        .list_pull_requests_matching_filter(PrQuery::State(PrQueryState::Open))
        .await
        .expect("filtered pull requests");
    assert!(result.truncated);
    assert_eq!(result.pull_requests.len(), limit);
}

#[tokio::test]
async fn the_plain_filter_path_does_not_report_truncation_under_the_list_limit() {
    const UNDER_LIMIT_COUNT: usize = 3;

    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    seed_many(&store, &repository_id, UNDER_LIMIT_COUNT).await;
    assert_eq!(population(&store, &repository_id).await, UNDER_LIMIT_COUNT);

    let result = store
        .list_pull_requests_matching_filter(PrQuery::State(PrQueryState::Open))
        .await
        .expect("filtered pull requests");
    assert!(!result.truncated);
    assert_eq!(result.pull_requests.len(), UNDER_LIMIT_COUNT);
}

#[tokio::test]
async fn assignee_filter_matches_cached_login() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut assigned = pull_request_for("a1", 1, None, None, PullRequestState::Open, &repo.id);
    assigned.facts.assignees = Some(vec!["OctoCat".to_string()]);
    let other = pull_request_for("a2", 2, None, None, PullRequestState::Open, &repo.id);
    write(&store, &assigned).await;
    write(&store, &other).await;
    assert!(population(&store, &repo.id).await >= 2);
    let matched = matching(&store, &PrQuery::Assignee("octocat".to_string())).await;
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, assigned.id);
}

#[tokio::test]
async fn a_saved_view_round_trips_through_the_column() {
    let directory = scratch();
    let store = open_store(directory.path());
    let record = saved_pr_view(None);

    let encoded = record.filter.to_validated_json().expect("validated filter json");
    assert!(!encoded.is_empty());

    store.upsert_saved_pr_view(record.clone()).await.expect("saved view written");

    let loaded = store.load_saved_pr_views().await.expect("saved view listing");
    assert!(loaded.rejected.is_empty());
    assert_eq!(loaded.views.len(), ONE_ROW);
    assert_eq!(loaded.views.first(), Some(&record));
}

#[test]
fn the_query_and_saved_view_filter_bounds_agree() {
    assert_eq!(SAVED_VIEW_FILTER_MAX_DEPTH, 8);
    assert_eq!(SAVED_VIEW_FILTER_MAX_CLAUSES, 64);
    assert_eq!(SAVED_VIEW_FILTER_MAX_TEXT_BYTES, 4_096);
    assert_eq!(MAX_LABEL_BYTES, shared_types::PR_QUERY_MAX_LABEL_BYTES);
    assert_eq!(MAX_LABEL_BYTES, 256);
}

#[test]
fn every_saved_view_filter_variant_bridges_to_a_pr_query() {
    const SAVED_VIEW_FILTER_VARIANT_COUNT: usize = 7;
    let oid = seeded_oid("aa");
    let repo_id = seeded_id("d4");
    let cases = [
        (
            SavedViewFilter::All(vec![SavedViewFilter::StateEquals(PullRequestState::Open)]),
            PrQuery::And(vec![PrQuery::State(PrQueryState::Open)]),
        ),
        (
            SavedViewFilter::Any(vec![SavedViewFilter::StateEquals(PullRequestState::Closed)]),
            PrQuery::Or(vec![PrQuery::State(PrQueryState::Closed)]),
        ),
        (
            SavedViewFilter::Not(Box::new(SavedViewFilter::StateEquals(PullRequestState::Merged))),
            PrQuery::Not(Box::new(PrQuery::State(PrQueryState::Merged))),
        ),
        (
            SavedViewFilter::StateEquals(PullRequestState::Locked),
            PrQuery::State(PrQueryState::Locked),
        ),
        (
            SavedViewFilter::TitleContains("fix bug".to_string()),
            PrQuery::TitleContains("fix bug".to_string()),
        ),
        (
            SavedViewFilter::HeadOidEquals(oid.clone()),
            PrQuery::HeadOidEquals(oid.as_str().to_string()),
        ),
        (
            SavedViewFilter::ProviderRepositoryEquals(repo_id.clone()),
            PrQuery::RepoIdEquals(repo_id.as_str().to_string()),
        ),
    ];
    assert_eq!(cases.len(), SAVED_VIEW_FILTER_VARIANT_COUNT);
    for (filter, expected) in cases {
        let bridged = PrQuery::try_from(filter).expect("bridged query");
        assert_eq!(bridged, expected);
    }
}

#[test]
fn an_unparseable_state_predicate_is_a_validation_error() {
    let unparseable_json = r#"{"state":"bogus_state"}"#;
    match parse_persisted_filter(unparseable_json) {
        Err(shared_errors::Error::Validation { reason }) => {
            assert!(reason.contains("bogus_state"));
        }
        other => panic!("expected Validation error, got {other:?}"),
    }
}

#[test]
fn an_invalid_pr_query_text_reports_its_own_error_not_the_legacy_decode() {
    match parse_persisted_filter(r#"{"label":123}"#) {
        Err(shared_errors::Error::Validation { reason }) => {
            assert!(
                reason.contains("could not be decoded"),
                "unexpected validation reason: {reason}"
            );
        }
        other => panic!("expected Validation error, got {other:?}"),
    }
}

#[test]
fn a_nested_group_survives_the_bridge_with_its_structure_intact() {
    let oid = seeded_oid("aa");
    let nested = SavedViewFilter::All(vec![
        SavedViewFilter::Any(vec![
            SavedViewFilter::StateEquals(PullRequestState::Open),
            SavedViewFilter::TitleContains("urgent".to_string()),
        ]),
        SavedViewFilter::Not(Box::new(SavedViewFilter::HeadOidEquals(oid.clone()))),
    ]);
    let bridged = PrQuery::try_from(nested).expect("bridged query");
    let expected = PrQuery::And(vec![
        PrQuery::Or(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::TitleContains("urgent".to_string()),
        ]),
        PrQuery::Not(Box::new(PrQuery::HeadOidEquals(oid.as_str().to_string()))),
    ]);
    assert_eq!(bridged, expected);
}

#[tokio::test]
async fn a_saved_view_is_scoped_to_its_account() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (account1, account2) = seed_two_accounts(&store).await;

    let mut view = saved_pr_view(Some(&account1.id));
    view.id = seeded_id("f1");
    view.name = "Account 1 View".to_string();
    store.upsert_saved_pr_view(view.clone()).await.expect("view saved");

    let loaded1 =
        store.load_saved_pr_views_for_account(account1.id.clone()).await.expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);
    assert_eq!(loaded1.views.first(), Some(&view));

    let all_views = store.load_saved_pr_views().await.expect("all views");
    assert_eq!(all_views.views.len(), 1);

    let loaded2 =
        store.load_saved_pr_views_for_account(account2.id.clone()).await.expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 0);
}

#[tokio::test]
async fn two_accounts_may_each_have_a_view_with_the_same_name() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (account1, account2) = seed_two_accounts(&store).await;

    let shared_name = "Assigned to me";
    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = shared_name.to_string();
    store.upsert_saved_pr_view(view1.clone()).await.expect("view1 saved");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = shared_name.to_string();
    store.upsert_saved_pr_view(view2.clone()).await.expect("view2 saved");

    let loaded1 =
        store.load_saved_pr_views_for_account(account1.id.clone()).await.expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);
    assert_eq!(loaded1.views.first().map(|v| &v.id), Some(&view1.id));

    let loaded2 =
        store.load_saved_pr_views_for_account(account2.id.clone()).await.expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 1);
    assert_eq!(loaded2.views.first().map(|v| &v.id), Some(&view2.id));
}

#[tokio::test]
async fn a_view_from_another_account_is_not_returned() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (account1, account2) = seed_two_accounts(&store).await;

    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = "Account 1 Only".to_string();
    store.upsert_saved_pr_view(view1.clone()).await.expect("view1 saved");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = "Account 2 View".to_string();
    store.upsert_saved_pr_view(view2).await.expect("view2 saved");

    let loaded1 =
        store.load_saved_pr_views_for_account(account1.id.clone()).await.expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);

    let loaded2 =
        store.load_saved_pr_views_for_account(account2.id.clone()).await.expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 1);
    assert!(loaded2.views.iter().all(|v| v.id != view1.id));

    let find_result = store
        .find_saved_pr_view_for_account(account2.id.clone(), view1.id.clone())
        .await
        .expect("find query executed");
    assert_eq!(find_result, None);
}

#[tokio::test]
async fn a_saved_view_survives_a_store_reopen() {
    let directory = scratch();
    let account = provider_account();
    let view = {
        let store = open_store(directory.path());
        store.upsert_provider_account(account.clone()).await.expect("account");
        let mut view = saved_pr_view(Some(&account.id));
        view.id = seeded_id("fa");
        view.name = "Reopen Persistence".to_string();
        view.filter = PrQuery::State(PrQueryState::Open);
        view.sort_order = 42;
        store.upsert_saved_pr_view(view.clone()).await.expect("view saved");
        view
    };

    let reopened = open_store(directory.path());
    let loaded = reopened
        .find_saved_pr_view_for_account(account.id.clone(), view.id.clone())
        .await
        .expect("view query after reopen")
        .expect("view loaded after reopen");
    assert_eq!(loaded.id, view.id);
    assert_eq!(loaded.provider_account_id, view.provider_account_id);
    assert_eq!(loaded.name, view.name);
    assert_eq!(loaded.filter, view.filter);
    assert_eq!(loaded.sort_order, view.sort_order);
    assert_eq!(loaded.updated_at, view.updated_at);
}

#[tokio::test]
async fn each_default_preset_is_seeded_for_a_new_account() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let seeded = match store
        .seed_default_presets_once(account.clone(), BASE_TIMESTAMP)
        .await
        .expect("seed default presets")
    {
        PresetSeedOutcome::Performed(seed) => seed,
        other => panic!("a fresh account must seed its presets, got {other:?}"),
    };
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT);

    let expected_ids = [
        preset_id(&account.id, PRESET_ASSIGNED_TO_ME_SLOT).expect("preset 1"),
        preset_id(&account.id, PRESET_REVIEW_REQUESTED_SLOT).expect("preset 2"),
        preset_id(&account.id, PRESET_FAILING_CI_SLOT).expect("preset 3"),
        preset_id(&account.id, PRESET_STACKED_ON_MY_BRANCHES_SLOT).expect("preset 4"),
    ];
    for (index, id) in expected_ids.iter().enumerate() {
        assert_eq!(&seeded.seeded[index].id, id);
        assert_eq!(seeded.seeded[index].provider_account_id.as_ref(), Some(&account.id));
        assert!(id.as_str().starts_with(PRESET_ID_PREFIX));
    }
    assert!(seeded.skipped.is_empty());
}

#[tokio::test]
async fn each_default_preset_count_equals_its_list_length() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let account = provider_account();
    let repo = provider_repository();
    let mut assigned = pull_request_for("a1", 1, None, None, PullRequestState::Open, &repo.id);
    assigned.facts.assignees = Some(vec!["octocat".to_string()]);
    assigned.facts.ci_status = Some("failure".to_string());
    assigned.facts.has_conflict = Some(true);
    assigned.facts.is_stacked = Some(true);
    assigned.facts.additions = Some(12);
    assigned.facts.deletions = Some(3);
    assigned.facts.changes_count = Some(2);
    assigned.facts.head_ref_name = Some("my-head".to_string());
    assigned.facts.base_ref_name = Some("my-base".to_string());
    write(&store, &assigned).await;
    let mut parent =
        pull_request_for("a2", 2, Some("octocat"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("my-base".to_string());
    write(&store, &parent).await;
    request_review(&store, &assigned, "octocat").await;
    assert!(population(&store, &repo.id).await >= 2);
    assert_eq!(seed_presets(&store, &account, BASE_TIMESTAMP).await, DEFAULT_PRESET_COUNT);
    let loaded = store.load_saved_pr_views_for_account(account.id.clone()).await.expect("views");
    assert_eq!(loaded.views.len(), DEFAULT_PRESET_COUNT);
    assert!(loaded.rejected.is_empty());
    for view in loaded.views {
        let listed = store
            .list_pull_requests_matching_filter_for_accounts(
                vec![account.id.clone()],
                view.filter.clone(),
            )
            .await
            .expect("listed");
        let count = store
            .count_pull_requests_matching_filter_for_accounts(
                vec![account.id.clone()],
                view.filter.clone(),
            )
            .await
            .expect("counted");
        assert!(!listed.pull_requests.is_empty(), "default view {} has no match", view.name);
        assert_eq!(count.matched, i64::try_from(listed.pull_requests.len()).expect("length"));
        assert_eq!(count.truncated, listed.truncated);
    }
    let failing = PrQuery::And(vec![
        PrQuery::State(PrQueryState::Open),
        PrQuery::CiStatus("failure".to_string()),
    ]);
    let before = matching(&store, &failing).await;
    assert_eq!(before.len(), 1);
    assigned.facts.ci_status = None;
    assigned.facts.assignees = None;
    assigned.facts.has_conflict = None;
    assigned.facts.is_stacked = None;
    assigned.facts.additions = None;
    assigned.facts.deletions = None;
    assigned.facts.changes_count = None;
    assigned.facts.head_ref_name = None;
    assigned.facts.base_ref_name = None;
    assigned.facts.presence = shared_types::pull_request_fact_presence::PullRequestFactPresence {
        assignees: true,
        ci_status: true,
        has_conflict: true,
        is_stacked: true,
        additions: true,
        deletions: true,
        changes_count: true,
        head_ref_name: true,
        base_ref_name: true,
    };
    write(&store, &assigned).await;
    let after = matching(&store, &failing).await;
    assert_eq!(after.len(), 0);
    let stored = store
        .find_pull_request(assigned.id.clone())
        .await
        .expect("cleared pull request lookup")
        .expect("cleared pull request");
    assert_eq!(stored.facts.ci_status, None);
    let mut expected_facts = assigned.facts.clone();
    expected_facts.presence = Default::default();
    assert_eq!(stored.facts, expected_facts);
}

#[tokio::test]
async fn current_account_presets_follow_a_renamed_login_after_reconnect() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let mut account = provider_account();
    assert_eq!(seed_presets(&store, &account, BASE_TIMESTAMP).await, DEFAULT_PRESET_COUNT);
    let repo = provider_repository();
    let mut current =
        pull_request_for("b9", 1, Some("renamed-user"), None, PullRequestState::Open, &repo.id);
    current.facts.assignees = Some(vec!["renamed-user".to_string()]);
    current.facts.head_ref_name = Some("child".to_string());
    current.facts.base_ref_name = Some("parent".to_string());
    write(&store, &current).await;
    let mut parent =
        pull_request_for("ba", 2, Some("renamed-user"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("parent".to_string());
    write(&store, &parent).await;
    request_review(&store, &current, "renamed-user").await;
    assert!(population(&store, &repo.id).await >= 2);
    account.login = Some("renamed-user".to_string());
    store.upsert_provider_account(account.clone()).await.expect("renamed account");
    store.seed_default_presets_once(account.clone(), BASE_TIMESTAMP + 1).await.expect("reconnect");
    let loaded =
        store.load_saved_pr_views_for_account(account.id.clone()).await.expect("current views");
    assert_eq!(loaded.views.len(), DEFAULT_PRESET_COUNT);
    for slot in [
        PRESET_ASSIGNED_TO_ME_SLOT,
        PRESET_REVIEW_REQUESTED_SLOT,
        PRESET_STACKED_ON_MY_BRANCHES_SLOT,
    ] {
        let id = preset_id(&account.id, slot).expect("preset id");
        let view = loaded.views.iter().find(|view| view.id == id).expect("identity view");
        let matches = matching(&store, &view.filter).await;
        assert!(!matches.is_empty(), "{} did not match renamed login", view.name);
        assert!(matches.iter().any(|record| record.id == current.id));
        assert!(
            view.filter.to_validated_json().expect("filter").contains(CURRENT_ACCOUNT_IDENTITY)
        );
    }
}

#[tokio::test]
async fn failing_ci_filter_matches_cached_rollup() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut failing = pull_request_for("b1", 1, None, None, PullRequestState::Open, &repo.id);
    failing.facts.ci_status = Some("failure".to_string());
    let mut passing = pull_request_for("b2", 2, None, None, PullRequestState::Open, &repo.id);
    passing.facts.ci_status = Some("success".to_string());
    write(&store, &failing).await;
    write(&store, &passing).await;
    assert!(population(&store, &repo.id).await >= 2);
    let matched = matching(&store, &PrQuery::CiStatus("failure".to_string())).await;
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, failing.id);
}

#[tokio::test]
async fn a_saved_view_matching_more_than_the_list_limit_reports_truncation() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let account = provider_account();
    let repo = provider_repository();

    let target_count = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit") + 1;
    seed_many(&store, &repo.id, target_count).await;
    assert!(population_exceeds_list_limit(&store, &repo.id).await);

    let mut view = saved_pr_view(Some(&account.id));
    view.id = seeded_id("fb");
    view.name = "All Open PRs".to_string();
    view.filter = PrQuery::State(PrQueryState::Open);
    store.upsert_saved_pr_view(view.clone()).await.expect("view saved");

    let matches = store
        .list_pull_requests_matching_saved_view(account.id.clone(), view.id.clone())
        .await
        .expect("matched prs");
    assert_eq!(
        matches.pull_requests.len(),
        usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit")
    );
    assert!(matches.truncated);
}

#[tokio::test]
async fn a_saved_view_matching_fewer_rows_does_not_report_truncation() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let account = provider_account();
    let repo = provider_repository();

    const FEW_COUNT: usize = 5;
    seed_many(&store, &repo.id, FEW_COUNT).await;
    assert_eq!(population(&store, &repo.id).await, FEW_COUNT);

    let mut view = saved_pr_view(Some(&account.id));
    view.id = seeded_id("fc");
    view.name = "Few Open PRs".to_string();
    view.filter = PrQuery::State(PrQueryState::Open);
    store.upsert_saved_pr_view(view.clone()).await.expect("view saved");

    let matches = store
        .list_pull_requests_matching_saved_view(account.id.clone(), view.id.clone())
        .await
        .expect("matched prs");
    assert_eq!(matches.pull_requests.len(), FEW_COUNT);
    assert!(!matches.truncated);
}

#[tokio::test]
async fn unknown_facts_do_not_match_known_value_predicates() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let pr = pull_request_for("b1", 1, None, None, PullRequestState::Open, &repo.id);
    write(&store, &pr).await;
    assert!(population(&store, &repo.id).await >= 1);
    for filter in [
        PrQuery::Assignee("octocat".to_string()),
        PrQuery::CiStatus("failure".to_string()),
        PrQuery::HasConflict(true),
        PrQuery::IsStacked(true),
    ] {
        assert!(matching(&store, &filter).await.is_empty());
    }
    let unknown_negated =
        matching(&store, &PrQuery::Not(Box::new(PrQuery::HasConflict(true)))).await;
    assert_eq!(unknown_negated.len(), 1);
    assert_eq!(unknown_negated[0].id, pr.id);
}

#[tokio::test]
async fn negated_compound_queries_keep_rows_with_a_known_false_child() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let closed_unknown = pull_request_for("e5", 1, None, None, PullRequestState::Closed, &repo.id);
    let open_unknown = pull_request_for("e6", 2, None, None, PullRequestState::Open, &repo.id);
    let mut open_conflicting =
        pull_request_for("e7", 3, None, None, PullRequestState::Open, &repo.id);
    open_conflicting.facts.has_conflict = Some(true);
    let mut open_clear = pull_request_for("e8", 4, None, None, PullRequestState::Open, &repo.id);
    open_clear.facts.has_conflict = Some(false);
    for record in [&closed_unknown, &open_unknown, &open_conflicting, &open_clear] {
        write(&store, record).await;
    }
    assert!(population(&store, &repo.id).await >= 4);

    let not_both = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::HasConflict(true),
        PrQuery::State(PrQueryState::Open),
    ])));
    let matched = matching(&store, &not_both).await;
    assert_eq!(matched.len(), 3);
    assert!(matched.iter().any(|record| record.id == closed_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_clear.id));

    let not_either = PrQuery::Not(Box::new(PrQuery::Or(vec![
        PrQuery::HasConflict(true),
        PrQuery::State(PrQueryState::Closed),
    ])));
    let matched = matching(&store, &not_either).await;
    assert_eq!(matched.len(), 2);
    assert!(matched.iter().any(|record| record.id == open_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_clear.id));
}

#[tokio::test]
async fn negated_compound_queries_include_missing_two_valued_facts() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let missing_author =
        pull_request_for("e9", 1, None, Some(&["blocked"]), PullRequestState::Open, &repo.id);
    let missing_labels =
        pull_request_for("ea", 2, Some("alice"), None, PullRequestState::Open, &repo.id);
    let unknown_match = pull_request_for(
        "eb",
        3,
        Some("alice"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repo.id,
    );
    let mut known_match = pull_request_for(
        "ec",
        4,
        Some("alice"),
        Some(&["blocked"]),
        PullRequestState::Open,
        &repo.id,
    );
    known_match.facts.has_conflict = Some(true);
    let known_other =
        pull_request_for("ed", 5, Some("bob"), Some(&["other"]), PullRequestState::Open, &repo.id);
    let seeded = [&missing_author, &missing_labels, &unknown_match, &known_match, &known_other];
    for record in seeded {
        write(&store, record).await;
    }
    assert!(population(&store, &repo.id).await >= seeded.len());

    let not_author_and_conflict = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::Author("alice".to_string()),
        PrQuery::HasConflict(true),
    ])));
    let matched = matching(&store, &not_author_and_conflict).await;
    assert_eq!(
        matched.iter().map(|record| &record.id).collect::<Vec<_>>(),
        vec![&known_other.id, &unknown_match.id, &missing_labels.id, &missing_author.id]
    );

    let not_label_and_conflict = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::Label("blocked".to_string()),
        PrQuery::HasConflict(true),
    ])));
    let matched = matching(&store, &not_label_and_conflict).await;
    assert_eq!(
        matched.iter().map(|record| &record.id).collect::<Vec<_>>(),
        vec![&known_other.id, &unknown_match.id, &missing_labels.id, &missing_author.id]
    );
}

#[tokio::test]
async fn unknown_data_never_matches_a_predicate_so_its_negation_includes_it() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut approved =
        pull_request_for("f1", 1, Some("Alice"), Some(&["bug"]), PullRequestState::Open, &repo.id);
    approved.title = "Fix Parser".to_string();
    approved.review_decision = Some(PullRequestReviewDecision::Approved);
    approved.facts.head_ref_name = Some("feat/a".to_string());
    approved.facts.created_at = Some(100);
    approved.display.comment_count = Some(5);
    let unknown = pull_request_for("f2", 2, None, None, PullRequestState::Open, &repo.id);
    let mut changes =
        pull_request_for("f3", 3, Some("bob"), Some(&[]), PullRequestState::Open, &repo.id);
    changes.review_decision = Some(PullRequestReviewDecision::ChangesRequested);
    changes.facts.head_ref_name = Some("feat/c".to_string());
    changes.facts.created_at = Some(300);
    changes.display.comment_count = Some(1);
    let mut required =
        pull_request_for("f4", 4, Some("bob"), Some(&["bug"]), PullRequestState::Open, &repo.id);
    required.review_decision = Some(PullRequestReviewDecision::ReviewRequired);
    required.facts.head_ref_name = Some("feat/d".to_string());
    required.facts.created_at = Some(200);
    required.display.comment_count = Some(9);
    let seeded = [&approved, &unknown, &changes, &required];
    for record in seeded {
        write(&store, record).await;
    }
    assert!(population(&store, &repo.id).await >= seeded.len());

    let not = |query: PrQuery| PrQuery::Not(Box::new(query));
    let created_from_150 = PrQueryRange { min: Some(150), max: None };
    let comments_up_to_5 = PrQueryRange { min: None, max: Some(5) };
    let created_up_to_100 = PrQueryRange { min: None, max: Some(100) };
    let cases = [
        (PrQuery::Author("alice".to_string()), vec![1]),
        (not(PrQuery::Author("alice".to_string())), vec![4, 3, 2]),
        (PrQuery::TitleContains("fix parser".to_string()), vec![1]),
        (not(PrQuery::HeadBranch("feat/a".to_string())), vec![4, 3, 2]),
        (PrQuery::Created(created_from_150), vec![4, 3]),
        (not(PrQuery::Created(created_from_150)), vec![2, 1]),
        (PrQuery::Comments(comments_up_to_5), vec![3, 1]),
        (PrQuery::Review(PrQueryReview::Approved), vec![1]),
        (PrQuery::Review(PrQueryReview::Required), vec![4]),
        (PrQuery::Review(PrQueryReview::None), vec![2]),
        (PrQuery::HasLabel(true), vec![4, 1]),
        (PrQuery::HasLabel(false), vec![3]),
        (not(PrQuery::HasLabel(true)), vec![3, 2]),
        (
            PrQuery::Or(vec![
                PrQuery::Author("bob".to_string()),
                PrQuery::Created(created_up_to_100),
            ]),
            vec![4, 3, 1],
        ),
        (
            not(PrQuery::Or(vec![
                PrQuery::Author("bob".to_string()),
                PrQuery::HeadBranch("feat/a".to_string()),
            ])),
            vec![2],
        ),
        (not(PrQuery::IsDraft(true)), vec![4, 3, 2, 1]),
    ];
    assert!(cases.len() >= 16);
    for (query, expected) in cases {
        let numbers: Vec<i32> =
            matching(&store, &query).await.iter().map(|record| record.number).collect();
        assert_eq!(numbers, expected, "{query:?}");
    }
}

#[tokio::test]
async fn a_saved_view_combining_state_and_repository_matches_only_the_intersection() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.upsert_provider_account(provider_account()).await.expect("account");
    let repo1 = provider_repository();
    let repo2 = second_repository();
    store.upsert_provider_repository(repo1.clone()).await.expect("repo1");
    store.upsert_provider_repository(repo2.clone()).await.expect("repo2");

    let account = provider_account();

    let pr_intersection =
        pull_request_for("c1", 1, Some("alice"), None, PullRequestState::Open, &repo1.id);
    write(&store, &pr_intersection).await;

    let pr_state_only =
        pull_request_for("c2", 2, Some("bob"), None, PullRequestState::Open, &repo2.id);
    write(&store, &pr_state_only).await;

    let pr_repo_only =
        pull_request_for("c3", 3, Some("charlie"), None, PullRequestState::Closed, &repo1.id);
    write(&store, &pr_repo_only).await;

    let pr_neither =
        pull_request_for("c4", 4, Some("david"), None, PullRequestState::Closed, &repo2.id);
    write(&store, &pr_neither).await;

    const POPULATION_PER_BUCKET: usize = 1;
    let mut all_prs = store.list_pull_requests(repo1.id.clone()).await.expect("prs1");
    let prs2 = store.list_pull_requests(repo2.id.clone()).await.expect("prs2");
    all_prs.extend(prs2);
    assert_eq!(all_prs.len(), 4);

    let state_only_count = all_prs
        .iter()
        .filter(|p| p.state == PullRequestState::Open && p.provider_repository_id == repo2.id)
        .count();
    assert_eq!(state_only_count, POPULATION_PER_BUCKET);

    let repo_only_count = all_prs
        .iter()
        .filter(|p| p.state == PullRequestState::Closed && p.provider_repository_id == repo1.id)
        .count();
    assert_eq!(repo_only_count, POPULATION_PER_BUCKET);

    let neither_count = all_prs
        .iter()
        .filter(|p| p.state == PullRequestState::Closed && p.provider_repository_id == repo2.id)
        .count();
    assert_eq!(neither_count, POPULATION_PER_BUCKET);

    let intersection_count = all_prs
        .iter()
        .filter(|p| p.state == PullRequestState::Open && p.provider_repository_id == repo1.id)
        .count();
    assert_eq!(intersection_count, POPULATION_PER_BUCKET);

    let mut view = saved_pr_view(Some(&account.id));
    view.id = seeded_id("fd");
    view.name = "Open in Repo 1".to_string();
    view.filter = PrQuery::And(vec![
        PrQuery::State(PrQueryState::Open),
        PrQuery::RepoPattern(repo1.display_name.clone()),
    ]);
    store.upsert_saved_pr_view(view.clone()).await.expect("view saved");

    let matches = store
        .list_pull_requests_matching_saved_view(account.id.clone(), view.id.clone())
        .await
        .expect("matches");
    assert_eq!(matches.pull_requests.len(), intersection_count);
    assert_eq!(matches.pull_requests.first().map(|p| &p.id), Some(&pr_intersection.id));
}

#[tokio::test]
async fn seeding_default_presets_is_idempotent_and_never_duplicates() {
    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    assert_eq!(seed_presets(&store, &account, BASE_TIMESTAMP).await, DEFAULT_PRESET_COUNT);

    let ci_id = preset_id(&account.id, PRESET_FAILING_CI_SLOT).expect("ci preset id");
    let mut renamed = store::default_presets(&account)
        .expect("default presets")
        .into_iter()
        .find(|preset| preset.id == ci_id)
        .expect("failing ci preset");
    renamed.name = RENAMED_PRESET_NAME.to_string();
    renamed.sort_order = RENAMED_PRESET_SORT_ORDER;
    store.upsert_saved_pr_view(renamed).await.expect("preset renamed");

    let second = store
        .seed_default_presets_once(account.clone(), BASE_TIMESTAMP + 1)
        .await
        .expect("second seed");
    assert!(matches!(second, PresetSeedOutcome::AlreadySeeded));

    assert_eq!(owned_view_count(&store, &account.id).await, DEFAULT_PRESET_COUNT);

    let loaded =
        store.load_saved_pr_views_for_account(account.id.clone()).await.expect("loaded presets");
    assert_eq!(loaded.views.len(), DEFAULT_PRESET_COUNT);
    assert!(loaded.rejected.is_empty());
    let stored_ci =
        loaded.views.iter().find(|view| view.id == ci_id).expect("failing ci preset retained");
    assert_eq!(stored_ci.name, RENAMED_PRESET_NAME);
    assert_eq!(stored_ci.sort_order, RENAMED_PRESET_SORT_ORDER);
}

#[tokio::test]
async fn conflict_filter_matches_cached_conflict_state() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut conflicted = pull_request_for("c1", 1, None, None, PullRequestState::Open, &repo.id);
    conflicted.facts.has_conflict = Some(true);
    let mut clean = pull_request_for("c2", 2, None, None, PullRequestState::Open, &repo.id);
    clean.facts.has_conflict = Some(false);
    write(&store, &conflicted).await;
    write(&store, &clean).await;
    assert!(population(&store, &repo.id).await >= 2);
    let matched = matching(&store, &PrQuery::HasConflict(true)).await;
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, conflicted.id);
}

#[tokio::test]
async fn a_legacy_provider_repository_equals_view_matches_its_repository() {
    const LEGACY_REPO_VIEW_SEED: &str = "77";
    const LEGACY_REPO_VIEW_NAME: &str = "Legacy Repo View";

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let repo1 = provider_repository();
    let repo2 = second_repository();
    store.upsert_provider_repository(repo1.clone()).await.expect("repo1");
    store.upsert_provider_repository(repo2.clone()).await.expect("repo2");

    let pr1 = pull_request_for("d1", 1, Some("alice"), None, PullRequestState::Open, &repo1.id);
    let pr2 = pull_request_for("d2", 2, Some("bob"), None, PullRequestState::Open, &repo2.id);
    write(&store, &pr1).await;
    write(&store, &pr2).await;

    let legacy_view_id = seeded_id(LEGACY_REPO_VIEW_SEED);
    let legacy_filter_json = format!(r#"{{"provider_repository_equals":"{}"}}"#, repo1.id.as_str());
    let decoded = parse_persisted_filter(&legacy_filter_json).expect("legacy filter decoded");
    assert_eq!(decoded, PrQuery::RepoIdEquals(repo1.id.as_str().to_string()));

    let mut legacy_view = saved_pr_view(Some(&account.id));
    legacy_view.id = legacy_view_id.clone();
    legacy_view.name = LEGACY_REPO_VIEW_NAME.to_string();
    legacy_view.filter = decoded;
    store.upsert_saved_pr_view(legacy_view).await.expect("legacy view saved");

    let loaded =
        store.load_saved_pr_views_for_account(account.id.clone()).await.expect("loaded views");
    assert_eq!(loaded.views.len(), 1);
    assert_eq!(loaded.views[0].id, legacy_view_id);
    assert_eq!(loaded.views[0].filter, PrQuery::RepoIdEquals(repo1.id.as_str().to_string()));

    let matches = store
        .list_pull_requests_matching_saved_view(account.id.clone(), legacy_view_id.clone())
        .await
        .expect("evaluated legacy repo view");
    assert_eq!(matches.pull_requests.len(), 1);
    assert_eq!(matches.pull_requests[0].id, pr1.id);
    assert_eq!(matches.pull_requests[0].provider_repository_id, repo1.id);
}

#[tokio::test]
async fn an_or_of_repository_ids_returns_pull_requests_from_each_listed_repository_only() {
    let directory = scratch();
    let store = open_store(directory.path());
    store.upsert_provider_account(provider_account()).await.expect("account");

    let listed_first = provider_repository();
    let listed_second = second_repository();
    let unlisted = third_repository();
    for repository in [&listed_first, &listed_second, &unlisted] {
        store.upsert_provider_repository(repository.clone()).await.expect("repository");
    }

    let first = pull_request_for("d1", 1, None, None, PullRequestState::Open, &listed_first.id);
    let second = pull_request_for("d2", 2, None, None, PullRequestState::Open, &listed_second.id);
    let outside = pull_request_for("d3", 3, None, None, PullRequestState::Open, &unlisted.id);
    for record in [&first, &second, &outside] {
        write(&store, record).await;
    }

    let all = matching(&store, &PrQuery::State(PrQueryState::Open)).await;
    assert_eq!(all.len(), 3);

    let filter = PrQuery::Or(vec![
        PrQuery::RepoIdEquals(listed_first.id.as_str().to_string()),
        PrQuery::RepoIdEquals(listed_second.id.as_str().to_string()),
    ]);
    let mut matched_ids: Vec<RecordId> =
        matching(&store, &filter).await.into_iter().map(|record| record.id).collect();
    matched_ids.sort();
    let mut expected_ids = vec![first.id.clone(), second.id.clone()];
    expected_ids.sort();
    assert_eq!(matched_ids, expected_ids);
    assert!(!matched_ids.contains(&outside.id));
}

#[tokio::test]
async fn seeding_default_presets_skips_name_owned_by_user_view() {
    const USER_VIEW_SEED: &str = "89";

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let mut user_view = saved_pr_view(Some(&account.id));
    user_view.id = seeded_id(USER_VIEW_SEED);
    user_view.name = PRESET_ASSIGNED_TO_ME_NAME.to_string();
    user_view.filter = PrQuery::State(PrQueryState::Open);
    store.upsert_saved_pr_view(user_view.clone()).await.expect("user view saved");

    let seeded = match store
        .seed_default_presets_once(account.clone(), BASE_TIMESTAMP)
        .await
        .expect("seed presets succeeds")
    {
        PresetSeedOutcome::Performed(seed) => seed,
        other => panic!("presets must seed around the user view, got {other:?}"),
    };
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT - 1);
    assert_eq!(seeded.skipped.len(), 1);

    let assigned_preset_id =
        preset_id(&account.id, PRESET_ASSIGNED_TO_ME_SLOT).expect("assigned id");
    assert!(seeded.seeded.iter().all(|v| v.id != assigned_preset_id));
    assert_eq!(seeded.skipped[0].id, assigned_preset_id);
    assert_eq!(seeded.skipped[0].name, PRESET_ASSIGNED_TO_ME_NAME);

    let found_user_view = store
        .find_saved_pr_view_for_account(account.id.clone(), user_view.id.clone())
        .await
        .expect("query user view")
        .expect("user view exists");
    assert_eq!(found_user_view.name, PRESET_ASSIGNED_TO_ME_NAME);
    assert_eq!(found_user_view.filter, PrQuery::State(PrQueryState::Open));
}

#[tokio::test]
async fn a_legacy_unscoped_name_does_not_suppress_a_preset_for_an_account() {
    const LEGACY_VIEW_SEED: &str = "8a";

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let mut legacy_view = saved_pr_view(None);
    legacy_view.id = seeded_id(LEGACY_VIEW_SEED);
    legacy_view.name = PRESET_FAILING_CI_NAME.to_string();
    legacy_view.filter = PrQuery::State(PrQueryState::Open);
    store.upsert_saved_pr_view(legacy_view).await.expect("legacy view saved");

    let seeded = match store
        .seed_default_presets_once(account.clone(), BASE_TIMESTAMP)
        .await
        .expect("seed presets succeeds")
    {
        PresetSeedOutcome::Performed(seed) => seed,
        other => panic!("presets must seed beside an unscoped view, got {other:?}"),
    };
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT);
    assert!(seeded.skipped.is_empty());

    let ci_preset_id = preset_id(&account.id, PRESET_FAILING_CI_SLOT).expect("ci preset id");
    assert!(seeded.seeded.iter().any(|preset| preset.id == ci_preset_id));
}

#[tokio::test]
async fn recorded_preset_seeding_does_not_repeat_after_every_view_is_deleted() {
    const SEEDED_AT: i64 = BASE_TIMESTAMP;

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    assert_eq!(seed_presets(&store, &account, SEEDED_AT).await, DEFAULT_PRESET_COUNT);

    let before = store
        .load_saved_pr_views_owned_by_account(account.id.clone())
        .await
        .expect("listing after the seed");
    let owned: Vec<String> = before
        .views
        .iter()
        .map(|view| view.id.as_str().to_string())
        .chain(before.rejected.iter().map(|failure| failure.id.clone()))
        .collect();
    assert_eq!(owned.len(), DEFAULT_PRESET_COUNT);

    for raw in &owned {
        let id = RecordId::parse(raw).expect("owned view id");
        store.delete_saved_pr_view(account.id.clone(), id).await.expect("view deleted");
    }

    let second = store
        .seed_default_presets_once(account.clone(), SEEDED_AT + 1)
        .await
        .expect("second seed once");
    assert!(
        matches!(second, PresetSeedOutcome::AlreadySeeded),
        "a recorded seed must not run again"
    );

    assert_eq!(owned_view_count(&store, &account.id).await, 0);
}

#[tokio::test]
async fn stacked_filter_matches_cached_membership() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut stacked = pull_request_for("d1", 1, None, None, PullRequestState::Open, &repo.id);
    stacked.facts.is_stacked = Some(true);
    let mut root = pull_request_for("d2", 2, None, None, PullRequestState::Open, &repo.id);
    root.facts.is_stacked = Some(false);
    write(&store, &stacked).await;
    write(&store, &root).await;
    assert!(population(&store, &repo.id).await >= 2);
    let matched = matching(&store, &PrQuery::IsStacked(true)).await;
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, stacked.id);
}

#[tokio::test]
async fn github_branch_child_matches_both_stack_views_without_provider_entry() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut parent =
        pull_request_for("e9", 1, Some("octocat"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("feature-parent".to_string());
    parent.facts.base_ref_name = Some("main".to_string());
    let mut child =
        pull_request_for("ea", 2, Some("another"), None, PullRequestState::Open, &repo.id);
    child.facts.head_ref_name = Some("feature-child".to_string());
    child.facts.base_ref_name = Some("feature-parent".to_string());
    write(&store, &parent).await;
    write(&store, &child).await;
    assert!(population(&store, &repo.id).await >= 2);
    let on_mine = matching(&store, &PrQuery::StackedOnMyBranches("octocat".to_string())).await;
    assert_eq!(on_mine.len(), 1);
    assert_eq!(on_mine[0].id, child.id);
    let stacked = matching(&store, &PrQuery::IsStacked(true)).await;
    assert_eq!(stacked.len(), 1);
    assert_eq!(stacked[0].id, child.id);

    let cached = store
        .find_pull_request(child.id.clone())
        .await
        .expect("cached child lookup")
        .expect("cached child");
    write(&store, &cached).await;
    parent.state = PullRequestState::Closed;
    write(&store, &parent).await;
    assert!(population(&store, &repo.id).await >= 2);
    assert!(matching(&store, &PrQuery::IsStacked(true)).await.is_empty());
}

#[tokio::test]
async fn stacked_on_my_branches_excludes_another_authors_parent() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let repo = provider_repository();
    let mut mine =
        pull_request_for("d3", 3, Some("octocat"), None, PullRequestState::Open, &repo.id);
    mine.facts.head_ref_name = Some("mine".to_string());
    let mut theirs =
        pull_request_for("d4", 4, Some("another"), None, PullRequestState::Open, &repo.id);
    theirs.facts.head_ref_name = Some("theirs".to_string());
    let mut on_mine =
        pull_request_for("d5", 5, Some("another"), None, PullRequestState::Open, &repo.id);
    on_mine.facts.base_ref_name = Some("mine".to_string());
    on_mine.facts.is_stacked = Some(true);
    let mut on_theirs =
        pull_request_for("d6", 6, Some("octocat"), None, PullRequestState::Open, &repo.id);
    on_theirs.facts.base_ref_name = Some("theirs".to_string());
    on_theirs.facts.is_stacked = Some(true);
    for record in [&mine, &theirs, &on_mine, &on_theirs] {
        write(&store, record).await;
    }
    assert!(population(&store, &repo.id).await >= 4);
    let matched = matching(&store, &PrQuery::StackedOnMyBranches("octocat".to_string())).await;
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, on_mine.id);
}

#[tokio::test]
async fn stacked_on_my_branches_matches_a_registered_local_stack_branch() {
    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let local = repository();
    let remote = provider_repository();
    store
        .persist_repository_provider_link(local.clone(), remote.clone(), BASE_TIMESTAMP)
        .await
        .expect("provider link");
    let saved = stack(
        "local-stack",
        local.canonical_git_dir.as_str(),
        vec![stack_node("local-base", "11")],
        Vec::new(),
    );
    store.write_stack(saved).await.expect("local stack");
    let mut child =
        pull_request_for("d7", 7, Some("another"), None, PullRequestState::Open, &remote.id);
    child.facts.base_ref_name = Some("local-base".to_string());
    write(&store, &child).await;
    assert!(population(&store, &remote.id).await >= 1);
    let matched =
        matching(&store, &PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string())).await;
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, child.id);
}

#[tokio::test]
async fn explicit_stack_login_does_not_match_another_users_local_branch() {
    const LOCAL_BASE_BRANCH: &str = "local-base";
    const OTHER_AUTHOR: &str = "another";
    const EXPLICIT_LOGIN: &str = "alice";

    let directory = scratch();
    let store = open_store(directory.path());
    seed_provider(&store).await;
    let local = repository();
    let remote = provider_repository();
    store
        .persist_repository_provider_link(local.clone(), remote.clone(), BASE_TIMESTAMP)
        .await
        .expect("provider link");
    let saved = stack(
        "local-stack",
        local.canonical_git_dir.as_str(),
        vec![stack_node(LOCAL_BASE_BRANCH, "11")],
        Vec::new(),
    );
    store.write_stack(saved).await.expect("local stack");
    let mut parent =
        pull_request_for("f1", 1, Some(OTHER_AUTHOR), None, PullRequestState::Open, &remote.id);
    parent.facts.head_ref_name = Some(LOCAL_BASE_BRANCH.to_string());
    let mut child =
        pull_request_for("f2", 2, Some(OTHER_AUTHOR), None, PullRequestState::Open, &remote.id);
    child.facts.base_ref_name = Some(LOCAL_BASE_BRANCH.to_string());
    write(&store, &parent).await;
    write(&store, &child).await;

    assert!(population(&store, &remote.id).await >= 2);
    let explicit =
        matching(&store, &PrQuery::StackedOnMyBranches(EXPLICIT_LOGIN.to_string())).await;
    assert!(explicit.is_empty());
    let other = matching(&store, &PrQuery::StackedOnMyBranches(OTHER_AUTHOR.to_string())).await;
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].id, child.id);
    let mine =
        matching(&store, &PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string())).await;
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].id, child.id);
}

#[tokio::test]
async fn account_scoped_upsert_rejects_a_record_that_transfers_an_existing_view() {
    let directory = scratch();
    let store = open_store(directory.path());
    let (account, other_account) = seed_two_accounts(&store).await;

    let original = saved_pr_view(Some(&account.id));
    store
        .upsert_saved_pr_view_for_account(account.id.clone(), original.clone())
        .await
        .expect("original view saved");

    let mut transferred = original.clone();
    transferred.provider_account_id = Some(other_account.id.clone());
    let result = store.upsert_saved_pr_view_for_account(account.id.clone(), transferred).await;
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == original.id.as_str()
    ));

    let stored = store
        .find_saved_pr_view(original.id.clone())
        .await
        .expect("view lookup")
        .expect("original view retained");
    assert_eq!(stored, original);
    assert_eq!(owned_view_count(&store, &account.id).await, ONE_ROW);
    assert_eq!(owned_view_count(&store, &other_account.id).await, 0);
}

#[tokio::test]
async fn account_scoped_upsert_rejects_a_new_view_for_another_account() {
    const UNSCOPED_VIEW_SEED: &str = "e3";
    const UNSCOPED_VIEW_NAME: &str = "unscoped view";

    let directory = scratch();
    let store = open_store(directory.path());
    let (account, other_account) = seed_two_accounts(&store).await;

    let foreign = saved_pr_view(Some(&other_account.id));
    let result = store.upsert_saved_pr_view_for_account(account.id.clone(), foreign.clone()).await;
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == foreign.id.as_str()
    ));
    assert!(store.find_saved_pr_view(foreign.id.clone()).await.expect("view lookup").is_none());

    let mut unscoped = saved_pr_view(None);
    unscoped.id = seeded_id(UNSCOPED_VIEW_SEED);
    unscoped.name = UNSCOPED_VIEW_NAME.to_string();
    let result = store.upsert_saved_pr_view_for_account(account.id.clone(), unscoped.clone()).await;
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == unscoped.id.as_str()
    ));
    assert!(store.find_saved_pr_view(unscoped.id.clone()).await.expect("view lookup").is_none());
}

#[tokio::test]
async fn seeding_default_presets_never_exceeds_the_account_view_limit() {
    const SEEDED_AT: i64 = BASE_TIMESTAMP;
    const DELETED_FOR_RETRY: usize = DEFAULT_PRESET_COUNT;

    let directory = scratch();
    let store = open_store(directory.path());
    let account = provider_account();
    store.upsert_provider_account(account.clone()).await.expect("account");

    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).expect("limit");
    for index in 0..limit {
        let mut view = saved_pr_view(Some(&account.id));
        view.id = seeded_id(&format!("{index:02x}"));
        view.name = format!("user view {index}");
        view.sort_order = i32::try_from(index).expect("sort order");
        store
            .upsert_saved_pr_view_for_account(account.id.clone(), view)
            .await
            .expect("user view written");
    }
    assert_eq!(owned_view_count(&store, &account.id).await, limit);

    let outcome = store
        .seed_default_presets_once(account.clone(), SEEDED_AT)
        .await
        .expect("seed at capacity");
    assert!(matches!(outcome, PresetSeedOutcome::Deferred));

    let after_seed = owned_view_count(&store, &account.id).await;
    assert!(after_seed <= limit, "seeding exceeded the account view limit: {after_seed}");
    assert_eq!(after_seed, limit);

    let listed = store
        .load_saved_pr_views_owned_by_account(account.id.clone())
        .await
        .expect("owned listing");
    let listed_ids: Vec<RecordId> = listed.views.iter().map(|view| view.id.clone()).collect();
    assert_eq!(listed_ids.len(), limit);
    store
        .reorder_saved_pr_views(account.id.clone(), listed_ids.clone(), BASE_TIMESTAMP)
        .await
        .expect("reorder of the listed ids");

    let deleted: Vec<RecordId> = listed_ids.iter().take(DELETED_FOR_RETRY).cloned().collect();
    for id in &deleted {
        store.delete_saved_pr_view(account.id.clone(), id.clone()).await.expect("view deleted");
    }
    assert_eq!(owned_view_count(&store, &account.id).await, limit - deleted.len());

    let retry = store
        .seed_default_presets_once(account.clone(), SEEDED_AT + 1)
        .await
        .expect("seed after freeing headroom");
    match retry {
        PresetSeedOutcome::Performed(seed) => assert_eq!(seed.seeded.len(), deleted.len()),
        other => panic!("a deferred seed must retry once headroom returns: {other:?}"),
    }
    assert_eq!(owned_view_count(&store, &account.id).await, limit);
}

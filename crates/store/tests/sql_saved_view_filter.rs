// see NGG-236
mod sql_support;

use diesel::prelude::*;
use shared_types::{
    PrQuery, PrQueryState, PR_QUERY_MAX_CLAUSES, PR_QUERY_MAX_DEPTH, PR_QUERY_MAX_TEXT_BYTES,
};
use store::{
    ProviderRepositoryRecord, PullRequestRecord, PullRequestState, RecordId,
    PULL_REQUEST_LIST_LIMIT, SAVED_VIEW_FILTER_MAX_CLAUSES, SAVED_VIEW_FILTER_MAX_DEPTH,
    SAVED_VIEW_FILTER_MAX_TEXT_BYTES,
};

use crate::sql_support::{
    open_in, provider_account, provider_repository, pull_request, saved_pr_view, scratch,
    seeded_id, seeded_oid, BASE_TIMESTAMP,
};

const FIRST_REPOSITORY_SEED: &str = "d4";
const SECOND_REPOSITORY_SEED: &str = "d5";
const SECOND_REMOTE_REPOSITORY_ID: &str = "99002";
const SECOND_REPOSITORY_DISPLAY_NAME: &str = "exploshot/other";
const MATCHING_REPOSITORY_PATTERN: &str = "exploshot/";
const NARROWED_REPOSITORY_PATTERN: &str = "exploshot/other";
const BROKEN_VIEW_SEED: &str = "29";
const BROKEN_VIEW_NAME: &str = "broken view";
const BROKEN_VIEW_SORT_ORDER: i32 = 1;
const UNPARSEABLE_FILTER_JSON: &str = "{ this is not a pull request query";
const ONE_ROW: usize = 1;
const LOWER_ID_SEED: &str = "87";
const HIGHER_ID_SEED: &str = "88";
const TIED_NUMBER: i32 = 7;

fn seed_provider(connection: &mut SqliteConnection) {
    store::upsert_provider_account(connection, &provider_account())
        .expect("provider account written");
    store::upsert_provider_repository(connection, &provider_repository())
        .expect("provider repository written");
}

fn second_repository() -> ProviderRepositoryRecord {
    let mut record = provider_repository();
    record.id = seeded_id(SECOND_REPOSITORY_SEED);
    record.remote_repository_id = SECOND_REMOTE_REPOSITORY_ID.to_string();
    record.display_name = SECOND_REPOSITORY_DISPLAY_NAME.to_string();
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

fn write(connection: &mut SqliteConnection, record: &PullRequestRecord) {
    store::upsert_pull_request(connection, record).expect("pull request written");
}

fn matching(connection: &mut SqliteConnection, filter: &PrQuery) -> Vec<PullRequestRecord> {
    store::list_pull_requests_matching_filter(connection, filter).expect("filtered pull requests")
}

fn seed_many(connection: &mut SqliteConnection, repository_id: &RecordId, count: usize) {
    let head = seeded_oid("aa");
    let outcome = connection.transaction::<(), diesel::result::Error, _>(|connection| {
        for index in 1..=count {
            let mut record = pull_request(&head);
            record.id = RecordId::parse(&format!("{index:032x}")).expect("record id");
            record.provider_repository_id = repository_id.clone();
            record.remote_pull_request_id = format!("pr-{index}");
            record.number = i32::try_from(index).expect("number");
            record.title = format!("pull request {index}");
            store::upsert_pull_request(connection, &record).expect("pull request written");
        }
        Ok(())
    });
    outcome.expect("pull requests written");
}

#[test]
fn an_author_predicate_matches_only_that_author() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, &record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= authors.len());

    let matched = matching(&mut connection, &PrQuery::Author("alice".to_string()));
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().and_then(|row| row.author.as_deref()), Some("alice"));
}

#[test]
fn a_null_author_never_matches_an_author_predicate() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, &record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= authors.len());
    assert!(all.iter().any(|row| row.author.is_none()));

    let matched = matching(&mut connection, &PrQuery::Author("alice".to_string()));
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().and_then(|row| row.author.as_deref()), Some("alice"));
}

#[test]
fn a_state_predicate_matches_only_that_state() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, &record);
    }

    let seeded_total =
        store::list_pull_requests(&mut connection, &repository_id).expect("seeded pull requests");
    assert!(seeded_total.len() >= states.len());

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= ONE_ROW);
    assert!(all.iter().all(|row| row.state == PullRequestState::Open));

    let merged = matching(&mut connection, &PrQuery::State(PrQueryState::Merged));
    assert_eq!(merged.len(), ONE_ROW);
    assert_eq!(merged.first().map(|row| row.state), Some(PullRequestState::Merged));
}

#[test]
fn a_label_predicate_matches_a_single_label_in_the_json_array() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= seeded.len());

    let matched = matching(&mut connection, &PrQuery::Label("triage".to_string()));
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));

    let blocked = matching(&mut connection, &PrQuery::Label("blocked".to_string()));
    assert_eq!(blocked.len(), ONE_ROW);
    assert_eq!(blocked.first().map(|row| row.number), Some(1));
}

#[test]
fn a_label_predicate_does_not_match_a_label_that_is_only_a_substring() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= seeded.len());

    let matched = matching(&mut connection, &PrQuery::Label("review".to_string()));
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));
}

#[test]
fn a_label_needle_containing_percent_is_treated_literally() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let first =
        pull_request_for("35", 1, None, Some(&["bug%fix"]), PullRequestState::Open, &repository_id);
    let second =
        pull_request_for("36", 2, None, Some(&["bugXfix"]), PullRequestState::Open, &repository_id);
    let seeded = [&first, &second];
    for record in &seeded {
        write(&mut connection, record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= seeded.len());

    let matched = matching(&mut connection, &PrQuery::Label("bug%fix".to_string()));
    assert_eq!(matched.len(), ONE_ROW);
    assert_eq!(matched.first().map(|row| row.number), Some(1));
}

#[test]
fn a_repo_pattern_predicate_matches_by_display_name_across_repositories() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    store::upsert_provider_repository(&mut connection, &second_repository())
        .expect("second provider repository written");

    let first_repository_id = seeded_id(FIRST_REPOSITORY_SEED);
    let second_repository_id = seeded_id(SECOND_REPOSITORY_SEED);
    let first = pull_request_for("37", 1, None, None, PullRequestState::Open, &first_repository_id);
    let second =
        pull_request_for("38", 2, None, None, PullRequestState::Open, &second_repository_id);
    let seeded = [&first, &second];
    for record in &seeded {
        write(&mut connection, record);
    }

    let pattern = PrQuery::RepoPattern(MATCHING_REPOSITORY_PATTERN.to_string());
    let all = matching(&mut connection, &pattern);
    assert!(all.len() >= seeded.len());
    assert_eq!(all.iter().map(|row| row.number).collect::<Vec<i32>>(), vec![2, 1]);

    let narrowed = PrQuery::RepoPattern(NARROWED_REPOSITORY_PATTERN.to_string());
    let matches = matching(&mut connection, &narrowed);
    assert_eq!(matches.len(), ONE_ROW);
    assert_eq!(
        matches.first().map(|row| row.provider_repository_id.clone()),
        Some(second_repository_id)
    );
}

#[test]
fn a_compound_query_combines_or_inside_and() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= seeded.len() - 1);

    let filter = PrQuery::And(vec![
        PrQuery::Or(vec![PrQuery::Author("alice".to_string()), PrQuery::Author("bob".to_string())]),
        PrQuery::State(PrQueryState::Open),
        PrQuery::Label("blocked".to_string()),
    ]);
    let matched = matching(&mut connection, &filter);
    assert_eq!(matched.len(), 2);
    let mut authors: Vec<&str> = matched.iter().filter_map(|row| row.author.as_deref()).collect();
    authors.sort();
    assert_eq!(authors, vec!["alice", "bob"]);
}

#[test]
fn a_not_predicate_excludes_matching_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, &record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= authors.len());

    let filter = PrQuery::Not(Box::new(PrQuery::Author("alice".to_string())));
    let matched = matching(&mut connection, &filter);
    assert_eq!(matched.len(), authors.len() - ONE_ROW);
    let mut remaining: Vec<&str> = matched.iter().filter_map(|row| row.author.as_deref()).collect();
    remaining.sort();
    assert_eq!(remaining, vec!["bob", "carol"]);
}

#[test]
fn a_not_predicate_includes_a_null_author_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, &record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= authors.len());
    assert!(all.iter().any(|row| row.author.is_none()));

    let filter = PrQuery::Not(Box::new(PrQuery::Author("alice".to_string())));
    let matched = matching(&mut connection, &filter);
    assert_eq!(matched.len(), authors.len() - ONE_ROW);
    assert!(matched.iter().any(|row| row.author.is_none()));
    assert!(matched.iter().all(|row| row.author.as_deref() != Some("alice")));
}

#[test]
fn a_not_predicate_includes_a_null_label_row() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let seeded = [
        pull_request_for("84", 1, None, Some(&["blocked"]), PullRequestState::Open, &repository_id),
        pull_request_for("85", 2, None, None, PullRequestState::Open, &repository_id),
        pull_request_for("86", 3, None, Some(&["other"]), PullRequestState::Open, &repository_id),
    ];
    for record in &seeded {
        write(&mut connection, record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(all.len() >= seeded.len());
    assert!(all.iter().any(|row| row.labels.is_none()));

    let filter = PrQuery::Not(Box::new(PrQuery::Label("blocked".to_string())));
    let matched = matching(&mut connection, &filter);
    assert_eq!(matched.len(), seeded.len() - ONE_ROW);
    assert!(matched.iter().any(|row| row.labels.is_none()));
    assert!(matched.iter().all(|row| row.number != 1));
}

#[test]
fn results_are_ordered_by_number_descending() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, &record);
    }

    let matched = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(matched.len() >= numbers.len());
    assert_eq!(matched.iter().map(|row| row.number).collect::<Vec<i32>>(), vec![30, 20, 10]);
}

#[test]
fn rows_with_equal_numbers_are_ordered_by_record_id_descending() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, record);
    }

    let matched = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert!(matched.len() >= seeded.len());
    assert!(matched.iter().all(|row| row.number == TIED_NUMBER));
    let ordered: Vec<RecordId> = matched.iter().map(|row| row.id.clone()).collect();
    assert_eq!(ordered, vec![seeded_id(HIGHER_ID_SEED), seeded_id(LOWER_ID_SEED)]);
}

#[test]
fn a_result_set_is_bounded_by_the_list_limit() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit");
    let seeded = limit + 1;
    seed_many(&mut connection, &repository_id, seeded);

    let matched = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert_eq!(matched.len(), limit);
    assert!(matched.len() < seeded);
    assert_eq!(matched.first().map(|row| row.number), Some(i32::try_from(seeded).expect("number")));
    assert_eq!(matched.last().map(|row| row.number), Some(2));
    assert!(!matched.iter().any(|row| row.number == 1));
}

#[test]
fn malformed_filter_json_in_the_column_is_rejected() {
    use store::sql_schema::saved_pr_view::dsl as saved_pr_view_dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let sound = saved_pr_view();
    store::upsert_saved_pr_view(&mut connection, &sound).expect("saved view written");

    let broken_id = seeded_id(BROKEN_VIEW_SEED);
    let inserted = diesel::insert_into(saved_pr_view_dsl::saved_pr_view)
        .values((
            saved_pr_view_dsl::id.eq(broken_id.as_str()),
            saved_pr_view_dsl::name.eq(BROKEN_VIEW_NAME),
            saved_pr_view_dsl::validated_filter_json.eq(UNPARSEABLE_FILTER_JSON),
            saved_pr_view_dsl::sort_order.eq(BROKEN_VIEW_SORT_ORDER),
            saved_pr_view_dsl::updated_at.eq(BASE_TIMESTAMP),
        ))
        .execute(&mut connection)
        .expect("broken row written");
    assert_eq!(inserted, ONE_ROW);

    let loaded = store::load_saved_pr_views(&mut connection).expect("saved view listing");
    assert_eq!(loaded.views.len(), ONE_ROW);
    assert_eq!(loaded.rejected.len(), ONE_ROW);
    assert_eq!(
        loaded.rejected.first().map(|failure| failure.id.as_str()),
        Some(broken_id.as_str())
    );
}

#[test]
fn a_saved_view_round_trips_through_the_column() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = saved_pr_view();

    let encoded = record.filter.to_validated_json().expect("validated filter json");
    assert!(!encoded.is_empty());

    store::upsert_saved_pr_view(&mut connection, &record).expect("saved view written");

    let loaded = store::load_saved_pr_views(&mut connection).expect("saved view listing");
    assert!(loaded.views.len() >= ONE_ROW);
    assert!(loaded.rejected.is_empty());
    assert_eq!(loaded.views.len(), ONE_ROW);
    assert_eq!(loaded.views.first(), Some(&record));
}

#[test]
fn the_query_and_saved_view_filter_bounds_agree() {
    assert_eq!(PR_QUERY_MAX_DEPTH, SAVED_VIEW_FILTER_MAX_DEPTH);
    assert_eq!(PR_QUERY_MAX_CLAUSES, SAVED_VIEW_FILTER_MAX_CLAUSES);
    assert_eq!(PR_QUERY_MAX_TEXT_BYTES, SAVED_VIEW_FILTER_MAX_TEXT_BYTES);
}

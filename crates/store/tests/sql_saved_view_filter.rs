// see NGG-236

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::{Error, SavedPrViewRejection};
use shared_types::{PrQuery, PrQueryState};
use store::{
    CURRENT_ACCOUNT_IDENTITY, DEFAULT_PRESET_COUNT, MAX_LABEL_BYTES, PRESET_ASSIGNED_TO_ME_NAME,
    PRESET_ASSIGNED_TO_ME_SLOT, PRESET_FAILING_CI_NAME, PRESET_FAILING_CI_SLOT, PRESET_ID_PREFIX,
    PRESET_REVIEW_REQUESTED_SLOT, PRESET_STACKED_ON_MY_BRANCHES_SLOT, PULL_REQUEST_LIST_LIMIT,
    ProviderRepositoryRecord, PullRequestRecord, PullRequestReviewerKind, PullRequestReviewerState,
    PullRequestState, RecordId, SAVED_PR_VIEW_LIST_LIMIT, SAVED_VIEW_FILTER_MAX_CLAUSES,
    SAVED_VIEW_FILTER_MAX_DEPTH, SAVED_VIEW_FILTER_MAX_TEXT_BYTES, SavedViewFilter,
    parse_persisted_filter, preset_id,
};

use crate::sql_support::{
    BASE_TIMESTAMP, PROVIDER_ACCOUNT_LOGIN, open_in, open_stack_engine, provider_account,
    provider_repository, pull_request, repository, revert_after, saved_pr_view, scratch, seeded_id,
    seeded_oid, stack, stack_node, upsert_provider_account_for_schema,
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
const BROKEN_VIEW_SEED: &str = "29";
const BROKEN_VIEW_NAME: &str = "broken view";
const BROKEN_VIEW_SORT_ORDER: i32 = 1;
const UNPARSEABLE_FILTER_JSON: &str = "{ this is not a pull request query";
const ONE_ROW: usize = 1;
const LOWER_ID_SEED: &str = "87";
const HIGHER_ID_SEED: &str = "88";
const TIED_NUMBER: i32 = 7;
const RENAMED_PRESET_NAME: &str = "Renamed Failing CI";
const RENAMED_PRESET_SORT_ORDER: i32 = 9;

fn seed_provider(connection: &mut SqliteConnection) {
    upsert_provider_account_for_schema(connection, &provider_account())
        .expect("provider account written");
    crate::sql_support::upsert_provider_repository_before_superseded(
        connection,
        &provider_repository(),
    )
    .expect("provider repository written");
}

fn owned_view_count(connection: &mut SqliteConnection, account_id: &RecordId) -> usize {
    use store::sql_schema::saved_pr_view::dsl as saved_pr_view_dsl;

    let count: i64 = saved_pr_view_dsl::saved_pr_view
        .filter(saved_pr_view_dsl::provider_account_id.eq(account_id.as_str()))
        .count()
        .get_result(connection)
        .expect("count owned views");
    usize::try_from(count).expect("owned view count as usize")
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

fn write(connection: &mut SqliteConnection, record: &PullRequestRecord) {
    store::upsert_pull_request(connection, record).expect("pull request written");
}

fn matching(connection: &mut SqliteConnection, filter: &PrQuery) -> Vec<PullRequestRecord> {
    matching_with_stacks(connection, filter, &store::StackBranchIndex::new())
}

fn matching_with_stacks(
    connection: &mut SqliteConnection,
    filter: &PrQuery,
    stacks: &store::StackBranchIndex,
) -> Vec<PullRequestRecord> {
    store::list_pull_requests_matching_filter(connection, filter, stacks)
        .expect("filtered pull requests")
        .pull_requests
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
fn the_plain_filter_path_reports_truncation_over_the_list_limit() {
    const TRUNCATION_MARGIN: usize = 3;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit");
    let seeded = limit + TRUNCATION_MARGIN;
    seed_many(&mut connection, &repository_id, seeded);

    use store::sql_schema::pull_request::dsl as pr_dsl;
    let seeded_count: i64 =
        pr_dsl::pull_request.count().get_result(&mut connection).expect("count prs");
    assert!(usize::try_from(seeded_count).expect("count as usize") >= limit + ONE_ROW);

    let result = store::list_pull_requests_matching_filter(
        &mut connection,
        &PrQuery::State(PrQueryState::Open),
        &store::StackBranchIndex::new(),
    )
    .expect("filtered pull requests");
    assert!(result.truncated);
    assert_eq!(result.pull_requests.len(), limit);
}

#[test]
fn the_plain_filter_path_does_not_report_truncation_under_the_list_limit() {
    const UNDER_LIMIT_COUNT: usize = 3;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repository_id = seeded_id(FIRST_REPOSITORY_SEED);

    seed_many(&mut connection, &repository_id, UNDER_LIMIT_COUNT);

    use store::sql_schema::pull_request::dsl as pr_dsl;
    let seeded_count: i64 =
        pr_dsl::pull_request.count().get_result(&mut connection).expect("count prs");
    assert_eq!(usize::try_from(seeded_count).expect("count as usize"), UNDER_LIMIT_COUNT);

    let result = store::list_pull_requests_matching_filter(
        &mut connection,
        &PrQuery::State(PrQueryState::Open),
        &store::StackBranchIndex::new(),
    )
    .expect("filtered pull requests");
    assert!(!result.truncated);
    assert_eq!(result.pull_requests.len(), UNDER_LIMIT_COUNT);
}

#[test]
fn assignee_filter_matches_cached_login() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let mut assigned = pull_request_for("a1", 1, None, None, PullRequestState::Open, &repo.id);
    assigned.facts.assignees = Some(vec!["OctoCat".to_string()]);
    let other = pull_request_for("a2", 2, None, None, PullRequestState::Open, &repo.id);
    write(&mut connection, &assigned);
    write(&mut connection, &other);
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 2);
    let matched = matching(&mut connection, &PrQuery::Assignee("octocat".to_string()));
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, assigned.id);
}

#[test]
fn malformed_filter_json_in_the_column_is_rejected() {
    use store::sql_schema::saved_pr_view::dsl as saved_pr_view_dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let sound = saved_pr_view(None);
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
    let record = saved_pr_view(None);

    let encoded = record.filter.to_validated_json().expect("validated filter json");
    assert!(!encoded.is_empty());

    store::upsert_saved_pr_view(&mut connection, &record).expect("saved view written");

    let loaded = store::load_saved_pr_views(&mut connection).expect("saved view listing");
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

#[test]
fn a_saved_view_is_scoped_to_its_account() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    upsert_provider_account_for_schema(&mut connection, &account1).expect("account1");
    upsert_provider_account_for_schema(&mut connection, &account2).expect("account2");

    let mut view = saved_pr_view(Some(&account1.id));
    view.id = seeded_id("f1");
    view.name = "Account 1 View".to_string();
    store::upsert_saved_pr_view(&mut connection, &view).expect("view saved");

    let loaded1 = store::load_saved_pr_views_for_account(&mut connection, &account1.id)
        .expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);
    assert_eq!(loaded1.views.first(), Some(&view));

    let all_views = store::load_saved_pr_views(&mut connection).expect("all views");
    assert_eq!(all_views.views.len(), 1);

    let loaded2 = store::load_saved_pr_views_for_account(&mut connection, &account2.id)
        .expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 0);
}

#[test]
fn two_accounts_may_each_have_a_view_with_the_same_name() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    upsert_provider_account_for_schema(&mut connection, &account1).expect("account1");
    upsert_provider_account_for_schema(&mut connection, &account2).expect("account2");

    let shared_name = "Assigned to me";
    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = shared_name.to_string();
    store::upsert_saved_pr_view(&mut connection, &view1).expect("view1 saved");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = shared_name.to_string();
    store::upsert_saved_pr_view(&mut connection, &view2).expect("view2 saved");

    let loaded1 = store::load_saved_pr_views_for_account(&mut connection, &account1.id)
        .expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);
    assert_eq!(loaded1.views.first().map(|v| &v.id), Some(&view1.id));

    let loaded2 = store::load_saved_pr_views_for_account(&mut connection, &account2.id)
        .expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 1);
    assert_eq!(loaded2.views.first().map(|v| &v.id), Some(&view2.id));
}

#[test]
fn a_view_from_another_account_is_not_returned() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    upsert_provider_account_for_schema(&mut connection, &account1).expect("account1");
    upsert_provider_account_for_schema(&mut connection, &account2).expect("account2");

    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = "Account 1 Only".to_string();
    store::upsert_saved_pr_view(&mut connection, &view1).expect("view1 saved");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = "Account 2 View".to_string();
    store::upsert_saved_pr_view(&mut connection, &view2).expect("view2 saved");

    let loaded1 = store::load_saved_pr_views_for_account(&mut connection, &account1.id)
        .expect("loaded account 1");
    assert_eq!(loaded1.views.len(), 1);

    let loaded2 = store::load_saved_pr_views_for_account(&mut connection, &account2.id)
        .expect("loaded account 2");
    assert_eq!(loaded2.views.len(), 1);
    assert!(loaded2.views.iter().all(|v| v.id != view1.id));

    let find_result =
        store::find_saved_pr_view_for_account(&mut connection, &account2.id, &view1.id)
            .expect("find query executed");
    assert_eq!(find_result, None);
}

#[test]
fn a_saved_view_survives_a_store_reopen() {
    let directory = scratch();
    let account = provider_account();
    let view = {
        let mut connection = open_in(directory.path());
        upsert_provider_account_for_schema(&mut connection, &account).expect("account");
        let mut view = saved_pr_view(Some(&account.id));
        view.id = seeded_id("fa");
        view.name = "Reopen Persistence".to_string();
        view.filter = PrQuery::State(PrQueryState::Open);
        view.sort_order = 42;
        store::upsert_saved_pr_view(&mut connection, &view).expect("view saved");
        view
    };

    let mut reopened = open_in(directory.path());
    let loaded = store::find_saved_pr_view_for_account(&mut reopened, &account.id, &view.id)
        .expect("view query after reopen")
        .expect("view loaded after reopen");
    assert_eq!(loaded.id, view.id);
    assert_eq!(loaded.provider_account_id, view.provider_account_id);
    assert_eq!(loaded.name, view.name);
    assert_eq!(loaded.filter, view.filter);
    assert_eq!(loaded.sort_order, view.sort_order);
    assert_eq!(loaded.updated_at, view.updated_at);
}

#[test]
fn each_default_preset_is_seeded_for_a_new_account() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let seeded =
        store::seed_default_presets(&mut connection, &account).expect("seed default presets");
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

#[test]
fn each_default_preset_count_equals_its_list_length() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
    write(&mut connection, &assigned);
    let mut parent =
        pull_request_for("a2", 2, Some("octocat"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("my-base".to_string());
    write(&mut connection, &parent);
    use store::sql_schema::pull_request_reviewer::dsl as reviewer_dsl;
    diesel::insert_into(reviewer_dsl::pull_request_reviewer)
        .values((
            reviewer_dsl::pull_request_id.eq(&assigned.id),
            reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::User),
            reviewer_dsl::reviewer_login.eq("octocat"),
            reviewer_dsl::review_state.eq(PullRequestReviewerState::Requested),
        ))
        .execute(&mut connection)
        .expect("requested reviewer");
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 2);
    let seeded = store::seed_default_presets(&mut connection, &account).expect("seed presets");
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT);
    let loaded =
        store::load_saved_pr_views_for_account(&mut connection, &account.id).expect("views");
    assert_eq!(loaded.views.len(), DEFAULT_PRESET_COUNT);
    assert!(loaded.rejected.is_empty());
    for view in loaded.views {
        let listed = store::list_pull_requests_matching_filter_for_accounts(
            &mut connection,
            std::slice::from_ref(&account.id),
            &view.filter,
            &store::StackBranchIndex::new(),
        )
        .expect("listed");
        let count = store::count_pull_requests_matching_filter_for_accounts(
            &mut connection,
            std::slice::from_ref(&account.id),
            &view.filter,
            &store::StackBranchIndex::new(),
        )
        .expect("counted");
        assert!(!listed.pull_requests.is_empty(), "default view {} has no match", view.name);
        assert_eq!(count.matched, i64::try_from(listed.pull_requests.len()).expect("length"));
        assert_eq!(count.truncated, listed.truncated);
    }
    let failing = PrQuery::And(vec![
        PrQuery::State(PrQueryState::Open),
        PrQuery::CiStatus("failure".to_string()),
    ]);
    let before = matching(&mut connection, &failing);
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
    write(&mut connection, &assigned);
    let after = matching(&mut connection, &failing);
    assert_eq!(after.len(), 0);
    let stored = store::find_pull_request(&mut connection, &assigned.id)
        .expect("cleared pull request lookup")
        .expect("cleared pull request");
    assert_eq!(stored.facts.ci_status, None);
    let mut expected_facts = assigned.facts.clone();
    expected_facts.presence = Default::default();
    assert_eq!(stored.facts, expected_facts);
}

#[test]
fn migrating_an_existing_pr_marks_its_facts_for_refresh() {
    const BEFORE_FACT_REFRESH: &str = "00000000000047";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let untouched_repository = second_repository();
    store::upsert_provider_repository(&mut connection, &untouched_repository)
        .expect("untouched repository");
    let mut record = pull_request_for("a3", 3, None, None, PullRequestState::Open, &repo.id);
    record.facts.ci_status = Some("failure".to_string());
    write(&mut connection, &record);
    let mut untouched =
        pull_request_for("a6", 6, None, None, PullRequestState::Open, &untouched_repository.id);
    untouched.facts.assignees = Some(vec!["octocat".to_string()]);
    write(&mut connection, &untouched);
    use store::sql_schema::saved_pr_view::dsl as view_dsl;
    diesel::insert_into(view_dsl::saved_pr_view)
        .values((
            view_dsl::id.eq(seeded_id("a4")),
            view_dsl::provider_account_id.eq(Some(provider_account().id)),
            view_dsl::name.eq("Assigned to me"),
            view_dsl::validated_filter_json.eq(UNPARSEABLE_FILTER_JSON),
            view_dsl::sort_order.eq(0),
            view_dsl::updated_at.eq(0_i64),
        ))
        .execute(&mut connection)
        .expect("undecodable historical view");
    let old_stacked_id = preset_id(&provider_account().id, PRESET_STACKED_ON_MY_BRANCHES_SLOT)
        .expect("stacked preset id");
    diesel::insert_into(view_dsl::saved_pr_view)
        .values((
            view_dsl::id.eq(&old_stacked_id),
            view_dsl::provider_account_id.eq(Some(provider_account().id)),
            view_dsl::name.eq("Stacked on my branches"),
            view_dsl::validated_filter_json
                .eq("{\"and\":[{\"state\":\"open\"},{\"isStacked\":true}]}"),
            view_dsl::sort_order.eq(3),
            view_dsl::updated_at.eq(0_i64),
        ))
        .execute(&mut connection)
        .expect("old stacked preset");
    revert_after(&mut connection, BEFORE_FACT_REFRESH);
    drop(connection);
    let mut upgraded = open_in(directory.path());
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let population: i64 =
        pr_dsl::pull_request.count().get_result(&mut upgraded).expect("population");
    assert!(population >= 2);
    let pending =
        store::list_pull_request_cache_targets(&mut upgraded, None).expect("pending repositories");
    assert_eq!(pending.targets.len(), 2);
    assert_eq!(pending.targets.iter().filter(|target| target.needs_fact_refresh).count(), 2);
    let marker: Option<i64> = pr_dsl::pull_request
        .find(&record.id)
        .select(pr_dsl::facts_refreshed_at)
        .first(&mut upgraded)
        .expect("refresh marker");
    assert_eq!(marker, None);
    let migrated_filter: String = view_dsl::saved_pr_view
        .find(&old_stacked_id)
        .select(view_dsl::validated_filter_json)
        .first(&mut upgraded)
        .expect("migrated preset");
    assert_eq!(
        PrQuery::from_validated_json(&migrated_filter).expect("migrated query"),
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string()),
        ])
    );
    let scope = store::PullRequestSyncScope {
        provider_account_id: provider_account().id,
        provider_repository_id: repo.id.clone(),
    };
    let snapshot =
        store::read_pull_request_cache(&mut upgraded, &scope, None).expect("cache snapshot");
    assert!(snapshot.needs_fact_refresh);
    write(&mut upgraded, &record);
    let refreshed =
        store::read_pull_request_cache(&mut upgraded, &scope, None).expect("refreshed cache");
    assert!(!refreshed.needs_fact_refresh);
    let remaining = store::list_pull_request_cache_targets(&mut upgraded, None)
        .expect("remaining pending repositories");
    assert_eq!(remaining.targets.len(), 2);
    let pending_ids: Vec<_> = remaining
        .targets
        .into_iter()
        .filter(|target| target.needs_fact_refresh)
        .map(|target| target.provider_repository_id)
        .collect();
    assert_eq!(pending_ids, vec![untouched_repository.id]);
}

#[test]
fn fact_refresh_migration_converts_reordered_defaults_by_id_and_preserves_custom_stack_views() {
    const BEFORE_FACT_REFRESH: &str = "00000000000047";
    const FACT_REFRESH_VERSION: &str = "00000000000048";
    const CUSTOM_ACCOUNT_SEED: &str = "c4";
    const CUSTOM_VIEW_SEED: &str = "c5";
    const CUSTOM_REMOTE_ACCOUNT_ID: &str = "4712";
    const CUSTOM_LOGIN: &str = "another-user";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, BEFORE_FACT_REFRESH);
    seed_provider(&mut connection);
    let account = provider_account();
    let legacy = [
        (
            PRESET_ASSIGNED_TO_ME_SLOT,
            PRESET_ASSIGNED_TO_ME_NAME,
            PrQuery::Assignee(account.remote_account_id.clone()),
            PrQuery::Assignee(CURRENT_ACCOUNT_IDENTITY.to_string()),
        ),
        (
            PRESET_REVIEW_REQUESTED_SLOT,
            store::PRESET_REVIEW_REQUESTED_NAME,
            PrQuery::ReviewRequested(account.remote_account_id.clone()),
            PrQuery::ReviewRequested(CURRENT_ACCOUNT_IDENTITY.to_string()),
        ),
        (
            PRESET_STACKED_ON_MY_BRANCHES_SLOT,
            store::PRESET_STACKED_ON_MY_BRANCHES_NAME,
            PrQuery::IsStacked(true),
            PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string()),
        ),
    ];
    let mut expected = Vec::new();
    for (slot, name, old_predicate, new_predicate) in legacy {
        let mut view = saved_pr_view(Some(&account.id));
        view.id = preset_id(&account.id, slot).expect("default id");
        view.name = name.to_string();
        view.filter = PrQuery::And(vec![PrQuery::State(PrQueryState::Open), old_predicate]);
        store::upsert_saved_pr_view(&mut connection, &view).expect("legacy default");
        expected
            .push((view.id, PrQuery::And(vec![PrQuery::State(PrQueryState::Open), new_predicate])));
    }
    let mut custom_account = provider_account();
    custom_account.id = seeded_id(CUSTOM_ACCOUNT_SEED);
    custom_account.remote_account_id = CUSTOM_REMOTE_ACCOUNT_ID.to_string();
    custom_account.login = Some(CUSTOM_LOGIN.to_string());
    upsert_provider_account_for_schema(&mut connection, &custom_account).expect("custom account");
    let mut custom = saved_pr_view(Some(&custom_account.id));
    custom.id = seeded_id(CUSTOM_VIEW_SEED);
    custom.name = store::PRESET_STACKED_ON_MY_BRANCHES_NAME.to_string();
    custom.filter =
        PrQuery::And(vec![PrQuery::State(PrQueryState::Open), PrQuery::IsStacked(true)]);
    store::upsert_saved_pr_view(&mut connection, &custom).expect("custom stacked view");
    let edited_filters = [
        (
            PRESET_ASSIGNED_TO_ME_SLOT,
            PRESET_ASSIGNED_TO_ME_NAME,
            PrQuery::Assignee(custom_account.remote_account_id.clone()),
        ),
        (
            PRESET_REVIEW_REQUESTED_SLOT,
            store::PRESET_REVIEW_REQUESTED_NAME,
            PrQuery::ReviewRequested(custom_account.remote_account_id.clone()),
        ),
    ];
    let mut edited_defaults = Vec::new();
    for (slot, name, predicate) in edited_filters {
        let mut edited = saved_pr_view(Some(&custom_account.id));
        edited.id = preset_id(&custom_account.id, slot).expect("edited default id");
        edited.name = name.to_string();
        edited.filter = PrQuery::And(vec![PrQuery::State(PrQueryState::Closed), predicate]);
        store::upsert_saved_pr_view(&mut connection, &edited).expect("edited default");
        edited_defaults.push(edited);
    }
    let reordered: Vec<_> = expected.iter().rev().map(|(id, _)| id.clone()).collect();
    store::reorder_saved_pr_views(&mut connection, &account.id, &reordered, BASE_TIMESTAMP)
        .expect("reordered defaults");
    let before = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("legacy defaults");
    assert_eq!(before.views.len(), 3);
    assert!(before.views.iter().all(|view| view.updated_at == BASE_TIMESTAMP));
    let applied = connection.run_next_migration(store::MIGRATIONS).expect("fact refresh migration");
    assert_eq!(applied.to_string(), FACT_REFRESH_VERSION);
    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("migrated defaults");
    assert_eq!(loaded.views.len(), expected.len());
    assert!(loaded.rejected.is_empty());
    for (id, filter) in expected {
        let view = loaded.views.iter().find(|view| view.id == id).expect("default view");
        assert_eq!(view.filter, filter);
        assert_eq!(view.updated_at, BASE_TIMESTAMP);
    }
    let unchanged = store::find_saved_pr_view(&mut connection, &custom.id)
        .expect("custom view lookup")
        .expect("custom view exists");
    assert_eq!(unchanged.filter, custom.filter);
    for edited in edited_defaults {
        let unchanged = store::find_saved_pr_view(&mut connection, &edited.id)
            .expect("edited default lookup")
            .expect("edited default exists");
        assert_eq!(unchanged.filter, edited.filter);
    }
}

#[test]
fn repair_migration_converts_a_previously_missed_reordered_stack_default() {
    const BEFORE_REPAIR: &str = "00000000000047";
    const REPAIR_VERSION: &str = "00000000000048";
    const CUSTOM_ACCOUNT_SEED: &str = "c4";
    const CUSTOM_VIEW_SEED: &str = "c5";
    const CUSTOM_REMOTE_ACCOUNT_ID: &str = "4712";
    const MY_BRANCH: &str = "mine";
    const OTHER_BRANCH: &str = "theirs";
    const OTHER_LOGIN: &str = "another-user";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, BEFORE_REPAIR);
    seed_provider(&mut connection);
    let account = provider_account();
    let mut default = saved_pr_view(Some(&account.id));
    default.id =
        preset_id(&account.id, PRESET_STACKED_ON_MY_BRANCHES_SLOT).expect("stacked default id");
    default.name = store::PRESET_STACKED_ON_MY_BRANCHES_NAME.to_string();
    default.filter =
        PrQuery::And(vec![PrQuery::State(PrQueryState::Open), PrQuery::IsStacked(true)]);
    store::upsert_saved_pr_view(&mut connection, &default).expect("missed default");
    let mut custom_account = provider_account();
    custom_account.id = seeded_id(CUSTOM_ACCOUNT_SEED);
    custom_account.remote_account_id = CUSTOM_REMOTE_ACCOUNT_ID.to_string();
    upsert_provider_account_for_schema(&mut connection, &custom_account).expect("custom account");
    let mut custom = saved_pr_view(Some(&custom_account.id));
    custom.id = seeded_id(CUSTOM_VIEW_SEED);
    custom.name = default.name.clone();
    custom.filter = default.filter.clone();
    store::upsert_saved_pr_view(&mut connection, &custom).expect("custom stacked view");
    store::reorder_saved_pr_views(
        &mut connection,
        &account.id,
        std::slice::from_ref(&default.id),
        BASE_TIMESTAMP,
    )
    .expect("reordered default");
    let before = store::find_saved_pr_view(&mut connection, &default.id)
        .expect("default lookup")
        .expect("default exists");
    assert_eq!(before.updated_at, BASE_TIMESTAMP);
    assert_eq!(before.filter, default.filter);
    let applied = connection.run_next_migration(store::MIGRATIONS).expect("repair migration");
    assert_eq!(applied.to_string(), REPAIR_VERSION);
    let repaired = store::find_saved_pr_view(&mut connection, &default.id)
        .expect("repaired default lookup")
        .expect("repaired default exists");
    assert_eq!(
        repaired.filter,
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string()),
        ])
    );
    assert_eq!(repaired.updated_at, BASE_TIMESTAMP);
    let unchanged = store::find_saved_pr_view(&mut connection, &custom.id)
        .expect("custom view lookup")
        .expect("custom view exists");
    assert_eq!(unchanged.filter, custom.filter);
    connection.run_pending_migrations(store::MIGRATIONS).expect("current migrations");
    let repo = provider_repository();
    let mut my_parent = pull_request_for(
        "d3",
        3,
        Some(PROVIDER_ACCOUNT_LOGIN),
        None,
        PullRequestState::Open,
        &repo.id,
    );
    my_parent.facts.head_ref_name = Some(MY_BRANCH.to_string());
    let mut other_parent =
        pull_request_for("d4", 4, Some(OTHER_LOGIN), None, PullRequestState::Open, &repo.id);
    other_parent.facts.head_ref_name = Some(OTHER_BRANCH.to_string());
    let mut on_mine =
        pull_request_for("d5", 5, Some(OTHER_LOGIN), None, PullRequestState::Open, &repo.id);
    on_mine.facts.base_ref_name = Some(MY_BRANCH.to_string());
    on_mine.facts.is_stacked = Some(true);
    let mut on_theirs = pull_request_for(
        "d6",
        6,
        Some(PROVIDER_ACCOUNT_LOGIN),
        None,
        PullRequestState::Open,
        &repo.id,
    );
    on_theirs.facts.base_ref_name = Some(OTHER_BRANCH.to_string());
    on_theirs.facts.is_stacked = Some(true);
    for record in [&my_parent, &other_parent, &on_mine, &on_theirs] {
        write(&mut connection, record);
    }
    let population = store::list_pull_requests(&mut connection, &repo.id)
        .expect("pull request population")
        .len();
    assert!(population >= 4);
    let matched = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &default.id,
        &store::StackBranchIndex::new(),
    )
    .expect("repaired view results");
    assert_eq!(matched.pull_requests.len(), 1);
    assert_eq!(matched.pull_requests[0].id, on_mine.id);
}

#[test]
fn migration_53_converts_reordered_stack_defaults_after_migration_52() {
    const BEFORE_REPAIR: &str = "00000000000052";
    const REPAIR_VERSION: &str = "00000000000053";
    const CUSTOM_ACCOUNT_SEED: &str = "c4";
    const CUSTOM_VIEW_ID: &str = "c5c5c5c5c5c5c5c5c5c5c5c5c5c5c5c5";
    const CUSTOM_REMOTE_ACCOUNT_ID: &str = "4712";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, BEFORE_REPAIR);
    seed_provider(&mut connection);
    let account = provider_account();
    let mut default = saved_pr_view(Some(&account.id));
    default.id =
        preset_id(&account.id, PRESET_STACKED_ON_MY_BRANCHES_SLOT).expect("stacked default id");
    default.name = store::PRESET_STACKED_ON_MY_BRANCHES_NAME.to_string();
    default.filter =
        PrQuery::And(vec![PrQuery::State(PrQueryState::Open), PrQuery::IsStacked(true)]);
    store::upsert_saved_pr_view(&mut connection, &default).expect("stacked default");
    store::reorder_saved_pr_views(
        &mut connection,
        &account.id,
        std::slice::from_ref(&default.id),
        BASE_TIMESTAMP,
    )
    .expect("reordered default");
    let mut custom_account = provider_account();
    custom_account.id = seeded_id(CUSTOM_ACCOUNT_SEED);
    custom_account.remote_account_id = CUSTOM_REMOTE_ACCOUNT_ID.to_string();
    upsert_provider_account_for_schema(&mut connection, &custom_account).expect("custom account");
    let mut custom = saved_pr_view(Some(&custom_account.id));
    custom.id = RecordId::parse(CUSTOM_VIEW_ID).expect("custom view id");
    custom.name = default.name.clone();
    custom.filter = default.filter.clone();
    store::upsert_saved_pr_view(&mut connection, &custom).expect("custom stacked view");
    let applied = connection.run_next_migration(store::MIGRATIONS).expect("repair migration");
    assert_eq!(applied.to_string(), REPAIR_VERSION);
    let repaired = store::find_saved_pr_view(&mut connection, &default.id)
        .expect("repaired default lookup")
        .expect("repaired default exists");
    assert_eq!(
        repaired.filter,
        PrQuery::And(vec![
            PrQuery::State(PrQueryState::Open),
            PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string()),
        ])
    );
    assert_eq!(repaired.updated_at, BASE_TIMESTAMP);
    let unchanged = store::find_saved_pr_view(&mut connection, &custom.id)
        .expect("custom view lookup")
        .expect("custom view exists");
    assert_eq!(unchanged.filter, custom.filter);
}

#[test]
fn current_account_presets_follow_a_renamed_login_after_reconnect() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let mut account = provider_account();
    store::seed_default_presets_once(&mut connection, &account, BASE_TIMESTAMP)
        .expect("initial presets");
    let repo = provider_repository();
    let mut current =
        pull_request_for("b9", 1, Some("renamed-user"), None, PullRequestState::Open, &repo.id);
    current.facts.assignees = Some(vec!["renamed-user".to_string()]);
    current.facts.head_ref_name = Some("child".to_string());
    current.facts.base_ref_name = Some("parent".to_string());
    write(&mut connection, &current);
    let mut parent =
        pull_request_for("ba", 2, Some("renamed-user"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("parent".to_string());
    write(&mut connection, &parent);
    use store::sql_schema::pull_request_reviewer::dsl as reviewer_dsl;
    diesel::insert_into(reviewer_dsl::pull_request_reviewer)
        .values((
            reviewer_dsl::pull_request_id.eq(&current.id),
            reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::User),
            reviewer_dsl::reviewer_login.eq("renamed-user"),
            reviewer_dsl::review_state.eq(PullRequestReviewerState::Requested),
        ))
        .execute(&mut connection)
        .expect("reviewer");
    let population = store::list_pull_requests(&mut connection, &repo.id).expect("population");
    assert!(population.len() >= 2);
    account.login = Some("renamed-user".to_string());
    upsert_provider_account_for_schema(&mut connection, &account).expect("renamed account");
    store::seed_default_presets_once(&mut connection, &account, BASE_TIMESTAMP + 1)
        .expect("reconnect");
    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("current views");
    assert_eq!(loaded.views.len(), DEFAULT_PRESET_COUNT);
    for slot in [
        PRESET_ASSIGNED_TO_ME_SLOT,
        PRESET_REVIEW_REQUESTED_SLOT,
        PRESET_STACKED_ON_MY_BRANCHES_SLOT,
    ] {
        let id = preset_id(&account.id, slot).expect("preset id");
        let view = loaded.views.iter().find(|view| view.id == id).expect("identity view");
        let matches = matching(&mut connection, &view.filter);
        assert!(!matches.is_empty(), "{} did not match renamed login", view.name);
        assert!(matches.iter().any(|record| record.id == current.id));
        assert!(
            view.filter.to_validated_json().expect("filter").contains(CURRENT_ACCOUNT_IDENTITY)
        );
    }
}

#[test]
fn migration_rewrites_legacy_account_identifiers_to_the_current_account_symbol() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, "00000000000048");
    seed_provider(&mut connection);
    let account = provider_account();
    let old = [
        (PRESET_ASSIGNED_TO_ME_SLOT, PrQuery::Assignee(account.remote_account_id.clone())),
        (PRESET_REVIEW_REQUESTED_SLOT, PrQuery::ReviewRequested(account.remote_account_id.clone())),
        (
            PRESET_STACKED_ON_MY_BRANCHES_SLOT,
            PrQuery::StackedOnMyBranches(account.remote_account_id.clone()),
        ),
    ];
    for (slot, predicate) in old {
        let mut record = saved_pr_view(Some(&account.id));
        record.id = preset_id(&account.id, slot).expect("preset id");
        record.name = match slot {
            PRESET_ASSIGNED_TO_ME_SLOT => PRESET_ASSIGNED_TO_ME_NAME,
            PRESET_REVIEW_REQUESTED_SLOT => store::PRESET_REVIEW_REQUESTED_NAME,
            PRESET_STACKED_ON_MY_BRANCHES_SLOT => store::PRESET_STACKED_ON_MY_BRANCHES_NAME,
            _ => unreachable!(),
        }
        .to_string();
        record.updated_at = 0;
        record.filter = PrQuery::And(vec![PrQuery::State(PrQueryState::Open), predicate]);
        store::upsert_saved_pr_view(&mut connection, &record).expect("old preset");
    }
    use diesel_migrations::MigrationHarness;
    connection.run_next_migration(store::MIGRATIONS).expect("current account migration");
    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("migrated views");
    assert_eq!(loaded.views.len(), 3);
    assert!(loaded.rejected.is_empty());
    for view in loaded.views {
        assert!(
            view.filter.to_validated_json().expect("filter").contains(CURRENT_ACCOUNT_IDENTITY)
        );
    }
}

#[test]
fn migrated_login_presets_follow_a_changed_login_after_upgrade() {
    const RENAMED_LOGIN: &str = "renamed-user";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, "00000000000048");
    seed_provider(&mut connection);
    let mut account = provider_account();
    let old_login = account.login.clone().expect("seeded login");
    let defaults = [
        (
            PRESET_ASSIGNED_TO_ME_SLOT,
            PRESET_ASSIGNED_TO_ME_NAME,
            PrQuery::Assignee(old_login.clone()),
        ),
        (
            PRESET_REVIEW_REQUESTED_SLOT,
            store::PRESET_REVIEW_REQUESTED_NAME,
            PrQuery::ReviewRequested(old_login.clone()),
        ),
        (
            PRESET_STACKED_ON_MY_BRANCHES_SLOT,
            store::PRESET_STACKED_ON_MY_BRANCHES_NAME,
            PrQuery::StackedOnMyBranches(old_login),
        ),
    ];
    for (slot, name, identity) in defaults {
        let mut view = saved_pr_view(Some(&account.id));
        view.id = preset_id(&account.id, slot).expect("preset id");
        view.name = name.to_string();
        view.updated_at = 0;
        view.filter = PrQuery::And(vec![PrQuery::State(PrQueryState::Open), identity]);
        store::upsert_saved_pr_view(&mut connection, &view).expect("historical login preset");
    }
    let applied = connection.run_next_migration(store::MIGRATIONS).expect("identity migration");
    assert_eq!(applied.to_string(), "00000000000049");
    drop(connection);
    let mut connection = open_in(directory.path());
    account.login = Some(RENAMED_LOGIN.to_string());
    upsert_provider_account_for_schema(&mut connection, &account).expect("renamed account");
    let repo = provider_repository();
    let mut child =
        pull_request_for("b9", 1, Some(RENAMED_LOGIN), None, PullRequestState::Open, &repo.id);
    child.facts.assignees = Some(vec![RENAMED_LOGIN.to_string()]);
    child.facts.head_ref_name = Some("child".to_string());
    child.facts.base_ref_name = Some("parent".to_string());
    write(&mut connection, &child);
    let mut parent =
        pull_request_for("ba", 2, Some(RENAMED_LOGIN), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("parent".to_string());
    write(&mut connection, &parent);
    use store::sql_schema::pull_request_reviewer::dsl as reviewer_dsl;
    diesel::insert_into(reviewer_dsl::pull_request_reviewer)
        .values((
            reviewer_dsl::pull_request_id.eq(&child.id),
            reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::User),
            reviewer_dsl::reviewer_login.eq(RENAMED_LOGIN),
            reviewer_dsl::review_state.eq(PullRequestReviewerState::Requested),
        ))
        .execute(&mut connection)
        .expect("reviewer");
    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("migrated views");
    assert_eq!(loaded.views.len(), 3);
    assert!(loaded.rejected.is_empty());
    for view in loaded.views {
        let filter = view.filter.to_validated_json().expect("validated filter");
        assert!(filter.contains(CURRENT_ACCOUNT_IDENTITY));
        let matches = matching(&mut connection, &view.filter);
        assert!(matches.iter().any(|record| record.id == child.id), "{}", view.name);
    }
}

#[test]
fn reordered_default_views_migrate_legacy_identities_without_rewriting_user_filters() {
    const USER_VIEW_SEED: &str = "f5";
    const USER_CHOSEN_LOGIN: &str = "chosen-reviewer";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, "00000000000048");
    seed_provider(&mut connection);
    let account = provider_account();
    let defaults = [
        (PRESET_ASSIGNED_TO_ME_SLOT, PRESET_ASSIGNED_TO_ME_NAME),
        (PRESET_REVIEW_REQUESTED_SLOT, store::PRESET_REVIEW_REQUESTED_NAME),
        (PRESET_STACKED_ON_MY_BRANCHES_SLOT, store::PRESET_STACKED_ON_MY_BRANCHES_NAME),
    ];
    let mut ids = Vec::new();
    for (slot, name) in defaults {
        let mut view = saved_pr_view(Some(&account.id));
        view.id = preset_id(&account.id, slot).expect("default id");
        view.name = name.to_string();
        let identity = match slot {
            PRESET_ASSIGNED_TO_ME_SLOT => PrQuery::Assignee(account.remote_account_id.clone()),
            PRESET_REVIEW_REQUESTED_SLOT => {
                PrQuery::ReviewRequested(account.remote_account_id.clone())
            }
            PRESET_STACKED_ON_MY_BRANCHES_SLOT => {
                PrQuery::StackedOnMyBranches(account.remote_account_id.clone())
            }
            _ => unreachable!(),
        };
        view.filter = PrQuery::And(vec![PrQuery::State(PrQueryState::Open), identity]);
        store::upsert_saved_pr_view(&mut connection, &view).expect("legacy default");
        ids.push(view.id);
    }
    let mut edited = saved_pr_view(Some(&account.id));
    edited.id = seeded_id(USER_VIEW_SEED);
    edited.name = "Personal review".to_string();
    edited.filter = PrQuery::And(vec![
        PrQuery::State(PrQueryState::Open),
        PrQuery::ReviewRequested(USER_CHOSEN_LOGIN.to_string()),
    ]);
    store::upsert_saved_pr_view(&mut connection, &edited).expect("user filter");
    ids.push(edited.id.clone());
    ids.reverse();
    store::reorder_saved_pr_views(&mut connection, &account.id, &ids, BASE_TIMESTAMP)
        .expect("reordered defaults");
    connection.run_next_migration(store::MIGRATIONS).expect("identity migration");
    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("migrated views");
    assert_eq!(loaded.views.len(), 4);
    assert!(loaded.rejected.is_empty());
    for id in &ids {
        let view = loaded.views.iter().find(|view| &view.id == id).expect("view");
        let actual = view.filter.to_validated_json().expect("validated filter");
        if *id == edited.id {
            assert!(actual.contains(USER_CHOSEN_LOGIN));
        } else {
            assert!(actual.contains(CURRENT_ACCOUNT_IDENTITY));
            assert!(!actual.contains(&account.remote_account_id));
        }
    }
}

#[test]
fn migration_preserves_a_user_edited_seeded_identity_value() {
    const USER_CHOSEN_LOGIN: &str = "chosen-assignee";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, "00000000000048");
    seed_provider(&mut connection);
    let account = provider_account();
    let mut view = saved_pr_view(Some(&account.id));
    view.id = preset_id(&account.id, PRESET_ASSIGNED_TO_ME_SLOT).expect("default id");
    view.name = PRESET_ASSIGNED_TO_ME_NAME.to_string();
    view.updated_at = BASE_TIMESTAMP;
    view.filter = PrQuery::And(vec![
        PrQuery::State(PrQueryState::Open),
        PrQuery::Assignee(USER_CHOSEN_LOGIN.to_string()),
    ]);
    store::upsert_saved_pr_view(&mut connection, &view).expect("edited view");
    connection.run_next_migration(store::MIGRATIONS).expect("identity migration");
    let loaded = store::find_saved_pr_view(&mut connection, &view.id)
        .expect("view lookup")
        .expect("edited view exists");
    assert_eq!(loaded.filter, view.filter);
}

#[test]
fn failing_ci_filter_matches_cached_rollup() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let mut failing = pull_request_for("b1", 1, None, None, PullRequestState::Open, &repo.id);
    failing.facts.ci_status = Some("failure".to_string());
    let mut passing = pull_request_for("b2", 2, None, None, PullRequestState::Open, &repo.id);
    passing.facts.ci_status = Some("success".to_string());
    write(&mut connection, &failing);
    write(&mut connection, &passing);
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 2);
    let matched = matching(&mut connection, &PrQuery::CiStatus("failure".to_string()));
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, failing.id);
}

#[test]
fn a_saved_view_matching_more_than_the_list_limit_reports_truncation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let account = provider_account();
    let repo = provider_repository();

    let target_count = usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit") + 1;
    seed_many(&mut connection, &repo.id, target_count);

    use store::sql_schema::pull_request::dsl as pr_dsl;
    let seeded_count: i64 =
        pr_dsl::pull_request.count().get_result(&mut connection).expect("count prs");
    assert_eq!(usize::try_from(seeded_count).expect("count as usize"), target_count);

    let mut view = saved_pr_view(Some(&account.id));
    view.id = seeded_id("fb");
    view.name = "All Open PRs".to_string();
    view.filter = PrQuery::State(PrQueryState::Open);
    store::upsert_saved_pr_view(&mut connection, &view).expect("view saved");

    let matches = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &view.id,
        &store::StackBranchIndex::new(),
    )
    .expect("matched prs");
    assert_eq!(
        matches.pull_requests.len(),
        usize::try_from(PULL_REQUEST_LIST_LIMIT).expect("limit")
    );
    assert!(matches.truncated);
}

#[test]
fn a_saved_view_matching_fewer_rows_does_not_report_truncation() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let account = provider_account();
    let repo = provider_repository();

    const FEW_COUNT: usize = 5;
    seed_many(&mut connection, &repo.id, FEW_COUNT);

    let all_prs = store::list_pull_requests(&mut connection, &repo.id).expect("prs");
    assert_eq!(all_prs.len(), FEW_COUNT);

    let mut view = saved_pr_view(Some(&account.id));
    view.id = seeded_id("fc");
    view.name = "Few Open PRs".to_string();
    view.filter = PrQuery::State(PrQueryState::Open);
    store::upsert_saved_pr_view(&mut connection, &view).expect("view saved");

    let matches = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &view.id,
        &store::StackBranchIndex::new(),
    )
    .expect("matched prs");
    assert_eq!(matches.pull_requests.len(), FEW_COUNT);
    assert!(!matches.truncated);
}

#[test]
fn unknown_facts_do_not_match_known_value_predicates() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let pr = pull_request_for("b1", 1, None, None, PullRequestState::Open, &repo.id);
    write(&mut connection, &pr);
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 1);
    for filter in [
        PrQuery::Assignee("octocat".to_string()),
        PrQuery::CiStatus("failure".to_string()),
        PrQuery::HasConflict(true),
        PrQuery::IsStacked(true),
    ] {
        assert!(matching(&mut connection, &filter).is_empty());
    }
    let unknown_negated =
        matching(&mut connection, &PrQuery::Not(Box::new(PrQuery::HasConflict(true))));
    assert!(unknown_negated.is_empty());
}

#[test]
fn negated_compound_queries_keep_rows_with_a_known_false_child() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let closed_unknown = pull_request_for("e5", 1, None, None, PullRequestState::Closed, &repo.id);
    let open_unknown = pull_request_for("e6", 2, None, None, PullRequestState::Open, &repo.id);
    let mut open_conflicting =
        pull_request_for("e7", 3, None, None, PullRequestState::Open, &repo.id);
    open_conflicting.facts.has_conflict = Some(true);
    let mut open_clear = pull_request_for("e8", 4, None, None, PullRequestState::Open, &repo.id);
    open_clear.facts.has_conflict = Some(false);
    for record in [&closed_unknown, &open_unknown, &open_conflicting, &open_clear] {
        write(&mut connection, record);
    }
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 4);

    let not_both = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::HasConflict(true),
        PrQuery::State(PrQueryState::Open),
    ])));
    let matched = matching(&mut connection, &not_both);
    assert_eq!(matched.len(), 2);
    assert!(matched.iter().any(|record| record.id == closed_unknown.id));
    assert!(matched.iter().any(|record| record.id == open_clear.id));

    let not_either = PrQuery::Not(Box::new(PrQuery::Or(vec![
        PrQuery::HasConflict(true),
        PrQuery::State(PrQueryState::Closed),
    ])));
    let matched = matching(&mut connection, &not_either);
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, open_clear.id);
}

#[test]
fn negated_compound_queries_include_missing_two_valued_facts() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, record);
    }
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= seeded.len());

    let not_author_and_conflict = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::Author("alice".to_string()),
        PrQuery::HasConflict(true),
    ])));
    let matched = matching(&mut connection, &not_author_and_conflict);
    assert_eq!(
        matched.iter().map(|record| &record.id).collect::<Vec<_>>(),
        vec![&known_other.id, &missing_author.id]
    );

    let not_label_and_conflict = PrQuery::Not(Box::new(PrQuery::And(vec![
        PrQuery::Label("blocked".to_string()),
        PrQuery::HasConflict(true),
    ])));
    let matched = matching(&mut connection, &not_label_and_conflict);
    assert_eq!(
        matched.iter().map(|record| &record.id).collect::<Vec<_>>(),
        vec![&known_other.id, &missing_labels.id]
    );
}

#[test]
fn a_saved_view_combining_state_and_repository_matches_only_the_intersection() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    upsert_provider_account_for_schema(&mut connection, &provider_account()).expect("account");
    let repo1 = provider_repository();
    let repo2 = second_repository();
    store::upsert_provider_repository(&mut connection, &repo1).expect("repo1");
    store::upsert_provider_repository(&mut connection, &repo2).expect("repo2");

    let account = provider_account();

    let pr_intersection =
        pull_request_for("c1", 1, Some("alice"), None, PullRequestState::Open, &repo1.id);
    write(&mut connection, &pr_intersection);

    let pr_state_only =
        pull_request_for("c2", 2, Some("bob"), None, PullRequestState::Open, &repo2.id);
    write(&mut connection, &pr_state_only);

    let pr_repo_only =
        pull_request_for("c3", 3, Some("charlie"), None, PullRequestState::Closed, &repo1.id);
    write(&mut connection, &pr_repo_only);

    let pr_neither =
        pull_request_for("c4", 4, Some("david"), None, PullRequestState::Closed, &repo2.id);
    write(&mut connection, &pr_neither);

    const POPULATION_PER_BUCKET: usize = 1;
    let mut all_prs = store::list_pull_requests(&mut connection, &repo1.id).expect("prs1");
    let prs2 = store::list_pull_requests(&mut connection, &repo2.id).expect("prs2");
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
    store::upsert_saved_pr_view(&mut connection, &view).expect("view saved");

    let matches = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &view.id,
        &store::StackBranchIndex::new(),
    )
    .expect("matches");
    assert_eq!(matches.pull_requests.len(), intersection_count);
    assert_eq!(matches.pull_requests.first().map(|p| &p.id), Some(&pr_intersection.id));
}

#[test]
fn seeding_default_presets_is_idempotent_and_never_duplicates() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let seeded_first = store::seed_default_presets(&mut connection, &account).expect("first seed");
    assert_eq!(seeded_first.seeded.len(), DEFAULT_PRESET_COUNT);
    assert!(seeded_first.skipped.is_empty());

    let ci_id = preset_id(&account.id, PRESET_FAILING_CI_SLOT).expect("ci preset id");
    let mut renamed = store::default_presets(&account)
        .expect("default presets")
        .into_iter()
        .find(|preset| preset.id == ci_id)
        .expect("failing ci preset");
    renamed.name = RENAMED_PRESET_NAME.to_string();
    renamed.sort_order = RENAMED_PRESET_SORT_ORDER;
    store::upsert_saved_pr_view(&mut connection, &renamed).expect("preset renamed");

    let seeded_second =
        store::seed_default_presets(&mut connection, &account).expect("second seed");
    assert_eq!(seeded_second.seeded.len(), DEFAULT_PRESET_COUNT);
    assert!(seeded_second.skipped.is_empty());

    let stored_ci = seeded_second
        .seeded
        .iter()
        .find(|preset| preset.id == ci_id)
        .expect("failing ci preset reseeded");
    assert_eq!(stored_ci.name, RENAMED_PRESET_NAME);
    assert_eq!(stored_ci.sort_order, RENAMED_PRESET_SORT_ORDER);

    use store::sql_schema::saved_pr_view::dsl as saved_pr_view_dsl;
    let total_stored: i64 = saved_pr_view_dsl::saved_pr_view
        .filter(saved_pr_view_dsl::provider_account_id.eq(account.id.as_str()))
        .count()
        .get_result(&mut connection)
        .expect("count presets");
    assert_eq!(usize::try_from(total_stored).expect("count as usize"), DEFAULT_PRESET_COUNT);

    let loaded = store::load_saved_pr_views_for_account(&mut connection, &account.id)
        .expect("loaded presets");
    assert_eq!(loaded.views.len(), DEFAULT_PRESET_COUNT);
    assert!(loaded.rejected.is_empty());
}

#[test]
fn conflict_filter_matches_cached_conflict_state() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let mut conflicted = pull_request_for("c1", 1, None, None, PullRequestState::Open, &repo.id);
    conflicted.facts.has_conflict = Some(true);
    let mut clean = pull_request_for("c2", 2, None, None, PullRequestState::Open, &repo.id);
    clean.facts.has_conflict = Some(false);
    write(&mut connection, &conflicted);
    write(&mut connection, &clean);
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 2);
    let matched = matching(&mut connection, &PrQuery::HasConflict(true));
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, conflicted.id);
}

#[test]
fn a_legacy_provider_repository_equals_view_matches_its_repository() {
    const LEGACY_REPO_VIEW_SEED: &str = "77";
    const LEGACY_REPO_VIEW_NAME: &str = "Legacy Repo View";
    const LEGACY_VIEW_SORT_ORDER: i32 = 0;
    const LEGACY_VIEW_UPDATED_AT: i64 = 1000;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let repo1 = provider_repository();
    let repo2 = second_repository();
    store::upsert_provider_repository(&mut connection, &repo1).expect("repo1");
    store::upsert_provider_repository(&mut connection, &repo2).expect("repo2");

    let pr1 = pull_request_for("d1", 1, Some("alice"), None, PullRequestState::Open, &repo1.id);
    let pr2 = pull_request_for("d2", 2, Some("bob"), None, PullRequestState::Open, &repo2.id);
    write(&mut connection, &pr1);
    write(&mut connection, &pr2);

    let legacy_view_id = seeded_id(LEGACY_REPO_VIEW_SEED);
    let legacy_filter_json = format!(r#"{{"provider_repository_equals":"{}"}}"#, repo1.id.as_str());

    use store::sql_schema::saved_pr_view::dsl as saved_pr_view_dsl;
    diesel::insert_into(saved_pr_view_dsl::saved_pr_view)
        .values((
            saved_pr_view_dsl::id.eq(legacy_view_id.as_str()),
            saved_pr_view_dsl::provider_account_id.eq(Some(account.id.as_str())),
            saved_pr_view_dsl::name.eq(LEGACY_REPO_VIEW_NAME),
            saved_pr_view_dsl::validated_filter_json.eq(&legacy_filter_json),
            saved_pr_view_dsl::sort_order.eq(LEGACY_VIEW_SORT_ORDER),
            saved_pr_view_dsl::updated_at.eq(LEGACY_VIEW_UPDATED_AT),
        ))
        .execute(&mut connection)
        .expect("legacy view inserted");

    let loaded =
        store::load_saved_pr_views_for_account(&mut connection, &account.id).expect("loaded views");
    assert_eq!(loaded.views.len(), 1);
    assert_eq!(loaded.views[0].id, legacy_view_id);
    assert_eq!(loaded.views[0].filter, PrQuery::RepoIdEquals(repo1.id.as_str().to_string()));

    let matches = store::list_pull_requests_matching_saved_view(
        &mut connection,
        &account.id,
        &legacy_view_id,
        &store::StackBranchIndex::new(),
    )
    .expect("evaluated legacy repo view");
    assert_eq!(matches.pull_requests.len(), 1);
    assert_eq!(matches.pull_requests[0].id, pr1.id);
    assert_eq!(matches.pull_requests[0].provider_repository_id, repo1.id);
}

#[test]
fn an_or_of_repository_ids_returns_pull_requests_from_each_listed_repository_only() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    upsert_provider_account_for_schema(&mut connection, &provider_account()).expect("account");

    let listed_first = provider_repository();
    let listed_second = second_repository();
    let unlisted = third_repository();
    for repository in [&listed_first, &listed_second, &unlisted] {
        store::upsert_provider_repository(&mut connection, repository).expect("repository");
    }

    let first = pull_request_for("d1", 1, None, None, PullRequestState::Open, &listed_first.id);
    let second = pull_request_for("d2", 2, None, None, PullRequestState::Open, &listed_second.id);
    let outside = pull_request_for("d3", 3, None, None, PullRequestState::Open, &unlisted.id);
    for record in [&first, &second, &outside] {
        write(&mut connection, record);
    }

    let all = matching(&mut connection, &PrQuery::State(PrQueryState::Open));
    assert_eq!(all.len(), 3);

    let filter = PrQuery::Or(vec![
        PrQuery::RepoIdEquals(listed_first.id.as_str().to_string()),
        PrQuery::RepoIdEquals(listed_second.id.as_str().to_string()),
    ]);
    let mut matched_ids: Vec<RecordId> =
        matching(&mut connection, &filter).into_iter().map(|record| record.id).collect();
    matched_ids.sort();
    let mut expected_ids = vec![first.id.clone(), second.id.clone()];
    expected_ids.sort();
    assert_eq!(matched_ids, expected_ids);
    assert!(!matched_ids.contains(&outside.id));
}

#[test]
fn seeding_default_presets_skips_name_owned_by_user_view() {
    const USER_VIEW_SEED: &str = "89";

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let mut user_view = saved_pr_view(Some(&account.id));
    user_view.id = seeded_id(USER_VIEW_SEED);
    user_view.name = PRESET_ASSIGNED_TO_ME_NAME.to_string();
    user_view.filter = PrQuery::State(PrQueryState::Open);
    store::upsert_saved_pr_view(&mut connection, &user_view).expect("user view saved");

    let seeded =
        store::seed_default_presets(&mut connection, &account).expect("seed presets succeeds");
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT - 1);
    assert_eq!(seeded.skipped.len(), 1);

    let assigned_preset_id =
        preset_id(&account.id, PRESET_ASSIGNED_TO_ME_SLOT).expect("assigned id");
    assert!(seeded.seeded.iter().all(|v| v.id != assigned_preset_id));
    assert_eq!(seeded.skipped[0].id, assigned_preset_id);
    assert_eq!(seeded.skipped[0].name, PRESET_ASSIGNED_TO_ME_NAME);

    let found_user_view =
        store::find_saved_pr_view_for_account(&mut connection, &account.id, &user_view.id)
            .expect("query user view")
            .expect("user view exists");
    assert_eq!(found_user_view.name, PRESET_ASSIGNED_TO_ME_NAME);
    assert_eq!(found_user_view.filter, PrQuery::State(PrQueryState::Open));
}

#[test]
fn a_legacy_unscoped_name_does_not_suppress_a_preset_for_an_account() {
    const LEGACY_VIEW_SEED: &str = "8a";

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let mut legacy_view = saved_pr_view(None);
    legacy_view.id = seeded_id(LEGACY_VIEW_SEED);
    legacy_view.name = PRESET_FAILING_CI_NAME.to_string();
    legacy_view.filter = PrQuery::State(PrQueryState::Open);
    store::upsert_saved_pr_view(&mut connection, &legacy_view).expect("legacy view saved");

    let seeded =
        store::seed_default_presets(&mut connection, &account).expect("seed presets succeeds");
    assert_eq!(seeded.seeded.len(), DEFAULT_PRESET_COUNT);
    assert!(seeded.skipped.is_empty());

    let ci_preset_id = preset_id(&account.id, PRESET_FAILING_CI_SLOT).expect("ci preset id");
    assert!(seeded.seeded.iter().any(|preset| preset.id == ci_preset_id));
}

#[test]
fn recorded_preset_seeding_does_not_repeat_after_every_view_is_deleted() {
    const SEEDED_AT: i64 = BASE_TIMESTAMP;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let first = store::seed_default_presets_once(&mut connection, &account, SEEDED_AT)
        .expect("first seed once");
    let seeded_count = match first {
        store::PresetSeedOutcome::Performed(seed) => seed.seeded.len(),
        store::PresetSeedOutcome::Deferred => panic!("a fresh account must seed its presets"),
        store::PresetSeedOutcome::AlreadySeeded => panic!("a fresh account must seed its presets"),
    };
    assert_eq!(seeded_count, DEFAULT_PRESET_COUNT);

    let before = store::load_saved_pr_views_owned_by_account(&mut connection, &account.id)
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
        store::delete_saved_pr_view(&mut connection, &account.id, &id).expect("view deleted");
    }

    let second = store::seed_default_presets_once(&mut connection, &account, SEEDED_AT + 1)
        .expect("second seed once");
    assert!(
        matches!(second, store::PresetSeedOutcome::AlreadySeeded),
        "a recorded seed must not run again"
    );

    let after = store::load_saved_pr_views_owned_by_account(&mut connection, &account.id)
        .expect("listing after the deletes");
    assert_eq!(after.views.len() + after.rejected.len(), 0);
}

#[test]
fn stacked_filter_matches_cached_membership() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let mut stacked = pull_request_for("d1", 1, None, None, PullRequestState::Open, &repo.id);
    stacked.facts.is_stacked = Some(true);
    let mut root = pull_request_for("d2", 2, None, None, PullRequestState::Open, &repo.id);
    root.facts.is_stacked = Some(false);
    write(&mut connection, &stacked);
    write(&mut connection, &root);
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 2);
    let matched = matching(&mut connection, &PrQuery::IsStacked(true));
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, stacked.id);
}

#[test]
fn github_branch_child_matches_both_stack_views_without_provider_entry() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let repo = provider_repository();
    let mut parent =
        pull_request_for("e9", 1, Some("octocat"), None, PullRequestState::Open, &repo.id);
    parent.facts.head_ref_name = Some("feature-parent".to_string());
    parent.facts.base_ref_name = Some("main".to_string());
    let mut child =
        pull_request_for("ea", 2, Some("another"), None, PullRequestState::Open, &repo.id);
    child.facts.head_ref_name = Some("feature-child".to_string());
    child.facts.base_ref_name = Some("feature-parent".to_string());
    write(&mut connection, &parent);
    write(&mut connection, &child);
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 2);
    let on_mine = matching(&mut connection, &PrQuery::StackedOnMyBranches("octocat".to_string()));
    assert_eq!(on_mine.len(), 1);
    assert_eq!(on_mine[0].id, child.id);
    let stacked = matching(&mut connection, &PrQuery::IsStacked(true));
    assert_eq!(stacked.len(), 1);
    assert_eq!(stacked[0].id, child.id);

    let cached = store::find_pull_request(&mut connection, &child.id)
        .expect("cached child lookup")
        .expect("cached child");
    write(&mut connection, &cached);
    parent.state = PullRequestState::Closed;
    write(&mut connection, &parent);
    let population = store::list_pull_requests(&mut connection, &repo.id)
        .expect("population after closing parent")
        .len();
    assert!(population >= 2);
    assert!(matching(&mut connection, &PrQuery::IsStacked(true)).is_empty());
}

#[test]
fn provider_stack_migration_backfills_membership_without_losing_branch_children() {
    const PREVIOUS_MIGRATION: &str = "00000000000050";
    const LEGACY_INSERT: &str = "INSERT INTO pull_request (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, fetched_at, is_stacked, head_ref_name, base_ref_name) VALUES (?, ?, ?, ?, ?, 'open', ?, ?, ?, ?, ?)";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_MIGRATION);
    seed_provider(&mut connection);
    let repo = provider_repository();
    let head = seeded_oid("aa");
    let parent = seeded_id("eb");
    let child = seeded_id("ec");
    let provider_member = seeded_id("ed");
    for (id, number, provider_stack, head_branch, base_branch) in [
        (&parent, 1, Some(false), Some("feature-parent"), Some("main")),
        (&child, 2, Some(false), Some("feature-child"), Some("feature-parent")),
        (&provider_member, 3, Some(true), Some("provider-stack"), Some("main")),
    ] {
        diesel::sql_query(LEGACY_INSERT)
            .bind::<diesel::sql_types::Text, _>(id.as_str())
            .bind::<diesel::sql_types::Text, _>(repo.id.as_str())
            .bind::<diesel::sql_types::Text, _>(id.as_str())
            .bind::<diesel::sql_types::Integer, _>(number)
            .bind::<diesel::sql_types::Text, _>(id.as_str())
            .bind::<diesel::sql_types::Text, _>(head.as_str())
            .bind::<diesel::sql_types::BigInt, _>(BASE_TIMESTAMP)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Bool>, _>(provider_stack)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(head_branch)
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(base_branch)
            .execute(&mut connection)
            .expect("legacy pull request");
    }

    connection.run_next_migration(store::MIGRATIONS).expect("provider stack migration");
    use store::sql_schema::pull_request::dsl as pr_dsl;
    let population: i64 =
        pr_dsl::pull_request.count().get_result(&mut connection).expect("population");
    assert!(population >= 3);
    let child_membership: (Option<bool>, Option<bool>) = pr_dsl::pull_request
        .find(&child)
        .select((pr_dsl::is_stacked, pr_dsl::provider_is_stacked))
        .first(&mut connection)
        .expect("branch child membership");
    assert_eq!(child_membership, (Some(true), None));
    let provider_membership: (Option<bool>, Option<bool>) = pr_dsl::pull_request
        .find(&provider_member)
        .select((pr_dsl::is_stacked, pr_dsl::provider_is_stacked))
        .first(&mut connection)
        .expect("provider stack membership");
    assert_eq!(provider_membership, (Some(true), Some(true)));
}

#[test]
fn stacked_on_my_branches_excludes_another_authors_parent() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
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
        write(&mut connection, record);
    }
    let population =
        store::list_pull_requests(&mut connection, &repo.id).expect("population").len();
    assert!(population >= 4);
    let matched = matching(&mut connection, &PrQuery::StackedOnMyBranches("octocat".to_string()));
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, on_mine.id);
}

#[test]
fn stacked_on_my_branches_matches_a_registered_local_stack_branch() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let local = repository();
    let remote = provider_repository();
    store::persist_repository_provider_link(&mut connection, &local, &remote, BASE_TIMESTAMP)
        .expect("provider link");
    let saved = stack(
        "local-stack",
        local.canonical_git_dir.as_str(),
        vec![stack_node("local-base", "11")],
        Vec::new(),
    );
    let stack_engine = open_stack_engine(directory.path());
    store::StackGroup::new(&stack_engine).write_stack(&saved).expect("local stack");
    let stacks =
        store::StackGroup::new(&stack_engine).branches_by_repository().expect("stack index");
    let mut child =
        pull_request_for("d7", 7, Some("another"), None, PullRequestState::Open, &remote.id);
    child.facts.base_ref_name = Some("local-base".to_string());
    write(&mut connection, &child);
    let population =
        store::list_pull_requests(&mut connection, &remote.id).expect("population").len();
    assert!(population >= 1);
    let matched = matching_with_stacks(
        &mut connection,
        &PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string()),
        &stacks,
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].id, child.id);
}

#[test]
fn explicit_stack_login_does_not_match_another_users_local_branch() {
    const LOCAL_BASE_BRANCH: &str = "local-base";
    const OTHER_AUTHOR: &str = "another";
    const EXPLICIT_LOGIN: &str = "alice";

    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_provider(&mut connection);
    let local = repository();
    let remote = provider_repository();
    store::persist_repository_provider_link(&mut connection, &local, &remote, BASE_TIMESTAMP)
        .expect("provider link");
    let saved = stack(
        "local-stack",
        local.canonical_git_dir.as_str(),
        vec![stack_node(LOCAL_BASE_BRANCH, "11")],
        Vec::new(),
    );
    let stack_engine = open_stack_engine(directory.path());
    store::StackGroup::new(&stack_engine).write_stack(&saved).expect("local stack");
    let stacks =
        store::StackGroup::new(&stack_engine).branches_by_repository().expect("stack index");
    let mut parent =
        pull_request_for("f1", 1, Some(OTHER_AUTHOR), None, PullRequestState::Open, &remote.id);
    parent.facts.head_ref_name = Some(LOCAL_BASE_BRANCH.to_string());
    let mut child =
        pull_request_for("f2", 2, Some(OTHER_AUTHOR), None, PullRequestState::Open, &remote.id);
    child.facts.base_ref_name = Some(LOCAL_BASE_BRANCH.to_string());
    write(&mut connection, &parent);
    write(&mut connection, &child);

    let population =
        store::list_pull_requests(&mut connection, &remote.id).expect("population").len();
    assert!(population >= 2);
    let explicit = matching_with_stacks(
        &mut connection,
        &PrQuery::StackedOnMyBranches(EXPLICIT_LOGIN.to_string()),
        &stacks,
    );
    assert!(explicit.is_empty());
    let other = matching(&mut connection, &PrQuery::StackedOnMyBranches(OTHER_AUTHOR.to_string()));
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].id, child.id);
    let mine = matching_with_stacks(
        &mut connection,
        &PrQuery::StackedOnMyBranches(CURRENT_ACCOUNT_IDENTITY.to_string()),
        &stacks,
    );
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].id, child.id);
}

#[test]
fn account_scoped_upsert_rejects_a_record_that_transfers_an_existing_view() {
    const OTHER_ACCOUNT_SEED: &str = "e2";
    const OTHER_REMOTE_ACCOUNT_ID: &str = "other-account";

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    let mut other_account = provider_account();
    other_account.id = seeded_id(OTHER_ACCOUNT_SEED);
    other_account.remote_account_id = OTHER_REMOTE_ACCOUNT_ID.to_string();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");
    upsert_provider_account_for_schema(&mut connection, &other_account).expect("other account");

    let original = saved_pr_view(Some(&account.id));
    store::upsert_saved_pr_view_for_account(&mut connection, &account.id, &original)
        .expect("original view saved");

    let mut transferred = original.clone();
    transferred.provider_account_id = Some(other_account.id.clone());
    let result =
        store::upsert_saved_pr_view_for_account(&mut connection, &account.id, &transferred);
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == original.id.as_str()
    ));

    let stored = store::find_saved_pr_view(&mut connection, &original.id)
        .expect("view lookup")
        .expect("original view retained");
    assert_eq!(stored, original);
    assert_eq!(owned_view_count(&mut connection, &account.id), ONE_ROW);
    assert_eq!(owned_view_count(&mut connection, &other_account.id), 0);
}

#[test]
fn account_scoped_upsert_rejects_a_new_view_for_another_account() {
    const OTHER_ACCOUNT_SEED: &str = "e2";
    const OTHER_REMOTE_ACCOUNT_ID: &str = "other-account";
    const UNSCOPED_VIEW_SEED: &str = "e3";
    const UNSCOPED_VIEW_NAME: &str = "unscoped view";

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    let mut other_account = provider_account();
    other_account.id = seeded_id(OTHER_ACCOUNT_SEED);
    other_account.remote_account_id = OTHER_REMOTE_ACCOUNT_ID.to_string();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");
    upsert_provider_account_for_schema(&mut connection, &other_account).expect("other account");

    let foreign = saved_pr_view(Some(&other_account.id));
    let result = store::upsert_saved_pr_view_for_account(&mut connection, &account.id, &foreign);
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == foreign.id.as_str()
    ));
    assert!(
        store::find_saved_pr_view(&mut connection, &foreign.id).expect("view lookup").is_none()
    );

    let mut unscoped = saved_pr_view(None);
    unscoped.id = seeded_id(UNSCOPED_VIEW_SEED);
    unscoped.name = UNSCOPED_VIEW_NAME.to_string();
    let result = store::upsert_saved_pr_view_for_account(&mut connection, &account.id, &unscoped);
    assert!(matches!(
        result,
        Err(Error::SavedPrView {
            reason: SavedPrViewRejection::NotOwnedByAccount { view_id }
        }) if view_id == unscoped.id.as_str()
    ));
    assert!(
        store::find_saved_pr_view(&mut connection, &unscoped.id).expect("view lookup").is_none()
    );
}

#[test]
fn seeding_default_presets_never_exceeds_the_account_view_limit() {
    const SEEDED_AT: i64 = BASE_TIMESTAMP;
    const DELETED_FOR_RETRY: usize = DEFAULT_PRESET_COUNT;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let account = provider_account();
    upsert_provider_account_for_schema(&mut connection, &account).expect("account");

    let limit = usize::try_from(SAVED_PR_VIEW_LIST_LIMIT).expect("limit");
    for index in 0..limit {
        let mut view = saved_pr_view(Some(&account.id));
        view.id = seeded_id(&format!("{index:02x}"));
        view.name = format!("user view {index}");
        view.sort_order = i32::try_from(index).expect("sort order");
        store::upsert_saved_pr_view_for_account(&mut connection, &account.id, &view)
            .expect("user view written");
    }
    assert_eq!(owned_view_count(&mut connection, &account.id), limit);

    let outcome = store::seed_default_presets_once(&mut connection, &account, SEEDED_AT)
        .expect("seed at capacity");
    assert!(matches!(outcome, store::PresetSeedOutcome::Deferred));

    let after_seed = owned_view_count(&mut connection, &account.id);
    assert!(after_seed <= limit, "seeding exceeded the account view limit: {after_seed}");
    assert_eq!(after_seed, limit);

    let listed = store::load_saved_pr_views_owned_by_account(&mut connection, &account.id)
        .expect("owned listing");
    let listed_ids: Vec<RecordId> = listed.views.iter().map(|view| view.id.clone()).collect();
    assert_eq!(listed_ids.len(), limit);
    store::reorder_saved_pr_views(&mut connection, &account.id, &listed_ids, BASE_TIMESTAMP)
        .expect("reorder of the listed ids");

    let deleted: Vec<RecordId> = listed_ids.iter().take(DELETED_FOR_RETRY).cloned().collect();
    for id in &deleted {
        store::delete_saved_pr_view(&mut connection, &account.id, id).expect("view deleted");
    }
    assert_eq!(owned_view_count(&mut connection, &account.id), limit - deleted.len());

    let retry = store::seed_default_presets_once(&mut connection, &account, SEEDED_AT + 1)
        .expect("seed after freeing headroom");
    match retry {
        store::PresetSeedOutcome::Performed(seed) => assert_eq!(seed.seeded.len(), deleted.len()),
        other => panic!("a deferred seed must retry once headroom returns: {other:?}"),
    }
    assert_eq!(owned_view_count(&mut connection, &account.id), limit);
}

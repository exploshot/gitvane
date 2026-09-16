mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;

use crate::sql_support::{open_in, revert_through, scratch, seeded_id};

const LOGIN_CASE_VERSION: &str = "00000000000016";
const FIRST_PULL_REQUEST_SEED: &str = "a7";
const SECOND_PULL_REQUEST_SEED: &str = "b8";
const SECOND_PULL_REQUEST_NUMBER: i32 = 23;
const SECOND_REMOTE_PULL_REQUEST_ID: &str = "pr-23";
const REVIEWER_KIND_USER: &str = "user";

const LOGIN_OCTOCAT_MIXED: &str = "OctoCat";
const LOGIN_OCTOCAT_LOWER: &str = "octocat";

const REVIEW_STATE_REQUESTED: &str = "requested";
const REVIEW_STATE_APPROVED: &str = "approved";
const REVIEW_STATE_COMMENTED: &str = "commented";

const REVIEWER_LOGINS_FOR_PULL_REQUEST: &str =
    "SELECT reviewer_login FROM pull_request_reviewer WHERE pull_request_id = ?";
const FIRST_ACCOUNT_LOGIN: &str = "SELECT login FROM provider_account LIMIT 1";
const SET_ACCOUNT_LOGIN: &str = "UPDATE provider_account SET login = ?";

const REVIEWER_INSERT: &str =
    "INSERT INTO pull_request_reviewer (pull_request_id, reviewer_kind, reviewer_login, review_state) \
     VALUES (?, ?, ?, ?)";

#[derive(QueryableByName, Debug, PartialEq, Eq)]
struct RawReviewer {
    #[diesel(sql_type = diesel::sql_types::Text)]
    reviewer_login: String,
}

#[derive(QueryableByName, Debug, PartialEq, Eq)]
struct RawAccountLogin {
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    login: Option<String>,
}

fn insert_legacy_chain(connection: &mut SqliteConnection) {
    store::upsert_repository(connection, &sql_support::repository()).expect("repository written");
    store::upsert_worktree(connection, &sql_support::worktree()).expect("worktree written");
    store::upsert_provider_account(connection, &sql_support::provider_account())
        .expect("account written");
    store::upsert_provider_repository(connection, &sql_support::provider_repository())
        .expect("provider repository written");

    let mut first_pr = sql_support::pull_request(&sql_support::seeded_oid("aa"));
    first_pr.id = seeded_id(FIRST_PULL_REQUEST_SEED);
    store::upsert_pull_request(connection, &first_pr).expect("first pr written");

    let mut second_pr = sql_support::pull_request(&sql_support::seeded_oid("bb"));
    second_pr.id = seeded_id(SECOND_PULL_REQUEST_SEED);
    second_pr.number = SECOND_PULL_REQUEST_NUMBER;
    second_pr.remote_pull_request_id = SECOND_REMOTE_PULL_REQUEST_ID.to_string();
    store::upsert_pull_request(connection, &second_pr).expect("second pr written");
}

fn insert_reviewer_raw(
    connection: &mut SqliteConnection,
    pull_request_seed: &str,
    kind: &str,
    login: &str,
    state: &str,
) -> QueryResult<usize> {
    diesel::sql_query(REVIEWER_INSERT)
        .bind::<diesel::sql_types::Text, _>(seeded_id(pull_request_seed).as_str())
        .bind::<diesel::sql_types::Text, _>(kind)
        .bind::<diesel::sql_types::Text, _>(login)
        .bind::<diesel::sql_types::Text, _>(state)
        .execute(connection)
}

fn fetch_raw_reviewers(connection: &mut SqliteConnection, pull_request_seed: &str) -> Vec<String> {
    diesel::sql_query(REVIEWER_LOGINS_FOR_PULL_REQUEST)
        .bind::<diesel::sql_types::Text, _>(seeded_id(pull_request_seed).as_str())
        .load::<RawReviewer>(connection)
        .expect("raw query")
        .into_iter()
        .map(|row| row.reviewer_login)
        .collect()
}

fn fetch_raw_account_login(connection: &mut SqliteConnection) -> Option<String> {
    diesel::sql_query(FIRST_ACCOUNT_LOGIN)
        .load::<RawAccountLogin>(connection)
        .expect("raw account query")
        .pop()
        .expect("account row")
        .login
}

// see NGG-362
#[test]
fn upgrading_past_the_login_case_migration_lowercases_and_deduplicates_reviewers() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, LOGIN_CASE_VERSION);
    insert_legacy_chain(&mut connection);

    diesel::sql_query(SET_ACCOUNT_LOGIN)
        .bind::<diesel::sql_types::Text, _>(LOGIN_OCTOCAT_MIXED)
        .execute(&mut connection)
        .expect("update account login");

    insert_reviewer_raw(
        &mut connection,
        FIRST_PULL_REQUEST_SEED,
        REVIEWER_KIND_USER,
        LOGIN_OCTOCAT_MIXED,
        REVIEW_STATE_REQUESTED,
    )
    .expect("insert A mixed");
    insert_reviewer_raw(
        &mut connection,
        FIRST_PULL_REQUEST_SEED,
        REVIEWER_KIND_USER,
        LOGIN_OCTOCAT_LOWER,
        REVIEW_STATE_APPROVED,
    )
    .expect("insert A lower");

    insert_reviewer_raw(
        &mut connection,
        SECOND_PULL_REQUEST_SEED,
        REVIEWER_KIND_USER,
        LOGIN_OCTOCAT_LOWER,
        REVIEW_STATE_COMMENTED,
    )
    .expect("insert B lower");

    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    let first_raw = fetch_raw_reviewers(&mut connection, FIRST_PULL_REQUEST_SEED);
    assert_eq!(first_raw.len(), 1);
    assert_eq!(first_raw[0], LOGIN_OCTOCAT_LOWER);

    let second_raw = fetch_raw_reviewers(&mut connection, SECOND_PULL_REQUEST_SEED);
    assert_eq!(second_raw.len(), 1);
    assert_eq!(second_raw[0], LOGIN_OCTOCAT_LOWER);

    let account_login = fetch_raw_account_login(&mut connection);
    assert_eq!(account_login.as_deref(), Some(LOGIN_OCTOCAT_LOWER));
}

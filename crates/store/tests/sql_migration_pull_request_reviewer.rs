// see NGG-339
mod sql_support;

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;

use crate::sql_support::{
    added_names, apply_next_migration, catalog, open_in, revert_after, revert_through, scratch,
    seeded_id, user_table_names,
};

const REVIEWER_VERSION: &str = "00000000000014";
const REVIEWER_TABLE: &str = "pull_request_reviewer";
const REVIEWER_LOGIN_INDEX: &str = "pull_request_reviewer_login";
const INDEX_OBJECT_TYPE: &str = "index";
const ACCOUNT_SEED: &str = "c3";
const REPOSITORY_SEED: &str = "d4";
const FIRST_PULL_REQUEST_SEED: &str = "e5";
const SECOND_PULL_REQUEST_SEED: &str = "e6";
const CREDENTIAL: &str = "keychain:github.com/ngg";
const GIT_HOST: &str = "github.com";
const FULL_PATH: &str = "exploshot/ngg";
const HEAD_OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LEGACY_PULL_REQUESTS: usize = 2;
const REVIEWER_LOGIN: &str = "octocat";
const UNKNOWN_REVIEW_STATE: &str = "escalated";
const UNKNOWN_REVIEWER_KIND: &str = "robot";

const PROVIDER_ACCOUNT_INSERT_BEFORE_REVIEWERS: &str = "INSERT INTO provider_account \
     (id, provider_kind, deployment, host, remote_account_id, credential_reference) \
     VALUES ($1, 'github', 'cloud', $2, '4711', $3)";

const PROVIDER_REPOSITORY_INSERT_BEFORE_REVIEWERS: &str = "INSERT INTO provider_repository \
     (id, provider_account_id, remote_repository_id, display_name, full_path) \
     VALUES ($1, $2, '99001', $3, $4)";

const PULL_REQUEST_INSERT_BEFORE_REVIEWERS: &str = "INSERT INTO pull_request \
     (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, \
     fetched_at, base_oid, author, labels_json, review_decision, provider_updated_at) \
     VALUES ($1, $2, $3, $4, $5, 'open', $6, 0, NULL, NULL, NULL, NULL, NULL)";

const REVIEWER_INSERT: &str = "INSERT INTO pull_request_reviewer \
     (pull_request_id, reviewer_kind, reviewer_login, review_state) VALUES ($1, $2, $3, $4)";

fn insert_legacy_chain(connection: &mut SqliteConnection) {
    diesel::sql_query(PROVIDER_ACCOUNT_INSERT_BEFORE_REVIEWERS)
        .bind::<diesel::sql_types::Text, _>(seeded_id(ACCOUNT_SEED).as_str())
        .bind::<diesel::sql_types::Text, _>(GIT_HOST)
        .bind::<diesel::sql_types::Text, _>(CREDENTIAL)
        .execute(connection)
        .expect("legacy provider account inserted");

    diesel::sql_query(PROVIDER_REPOSITORY_INSERT_BEFORE_REVIEWERS)
        .bind::<diesel::sql_types::Text, _>(seeded_id(REPOSITORY_SEED).as_str())
        .bind::<diesel::sql_types::Text, _>(seeded_id(ACCOUNT_SEED).as_str())
        .bind::<diesel::sql_types::Text, _>(FULL_PATH)
        .bind::<diesel::sql_types::Text, _>(FULL_PATH)
        .execute(connection)
        .expect("legacy provider repository inserted");

    for (index, seed) in [FIRST_PULL_REQUEST_SEED, SECOND_PULL_REQUEST_SEED].iter().enumerate() {
        let number = i32::try_from(index + 1).expect("number fits i32");
        diesel::sql_query(PULL_REQUEST_INSERT_BEFORE_REVIEWERS)
            .bind::<diesel::sql_types::Text, _>(seeded_id(seed).as_str())
            .bind::<diesel::sql_types::Text, _>(seeded_id(REPOSITORY_SEED).as_str())
            .bind::<diesel::sql_types::Text, _>(format!("pr-{number}"))
            .bind::<diesel::sql_types::Integer, _>(number)
            .bind::<diesel::sql_types::Text, _>(format!("legacy pull request {number}"))
            .bind::<diesel::sql_types::Text, _>(HEAD_OID)
            .execute(connection)
            .expect("legacy pull request inserted");
    }
}

fn insert_reviewer(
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

fn pull_request_numbers(connection: &mut SqliteConnection) -> Vec<i32> {
    use store::sql_schema::pull_request::dsl;

    dsl::pull_request
        .order(dsl::number.asc())
        .select(dsl::number)
        .load::<i32>(connection)
        .expect("stored pull request numbers")
}

fn catalog_names(connection: &mut SqliteConnection, object_type: &str) -> Vec<String> {
    catalog::sqlite_master::table
        .filter(catalog::sqlite_master::object_type.eq(object_type.to_string()))
        .select(catalog::sqlite_master::name)
        .load::<String>(connection)
        .expect("catalog listing")
}

#[test]
fn upgrading_past_the_reviewer_migration_adds_the_table_to_a_populated_database() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, REVIEWER_VERSION);
    let before_tables = user_table_names(&mut connection);
    assert!(!before_tables.is_empty());
    assert!(
        !before_tables.iter().any(|name| name == REVIEWER_TABLE),
        "the reverted schema must not already carry {REVIEWER_TABLE}"
    );

    insert_legacy_chain(&mut connection);
    let before = pull_request_numbers(&mut connection);
    assert_eq!(
        before.len(),
        LEGACY_PULL_REQUESTS,
        "the migration must have legacy pull requests to carry forward"
    );

    assert_eq!(apply_next_migration(&mut connection), REVIEWER_VERSION);

    let after_tables = user_table_names(&mut connection);
    assert!(
        after_tables.iter().any(|name| name == REVIEWER_TABLE),
        "the migration must create {REVIEWER_TABLE}: {after_tables:?}"
    );
    assert_eq!(after_tables.len(), before_tables.len() + 1);
    assert_eq!(added_names(&after_tables, &before_tables), vec![REVIEWER_TABLE.to_string()]);
    assert!(catalog_names(&mut connection, INDEX_OBJECT_TYPE)
        .iter()
        .any(|name| name == REVIEWER_LOGIN_INDEX));
    assert_eq!(pull_request_numbers(&mut connection), before);
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    let existing =
        store::list_pull_request_reviewers(&mut connection, &seeded_id(FIRST_PULL_REQUEST_SEED))
            .expect("reviewers for a pre-migration pull request");
    assert_eq!(
        pull_request_numbers(&mut connection).len(),
        LEGACY_PULL_REQUESTS,
        "the reviewer listing is only meaningful with pull requests present"
    );
    assert!(
        existing.is_empty(),
        "a pull request cached before the migration has no reviewers yet: {existing:?}"
    );
}

#[test]
fn the_reviewer_table_rejects_a_state_or_a_kind_outside_its_closed_set() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, REVIEWER_VERSION);
    insert_legacy_chain(&mut connection);
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");

    let accepted = insert_reviewer(
        &mut connection,
        FIRST_PULL_REQUEST_SEED,
        "user",
        REVIEWER_LOGIN,
        "requested",
    );
    assert_eq!(accepted.expect("a known reviewer kind and state must be accepted"), 1);

    let duplicate = insert_reviewer(
        &mut connection,
        FIRST_PULL_REQUEST_SEED,
        "user",
        REVIEWER_LOGIN,
        "approved",
    );
    assert!(duplicate.is_err(), "one row per pull request, kind and login");

    let bad_state = insert_reviewer(
        &mut connection,
        SECOND_PULL_REQUEST_SEED,
        "user",
        REVIEWER_LOGIN,
        UNKNOWN_REVIEW_STATE,
    );
    assert!(bad_state.is_err(), "{UNKNOWN_REVIEW_STATE} is outside the migrated closed set");

    let bad_kind = insert_reviewer(
        &mut connection,
        SECOND_PULL_REQUEST_SEED,
        UNKNOWN_REVIEWER_KIND,
        REVIEWER_LOGIN,
        "requested",
    );
    assert!(bad_kind.is_err(), "{UNKNOWN_REVIEWER_KIND} is outside the migrated closed set");
}

#[test]
fn deleting_a_pull_request_deletes_its_reviewer_rows() {
    use store::sql_schema::pull_request::dsl as pull_request_dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, REVIEWER_VERSION);
    insert_legacy_chain(&mut connection);
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");
    insert_reviewer(&mut connection, FIRST_PULL_REQUEST_SEED, "user", REVIEWER_LOGIN, "requested")
        .expect("reviewer inserted");
    insert_reviewer(&mut connection, SECOND_PULL_REQUEST_SEED, "team", REVIEWER_LOGIN, "requested")
        .expect("team reviewer inserted");

    let first_id = seeded_id(FIRST_PULL_REQUEST_SEED);
    let second_id = seeded_id(SECOND_PULL_REQUEST_SEED);
    assert_eq!(
        store::list_pull_request_reviewers(&mut connection, &first_id).expect("first").len(),
        1
    );
    assert_eq!(
        store::list_pull_request_reviewers(&mut connection, &second_id).expect("second").len(),
        1
    );

    let removed = diesel::delete(
        pull_request_dsl::pull_request.filter(pull_request_dsl::id.eq(first_id.as_str())),
    )
    .execute(&mut connection)
    .expect("pull request deleted");
    assert_eq!(removed, 1);

    let orphans =
        store::list_pull_request_reviewers(&mut connection, &first_id).expect("orphan listing");
    let survivors =
        store::list_pull_request_reviewers(&mut connection, &second_id).expect("survivor listing");
    assert_eq!(survivors.len(), 1, "an unrelated reviewer row must survive the cascade");
    assert!(orphans.is_empty(), "a deleted pull request must take its reviewers: {orphans:?}");
}

#[test]
fn reverting_the_reviewer_migration_drops_the_table_and_index_and_keeps_every_pull_request() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    revert_through(&mut connection, REVIEWER_VERSION);
    insert_legacy_chain(&mut connection);
    connection.run_pending_migrations(store::MIGRATIONS).expect("reapply pending migrations");
    insert_reviewer(&mut connection, FIRST_PULL_REQUEST_SEED, "user", REVIEWER_LOGIN, "requested")
        .expect("reviewer inserted");
    revert_after(&mut connection, REVIEWER_VERSION);

    let seeded_tables = user_table_names(&mut connection);
    assert!(seeded_tables.iter().any(|name| name == REVIEWER_TABLE));
    let seeded_indexes = catalog_names(&mut connection, INDEX_OBJECT_TYPE);
    assert!(!seeded_indexes.is_empty());
    assert!(seeded_indexes.iter().any(|name| name == REVIEWER_LOGIN_INDEX));
    let before = pull_request_numbers(&mut connection);
    assert_eq!(before.len(), LEGACY_PULL_REQUESTS);

    revert_through(&mut connection, REVIEWER_VERSION);

    let reverted_tables = user_table_names(&mut connection);
    assert!(!reverted_tables.is_empty());
    assert!(
        !reverted_tables.iter().any(|name| name == REVIEWER_TABLE),
        "the down must drop {REVIEWER_TABLE}: {reverted_tables:?}"
    );
    let reverted_indexes = catalog_names(&mut connection, INDEX_OBJECT_TYPE);
    assert!(!reverted_indexes.is_empty());
    assert!(
        !reverted_indexes.iter().any(|name| name == REVIEWER_LOGIN_INDEX),
        "the down must drop {REVIEWER_LOGIN_INDEX}: {reverted_indexes:?}"
    );
    assert_eq!(reverted_tables.len(), seeded_tables.len() - 1);
    assert_eq!(added_names(&seeded_tables, &reverted_tables), vec![REVIEWER_TABLE.to_string()]);
    assert_eq!(
        pull_request_numbers(&mut connection),
        before,
        "reverting must not touch the pull requests the reviewers pointed at"
    );
}

// see NGG-329

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;

use crate::sql_support::{
    PROVIDER_ACCOUNT_ID_SEED, PULL_REQUEST_ID_SEED, added_names, apply_next_migration, catalog,
    open_before_durable, revert_after, revert_through, scratch,
    seed_chain_before_review_publication, seeded_id, seeded_oid, user_table_names,
};

const INBOX_VERSION: &str = "00000000000017";
const INBOX_TABLES: [&str; 5] = [
    "pull_request_inbox_entry",
    "pull_request_inbox_state",
    "saved_pr_inbox_filter",
    "pr_inbox_last_used_filter",
    "conditional_request_validator",
];
const INBOX_ENTRY_INDEX: &str = "pull_request_inbox_entry_pull_request";
const INDEX_OBJECT_TYPE: &str = "index";
const HEAD_SEED: &str = "aa";
const ACCOUNT_SCOPE: &str = "github.com/4711";
const REQUEST_KEY: &str = "https://api.github.com/user/pulls";
const OTHER_REQUEST_KEY: &str = "https://api.github.com/user/issues";
const THIRD_REQUEST_KEY: &str = "https://api.github.com/user/repos";
const VALIDATOR_INSERT: &str = "INSERT INTO conditional_request_validator \
     (account_scope, request_key, etag, last_modified, stored_at) VALUES ($1, $2, $3, $4, 0)";

fn catalog_names(connection: &mut SqliteConnection, object_type: &str) -> Vec<String> {
    catalog::sqlite_master::table
        .filter(catalog::sqlite_master::object_type.eq(object_type.to_string()))
        .select(catalog::sqlite_master::name)
        .load::<String>(connection)
        .expect("catalog listing")
}

fn pull_request_ids(connection: &mut SqliteConnection) -> Vec<String> {
    use store::sql_schema::pull_request::dsl;

    dsl::pull_request.order(dsl::id.asc()).select(dsl::id).load::<String>(connection).expect("ids")
}

fn insert_validator(
    connection: &mut SqliteConnection,
    request_key: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> QueryResult<usize> {
    diesel::sql_query(VALIDATOR_INSERT)
        .bind::<diesel::sql_types::Text, _>(ACCOUNT_SCOPE)
        .bind::<diesel::sql_types::Text, _>(request_key)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(etag)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(last_modified)
        .execute(connection)
}

#[test]
fn upgrading_past_the_inbox_migration_adds_its_tables_to_a_populated_database() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, INBOX_VERSION);
    let before_tables = user_table_names(&mut connection);
    assert!(!before_tables.is_empty());
    for table in INBOX_TABLES {
        assert!(
            !before_tables.iter().any(|name| name == table),
            "the reverted schema must not already carry {table}"
        );
    }

    seed_chain_before_review_publication(&mut connection, &seeded_oid(HEAD_SEED));
    let before = pull_request_ids(&mut connection);
    assert_eq!(before, vec![seeded_id(PULL_REQUEST_ID_SEED).as_str().to_string()]);

    assert_eq!(apply_next_migration(&mut connection), INBOX_VERSION);

    let after_tables = user_table_names(&mut connection);
    for table in INBOX_TABLES {
        assert!(
            after_tables.iter().any(|name| name == table),
            "the migration must create {table}: {after_tables:?}"
        );
    }
    assert_eq!(after_tables.len(), before_tables.len() + INBOX_TABLES.len());
    let mut expected_added: Vec<String> =
        INBOX_TABLES.iter().map(|name| name.to_string()).collect();
    expected_added.sort();
    assert_eq!(added_names(&after_tables, &before_tables), expected_added);
    assert!(
        catalog_names(&mut connection, INDEX_OBJECT_TYPE)
            .iter()
            .any(|name| name == INBOX_ENTRY_INDEX)
    );
    assert_eq!(pull_request_ids(&mut connection), before);
    crate::sql_support::apply_remaining_historical_migrations(&mut connection);
    connection.run_pending_migrations(store::MIGRATIONS).expect("current migrations");

    let listing = store::list_pull_request_inbox(
        &mut connection,
        &[seeded_id(PROVIDER_ACCOUNT_ID_SEED)],
        store::PullRequestInboxBucket::Authored,
        &shared_types::PrInboxFilter { query: None, include_drafts: true },
        shared_types::PR_INBOX_LIST_LIMIT,
        &store::StackBranchIndex::new(),
    )
    .expect("inbox listed after upgrade");
    assert_eq!(pull_request_ids(&mut connection).len(), 1);
    assert!(listing.rows.is_empty(), "a cached pull request is not inbox membership: {listing:?}");
}

#[test]
fn the_validator_table_requires_at_least_one_validator() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    assert_eq!(
        insert_validator(&mut connection, REQUEST_KEY, Some("\"etag\""), None).expect("etag row"),
        1
    );
    assert_eq!(
        insert_validator(&mut connection, OTHER_REQUEST_KEY, None, Some("yesterday"))
            .expect("last-modified row"),
        1
    );
    assert!(
        insert_validator(&mut connection, REQUEST_KEY, Some("\"other\""), None).is_err(),
        "one row per account scope and request key"
    );
    assert!(
        insert_validator(&mut connection, THIRD_REQUEST_KEY, None, None).is_err(),
        "a row without any validator is outside the migrated check"
    );
    let stored: i64 = diesel::select(diesel::dsl::sql::<diesel::sql_types::BigInt>(&format!(
        "(SELECT COUNT(*) FROM conditional_request_validator WHERE account_scope = \
         '{ACCOUNT_SCOPE}')"
    )))
    .get_result(&mut connection)
    .expect("validator count");
    assert_eq!(stored, 2);
}

#[test]
fn reverting_the_inbox_migration_drops_its_tables_and_index_and_keeps_every_pull_request() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    seed_chain_before_review_publication(&mut connection, &seeded_oid(HEAD_SEED));
    insert_validator(&mut connection, REQUEST_KEY, Some("\"etag\""), None).expect("validator row");
    revert_after(&mut connection, INBOX_VERSION);

    let seeded_tables = user_table_names(&mut connection);
    assert!(INBOX_TABLES.iter().all(|table| seeded_tables.iter().any(|name| name == table)));
    let seeded_indexes = catalog_names(&mut connection, INDEX_OBJECT_TYPE);
    assert!(seeded_indexes.iter().any(|name| name == INBOX_ENTRY_INDEX));
    let before = pull_request_ids(&mut connection);
    assert_eq!(before.len(), 1);

    revert_through(&mut connection, INBOX_VERSION);

    let reverted_tables = user_table_names(&mut connection);
    assert!(!reverted_tables.is_empty());
    for table in INBOX_TABLES {
        assert!(
            !reverted_tables.iter().any(|name| name == table),
            "the down must drop {table}: {reverted_tables:?}"
        );
    }
    let reverted_indexes = catalog_names(&mut connection, INDEX_OBJECT_TYPE);
    assert!(!reverted_indexes.is_empty());
    assert!(!reverted_indexes.iter().any(|name| name == INBOX_ENTRY_INDEX));
    assert_eq!(reverted_tables.len(), seeded_tables.len() - INBOX_TABLES.len());
    let mut expected_dropped: Vec<String> =
        INBOX_TABLES.iter().map(|name| name.to_string()).collect();
    expected_dropped.sort();
    assert_eq!(added_names(&seeded_tables, &reverted_tables), expected_dropped);
    assert_eq!(pull_request_ids(&mut connection), before);
}

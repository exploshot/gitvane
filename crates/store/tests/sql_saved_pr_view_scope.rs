// see NGG-44

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use shared_types::{PrQuery, PrQueryState};
use store::{open_migrated, sql_database_path};

use crate::sql_support::{
    insert_provider_account_before_login, insert_provider_repository_before_full_path, open_in,
    provider_account, provider_repository, saved_pr_view, scratch, seeded_id,
};

const ACCOUNT1_VIEW_POPULATION: usize = 2;
const ACCOUNT2_VIEW_POPULATION: usize = 1;
const ACCOUNT1_VIEW_POPULATION_AFTER_DELETE: usize = 0;
const LEGACY_VIEW_POPULATION: usize = 1;
const LEGACY_MATCH_POPULATION: usize = 1;
const SHARED_NAME_VIEW_POPULATION: usize = 2;

#[test]
fn the_upgraded_table_preserves_every_pre_existing_saved_view() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = SqliteConnection::establish(path.to_str().expect("valid path"))
        .expect("raw connection established");

    connection.batch_execute("PRAGMA foreign_keys = ON;").expect("foreign keys");
    connection
        .batch_execute(include_str!("../migrations/00000000000001_initial/up.sql"))
        .expect("migration 1");
    connection
        .batch_execute(include_str!("../migrations/00000000000002_pull_request_sync_state/up.sql"))
        .expect("migration 2");
    connection
        .batch_execute(include_str!(
            "../migrations/00000000000003_pull_request_rich_projection/up.sql"
        ))
        .expect("migration 3");
    connection
        .batch_execute(include_str!(
            "../migrations/00000000000004_saved_pr_view_filter_indexes/up.sql"
        ))
        .expect("migration 4");
    connection
        .batch_execute(
            "CREATE TABLE __diesel_schema_migrations ( \
                 version VARCHAR(50) PRIMARY KEY NOT NULL, \
                 run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP \
             ); \
             INSERT INTO __diesel_schema_migrations (version) VALUES \
                 ('00000000000001'), ('00000000000002'), ('00000000000003'), ('00000000000004');",
        )
        .expect("recorded migrations 1-4");

    let id1 = seeded_id("11");
    let id2 = seeded_id("22");
    let name1 = "Pre-existing View One";
    let name2 = "Pre-existing View Two";
    let filter1 = r#"{"state_equals":"open"}"#;
    let filter2 = r#"{"state_equals":"closed"}"#;
    let sort1 = 10;
    let sort2 = 20;
    let updated1 = 1_700_000_110;
    let updated2 = 1_700_000_210;

    diesel::sql_query(
        "INSERT INTO saved_pr_view (id, name, validated_filter_json, sort_order, updated_at) \
         VALUES ($1, $2, $3, $4, $5), ($6, $7, $8, $9, $10)",
    )
    .bind::<diesel::sql_types::Text, _>(id1.as_str())
    .bind::<diesel::sql_types::Text, _>(name1)
    .bind::<diesel::sql_types::Text, _>(filter1)
    .bind::<diesel::sql_types::Integer, _>(sort1)
    .bind::<diesel::sql_types::BigInt, _>(updated1)
    .bind::<diesel::sql_types::Text, _>(id2.as_str())
    .bind::<diesel::sql_types::Text, _>(name2)
    .bind::<diesel::sql_types::Text, _>(filter2)
    .bind::<diesel::sql_types::Integer, _>(sort2)
    .bind::<diesel::sql_types::BigInt, _>(updated2)
    .execute(&mut connection)
    .expect("pre-existing saved views inserted");

    const PRE_EXISTING_POPULATION: usize = 2;
    drop(connection);

    let mut upgraded = open_migrated(&path).expect("upgraded to migration 5");
    let loaded = store::load_saved_pr_views(&mut upgraded).expect("loaded views");

    assert_eq!(loaded.views.len(), PRE_EXISTING_POPULATION);
    assert!(loaded.rejected.is_empty());

    let row1 = loaded.views.iter().find(|v| v.id == id1).expect("row 1 preserved");
    assert_eq!(row1.id, id1);
    assert_eq!(row1.provider_account_id, None);
    assert_eq!(row1.name, name1);
    assert_eq!(row1.filter, PrQuery::State(PrQueryState::Open));
    assert_eq!(row1.sort_order, sort1);
    assert_eq!(row1.updated_at, updated1);

    let row2 = loaded.views.iter().find(|v| v.id == id2).expect("row 2 preserved");
    assert_eq!(row2.id, id2);
    assert_eq!(row2.provider_account_id, None);
    assert_eq!(row2.name, name2);
    assert_eq!(row2.filter, PrQuery::State(PrQueryState::Closed));
    assert_eq!(row2.sort_order, sort2);
    assert_eq!(row2.updated_at, updated2);
}

#[test]
fn the_upgraded_table_scopes_name_uniqueness_per_account() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    store::upsert_provider_account(&mut connection, &account1).expect("account1");
    store::upsert_provider_account(&mut connection, &account2).expect("account2");

    let shared_name = "Assigned to me";

    let mut view1 = saved_pr_view(Some(&account1.id));
    view1.id = seeded_id("f1");
    view1.name = shared_name.to_string();
    store::upsert_saved_pr_view(&mut connection, &view1).expect("view1 for account1 inserted");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("f2");
    view2.name = shared_name.to_string();
    store::upsert_saved_pr_view(&mut connection, &view2)
        .expect("view2 for account2 with same name now succeeds");

    const SCOPED_VIEWS_COUNT: usize = 2;
    let all = store::load_saved_pr_views(&mut connection).expect("loaded views");
    assert_eq!(all.views.len(), SCOPED_VIEWS_COUNT);

    let mut duplicate_for_account1 = saved_pr_view(Some(&account1.id));
    duplicate_for_account1.id = seeded_id("f3");
    duplicate_for_account1.name = shared_name.to_string();
    let duplicate_result = store::upsert_saved_pr_view(&mut connection, &duplicate_for_account1);
    assert!(duplicate_result.is_err(), "duplicate name in same account must fail");
}

#[test]
fn the_downgrade_restores_the_migration_one_schema() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");

    let migration5_down = include_str!("../migrations/00000000000005_saved_pr_view_scope/down.sql");
    connection.batch_execute(migration5_down).expect("migration 5 down executed");

    #[derive(QueryableByName, Debug)]
    struct TableInfo {
        #[diesel(sql_type = diesel::sql_types::Text)]
        name: String,
    }

    let columns: Vec<TableInfo> = diesel::sql_query("PRAGMA table_info(saved_pr_view);")
        .load(&mut connection)
        .expect("table_info loaded");

    const MIGRATION1_COLUMN_COUNT: usize = 5;
    assert_eq!(columns.len(), MIGRATION1_COLUMN_COUNT);

    let column_names: Vec<&str> = columns.iter().map(|col| col.name.as_str()).collect();
    let expected_column_names = ["id", "name", "validated_filter_json", "sort_order", "updated_at"];
    assert_eq!(column_names, expected_column_names);

    let id1 = seeded_id("31");
    let id2 = seeded_id("32");
    let duplicate_name = "Global Unique Name";
    let filter = r#"{"state_equals":"open"}"#;

    diesel::sql_query(
        "INSERT INTO saved_pr_view (id, name, validated_filter_json, sort_order, updated_at) \
         VALUES ($1, $2, $3, 1, 100)",
    )
    .bind::<diesel::sql_types::Text, _>(id1.as_str())
    .bind::<diesel::sql_types::Text, _>(duplicate_name)
    .bind::<diesel::sql_types::Text, _>(filter)
    .execute(&mut connection)
    .expect("first row inserted");

    let duplicate_insert = diesel::sql_query(
        "INSERT INTO saved_pr_view (id, name, validated_filter_json, sort_order, updated_at) \
         VALUES ($1, $2, $3, 2, 200)",
    )
    .bind::<diesel::sql_types::Text, _>(id2.as_str())
    .bind::<diesel::sql_types::Text, _>(duplicate_name)
    .bind::<diesel::sql_types::Text, _>(filter)
    .execute(&mut connection);

    assert!(
        duplicate_insert.is_err(),
        "global uniqueness on name must be enforced after downgrade"
    );
}

#[test]
fn the_downgrade_resolves_a_name_collision_deterministically() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    store::upsert_provider_account(&mut connection, &account1).expect("account1");
    store::upsert_provider_account(&mut connection, &account2).expect("account2");

    let colliding_name = "Colliding View";
    let older_id = seeded_id("41");
    let newer_id = seeded_id("42");
    let older_updated_at = 1_700_000_100;
    let newer_updated_at = 1_700_000_200;

    let mut view_older = saved_pr_view(Some(&account1.id));
    view_older.id = older_id.clone();
    view_older.name = colliding_name.to_string();
    view_older.updated_at = older_updated_at;
    store::upsert_saved_pr_view(&mut connection, &view_older).expect("older view");

    let mut view_newer = saved_pr_view(Some(&account2.id));
    view_newer.id = newer_id.clone();
    view_newer.name = colliding_name.to_string();
    view_newer.updated_at = newer_updated_at;
    store::upsert_saved_pr_view(&mut connection, &view_newer).expect("newer view");

    #[derive(QueryableByName, Debug)]
    struct ViewRow {
        #[diesel(sql_type = diesel::sql_types::Text)]
        id: String,
        #[diesel(sql_type = diesel::sql_types::Text)]
        _name: String,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        updated_at: i64,
    }

    let all_views_before: Vec<ViewRow> = diesel::sql_query(
        "SELECT id, name as _name, updated_at FROM saved_pr_view WHERE name = $1",
    )
    .bind::<diesel::sql_types::Text, _>(colliding_name)
    .load(&mut connection)
    .expect("load views before");
    const COLLISION_POPULATION: usize = 2;
    assert_eq!(all_views_before.len(), COLLISION_POPULATION);

    let migration5_down = include_str!("../migrations/00000000000005_saved_pr_view_scope/down.sql");
    connection.batch_execute(migration5_down).expect("migration 5 down executed");

    let remaining: Vec<ViewRow> = diesel::sql_query(
        "SELECT id, name as _name, updated_at FROM saved_pr_view WHERE name = $1",
    )
    .bind::<diesel::sql_types::Text, _>(colliding_name)
    .load(&mut connection)
    .expect("load remaining views");

    assert_eq!(remaining.len(), 1, "exactly one row should survive the collision resolution");
    assert_eq!(remaining[0].id, newer_id.as_str(), "row with latest updated_at must survive");
    assert_eq!(remaining[0].updated_at, newer_updated_at);
}

#[test]
fn deleting_an_account_removes_its_saved_views() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let account1 = provider_account();
    let mut account2 = provider_account();
    account2.id = seeded_id("e2");
    account2.remote_account_id = "other-account".to_string();
    store::upsert_provider_account(&mut connection, &account1).expect("account1");
    store::upsert_provider_account(&mut connection, &account2).expect("account2");

    let mut view1a = saved_pr_view(Some(&account1.id));
    view1a.id = seeded_id("51");
    view1a.name = "Account 1 View A".to_string();
    store::upsert_saved_pr_view(&mut connection, &view1a).expect("view1a");

    let mut view1b = saved_pr_view(Some(&account1.id));
    view1b.id = seeded_id("52");
    view1b.name = "Account 1 View B".to_string();
    store::upsert_saved_pr_view(&mut connection, &view1b).expect("view1b");

    let mut view2 = saved_pr_view(Some(&account2.id));
    view2.id = seeded_id("53");
    view2.name = "Account 2 View".to_string();
    store::upsert_saved_pr_view(&mut connection, &view2).expect("view2");

    let views_acc1_before = store::load_saved_pr_views_for_account(&mut connection, &account1.id)
        .expect("loaded account 1");
    assert_eq!(views_acc1_before.views.len(), ACCOUNT1_VIEW_POPULATION);

    let views_acc2_before = store::load_saved_pr_views_for_account(&mut connection, &account2.id)
        .expect("loaded account 2");
    assert_eq!(views_acc2_before.views.len(), ACCOUNT2_VIEW_POPULATION);

    diesel::sql_query("DELETE FROM provider_account WHERE id = $1")
        .bind::<diesel::sql_types::Text, _>(account1.id.as_str())
        .execute(&mut connection)
        .expect("account 1 deleted");

    let views_acc1_after = store::load_saved_pr_views_for_account(&mut connection, &account1.id)
        .expect("loaded account 1 after delete");
    assert_eq!(views_acc1_after.views.len(), ACCOUNT1_VIEW_POPULATION_AFTER_DELETE);

    let views_acc2_after = store::load_saved_pr_views_for_account(&mut connection, &account2.id)
        .expect("loaded account 2 after delete");
    assert_eq!(views_acc2_after.views.len(), ACCOUNT2_VIEW_POPULATION);
    assert_eq!(views_acc2_after.views[0].id, view2.id);
}

#[test]
fn a_pre_migration_unscoped_view_is_evaluable_afterwards() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = SqliteConnection::establish(path.to_str().expect("valid path"))
        .expect("raw connection established");

    connection.batch_execute("PRAGMA foreign_keys = ON;").expect("foreign keys");
    connection
        .batch_execute(include_str!("../migrations/00000000000001_initial/up.sql"))
        .expect("migration 1");
    connection
        .batch_execute(include_str!("../migrations/00000000000002_pull_request_sync_state/up.sql"))
        .expect("migration 2");
    connection
        .batch_execute(include_str!(
            "../migrations/00000000000003_pull_request_rich_projection/up.sql"
        ))
        .expect("migration 3");
    connection
        .batch_execute(include_str!(
            "../migrations/00000000000004_saved_pr_view_filter_indexes/up.sql"
        ))
        .expect("migration 4");
    connection
        .batch_execute(
            "CREATE TABLE __diesel_schema_migrations ( \
                 version VARCHAR(50) PRIMARY KEY NOT NULL, \
                 run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP \
             ); \
             INSERT INTO __diesel_schema_migrations (version) VALUES \
                 ('00000000000001'), ('00000000000002'), ('00000000000003'), ('00000000000004');",
        )
        .expect("recorded migrations 1-4");

    let account = provider_account();
    let repository = provider_repository();
    insert_provider_account_before_login(&mut connection, &account).expect("account inserted");
    insert_provider_repository_before_full_path(&mut connection, &repository)
        .expect("repository inserted");

    let pr1 = crate::sql_support::pull_request(&crate::sql_support::seeded_oid("a1"));
    let mut pr2 = crate::sql_support::pull_request(&crate::sql_support::seeded_oid("a2"));
    pr2.id = seeded_id("92");
    pr2.number = 2;
    pr2.remote_pull_request_id = "pr-23".to_string();
    pr2.state = store::PullRequestState::Closed;
    insert_pull_request_before_review_publication(&mut connection, &pr1);
    insert_pull_request_before_review_publication(&mut connection, &pr2);

    let pre_view_id = seeded_id("41");
    let pre_view_name = "legacy open prs";
    let pre_view_filter = r#"{"state_equals":"open"}"#;
    diesel::sql_query(
        "INSERT INTO saved_pr_view (id, name, validated_filter_json, sort_order, updated_at) \
         VALUES ($1, $2, $3, 0, 1000)",
    )
    .bind::<diesel::sql_types::Text, _>(pre_view_id.as_str())
    .bind::<diesel::sql_types::Text, _>(pre_view_name)
    .bind::<diesel::sql_types::Text, _>(pre_view_filter)
    .execute(&mut connection)
    .expect("legacy view inserted");

    drop(connection);

    let mut upgraded = open_migrated(&path).expect("upgraded to migration 5");

    let loaded = store::load_saved_pr_views_for_account(&mut upgraded, &account.id)
        .expect("loaded for account");
    assert_eq!(loaded.views.len(), LEGACY_VIEW_POPULATION);
    assert_eq!(loaded.views[0].id, pre_view_id);
    assert_eq!(loaded.views[0].provider_account_id, None);

    let matched = store::list_pull_requests_matching_saved_view(
        &mut upgraded,
        &account.id,
        &pre_view_id,
        &store::StackBranchIndex::new(),
    )
    .expect("evaluated saved view");
    assert_eq!(matched.pull_requests.len(), LEGACY_MATCH_POPULATION);
    assert_eq!(matched.pull_requests[0].id, pr1.id);
    assert!(!matched.truncated);
}

fn insert_pull_request_before_review_publication(
    connection: &mut SqliteConnection,
    pull_request: &store::PullRequestRecord,
) {
    diesel::sql_query(
        "INSERT INTO pull_request (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid, fetched_at, base_oid, author, labels_json, review_decision, provider_updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, NULL, NULL)",
    )
    .bind::<diesel::sql_types::Text, _>(pull_request.id.as_str())
    .bind::<diesel::sql_types::Text, _>(pull_request.provider_repository_id.as_str())
    .bind::<diesel::sql_types::Text, _>(pull_request.remote_pull_request_id.as_str())
    .bind::<diesel::sql_types::Integer, _>(pull_request.number)
    .bind::<diesel::sql_types::Text, _>(pull_request.title.as_str())
    .bind::<diesel::sql_types::Text, _>(pull_request.state.as_str())
    .bind::<diesel::sql_types::Text, _>(pull_request.head_oid.as_str())
    .bind::<diesel::sql_types::BigInt, _>(pull_request.fetched_at)
    .execute(connection)
    .expect("historical pull request inserted");
}

#[test]
fn an_unscoped_view_and_an_account_scoped_view_may_share_the_same_name() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let account = provider_account();
    store::upsert_provider_account(&mut connection, &account).expect("account inserted");

    let shared_name = "Common View";

    let mut unscoped_view = saved_pr_view(None);
    unscoped_view.id = seeded_id("61");
    unscoped_view.name = shared_name.to_string();
    store::upsert_saved_pr_view(&mut connection, &unscoped_view).expect("unscoped view inserted");

    let mut scoped_view = saved_pr_view(Some(&account.id));
    scoped_view.id = seeded_id("62");
    scoped_view.name = shared_name.to_string();
    store::upsert_saved_pr_view(&mut connection, &scoped_view).expect("scoped view inserted");

    let all_views = store::load_saved_pr_views(&mut connection).expect("loaded views");
    assert_eq!(all_views.views.len(), SHARED_NAME_VIEW_POPULATION);

    let mut second_unscoped = saved_pr_view(None);
    second_unscoped.id = seeded_id("63");
    second_unscoped.name = shared_name.to_string();
    let second_unscoped_result = store::upsert_saved_pr_view(&mut connection, &second_unscoped);
    assert!(second_unscoped_result.is_err());
}

#[test]
fn the_database_unique_constraint_rejects_duplicate_account_and_name_directly() {
    let directory = scratch();
    let mut connection = open_in(directory.path());

    let account = provider_account();
    store::upsert_provider_account(&mut connection, &account).expect("account inserted");

    let shared_name = "Direct DB Unique View";
    let filter_json = r#"{"state":"open"}"#;

    diesel::sql_query(
        "INSERT INTO saved_pr_view (id, provider_account_id, name, validated_filter_json, sort_order, updated_at) \
         VALUES ($1, $2, $3, $4, 0, 1000)",
    )
    .bind::<diesel::sql_types::Text, _>("11111111111111111111111111111111")
    .bind::<diesel::sql_types::Text, _>(account.id.as_str())
    .bind::<diesel::sql_types::Text, _>(shared_name)
    .bind::<diesel::sql_types::Text, _>(filter_json)
    .execute(&mut connection)
    .expect("first direct insert succeeded");

    let second_insert_result = diesel::sql_query(
        "INSERT INTO saved_pr_view (id, provider_account_id, name, validated_filter_json, sort_order, updated_at) \
         VALUES ($1, $2, $3, $4, 0, 1000)",
    )
    .bind::<diesel::sql_types::Text, _>("22222222222222222222222222222222")
    .bind::<diesel::sql_types::Text, _>(account.id.as_str())
    .bind::<diesel::sql_types::Text, _>(shared_name)
    .bind::<diesel::sql_types::Text, _>(filter_json)
    .execute(&mut connection);

    assert!(second_insert_result.is_err());
}

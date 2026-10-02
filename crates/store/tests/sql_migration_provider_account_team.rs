// see NGG-359

use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_types::{ViewerTeam, ViewerTeams};

use crate::sql_support::{
    PROVIDER_ACCOUNT_ID_SEED, added_names, apply_next_migration, catalog,
    insert_provider_account_before_origin, open_before_durable, provider_account, revert_after,
    revert_through, scratch, seeded_id, user_table_names,
};

const TEAM_VERSION: &str = "00000000000018";
const TEAM_TABLE: &str = "provider_account_team";
const REFRESH_TABLE: &str = "provider_account_team_refresh";
const MIGRATION_TABLES: [&str; 2] = [TEAM_TABLE, REFRESH_TABLE];
const REFRESHED_AT: i64 = 1_700_000_000;
const TEAM_SLUG_INDEX: &str = "provider_account_team_slug";
const INDEX_OBJECT_TYPE: &str = "index";
const ORGANIZATION: &str = "exploshot";
const TEAM_INSERT: &str = "INSERT INTO provider_account_team \
     (provider_account_id, organization_login, team_slug) VALUES ($1, $2, $3)";
const REFRESH_INSERT: &str = "INSERT INTO provider_account_team_refresh \
     (provider_account_id, refreshed_at) VALUES ($1, $2)";

fn insert_refresh(connection: &mut SqliteConnection, refreshed_at: i64) -> QueryResult<usize> {
    diesel::sql_query(REFRESH_INSERT)
        .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_ACCOUNT_ID_SEED).as_str())
        .bind::<diesel::sql_types::BigInt, _>(refreshed_at)
        .execute(connection)
}

fn insert_team(
    connection: &mut SqliteConnection,
    organization: &str,
    slug: &str,
) -> QueryResult<usize> {
    diesel::sql_query(TEAM_INSERT)
        .bind::<diesel::sql_types::Text, _>(seeded_id(PROVIDER_ACCOUNT_ID_SEED).as_str())
        .bind::<diesel::sql_types::Text, _>(organization)
        .bind::<diesel::sql_types::Text, _>(slug)
        .execute(connection)
}

fn index_names(connection: &mut SqliteConnection) -> Vec<String> {
    catalog::sqlite_master::table
        .filter(catalog::sqlite_master::object_type.eq(INDEX_OBJECT_TYPE))
        .select(catalog::sqlite_master::name)
        .load::<String>(connection)
        .expect("index listing")
}

#[test]
fn upgrading_adds_only_the_team_tables_and_the_slug_index() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());

    revert_through(&mut connection, TEAM_VERSION);
    let before = user_table_names(&mut connection);
    assert!(!before.is_empty());
    assert!(!before.iter().any(|name| MIGRATION_TABLES.contains(&name.as_str())));

    assert_eq!(apply_next_migration(&mut connection), TEAM_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len() + MIGRATION_TABLES.len());
    let mut added = added_names(&after, &before);
    added.sort();
    let mut expected: Vec<String> = MIGRATION_TABLES.iter().map(|name| name.to_string()).collect();
    expected.sort();
    assert_eq!(added, expected);
    let indexes = index_names(&mut connection);
    assert!(!indexes.is_empty());
    assert!(indexes.iter().any(|name| name == TEAM_SLUG_INDEX));
}

#[test]
fn the_team_table_rejects_unfolded_or_empty_identifiers_and_duplicates() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    insert_provider_account_before_origin(&mut connection, &provider_account())
        .expect("account written");

    assert_eq!(insert_team(&mut connection, ORGANIZATION, "core").expect("folded row"), 1);
    let rejected_rows = [
        (ORGANIZATION, "core"),
        ("ExploShot", "docs"),
        (ORGANIZATION, "Docs"),
        ("", "docs"),
        (ORGANIZATION, ""),
    ];
    let mut refused = 0;
    for (organization, slug) in rejected_rows {
        let outcome = insert_team(&mut connection, organization, slug);
        assert!(outcome.is_err(), "{organization}/{slug} must be refused: {outcome:?}");
        refused += 1;
    }
    assert!(refused > 0);
    assert_eq!(refused, rejected_rows.len());
    assert_eq!(
        store::sql_schema::provider_account_team::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("team count"),
        1
    );
}

#[test]
fn the_refresh_table_rejects_a_negative_time_and_a_second_row_per_account() {
    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    insert_provider_account_before_origin(&mut connection, &provider_account())
        .expect("account written");

    assert!(insert_refresh(&mut connection, -1).is_err());
    assert_eq!(insert_refresh(&mut connection, REFRESHED_AT).expect("refresh row"), 1);
    assert!(insert_refresh(&mut connection, REFRESHED_AT).is_err());
}

#[test]
fn deleting_an_account_cascades_to_its_teams_and_reverting_drops_the_table() {
    use store::sql_schema::provider_account::dsl as account_dsl;

    let directory = scratch();
    let mut connection = open_before_durable(directory.path());
    insert_provider_account_before_origin(&mut connection, &provider_account())
        .expect("account written");
    let account_id = seeded_id(PROVIDER_ACCOUNT_ID_SEED);
    let teams = ViewerTeams::new([
        ViewerTeam::new(ORGANIZATION, "core").expect("team"),
        ViewerTeam::new(ORGANIZATION, "docs").expect("team"),
    ])
    .expect("teams");
    store::replace_provider_account_teams(&mut connection, &account_id, &teams, REFRESHED_AT)
        .expect("teams replaced");
    let refresh = store::find_provider_account_team_refresh(&mut connection, &account_id)
        .expect("refresh read")
        .expect("refresh recorded");
    assert_eq!(refresh.teams, 2);
    assert_eq!(refresh.refreshed_at, REFRESHED_AT);

    let removed = diesel::delete(
        account_dsl::provider_account.filter(account_dsl::id.eq(account_id.as_str())),
    )
    .execute(&mut connection)
    .expect("account deleted");
    assert_eq!(removed, 1);
    assert!(
        store::find_provider_account_team_refresh(&mut connection, &account_id)
            .expect("refresh read after cascade")
            .is_none()
    );
    assert_eq!(
        store::sql_schema::provider_account_team::table
            .count()
            .get_result::<i64>(&mut connection)
            .expect("team count after cascade"),
        0
    );

    revert_after(&mut connection, TEAM_VERSION);
    let seeded = user_table_names(&mut connection);
    assert!(MIGRATION_TABLES.iter().all(|table| seeded.iter().any(|name| name == table)));
    connection.revert_last_migration(store::MIGRATIONS).expect("revert team migration");
    let reverted = user_table_names(&mut connection);
    assert_eq!(reverted.len() + MIGRATION_TABLES.len(), seeded.len());
    assert!(!reverted.iter().any(|name| MIGRATION_TABLES.contains(&name.as_str())));
    assert!(!index_names(&mut connection).iter().any(|name| name == TEAM_SLUG_INDEX));
}

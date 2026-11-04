use diesel::prelude::*;
use shared_errors::Error;

const FUTURE_VERSION: &str = "99999999999999";

diesel::table! {
    #[sql_name = "__diesel_schema_migrations"]
    migrations (version) {
        version -> Text,
    }
}

fn fixture() -> (tempfile::TempDir, store::SqlStore, SqliteConnection, Vec<String>) {
    let directory = tempfile::tempdir().expect("store root");
    let store = store::open_peer_sql_store(directory.path()).expect("peer store");
    let path = store::sql_database_path(directory.path());
    let mut connection = SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("journal connection");
    let versions = journal(&mut connection);
    assert!(!versions.is_empty());
    (directory, store, connection, versions)
}

fn journal(connection: &mut SqliteConnection) -> Vec<String> {
    migrations::table
        .select(migrations::version)
        .order(migrations::version)
        .load(connection)
        .expect("migration journal")
}

#[tokio::test]
async fn current_schema_preflight_is_read_only() {
    let (_directory, store, mut connection, versions) = fixture();
    store.ensure_schema_compatible().await.expect("compatible peer");
    assert_eq!(journal(&mut connection), versions);
}

#[tokio::test]
async fn existing_peer_refuses_newer_schema_without_changing_journal() {
    let (_directory, store, mut connection, versions) = fixture();
    diesel::insert_into(migrations::table)
        .values(migrations::version.eq(FUTURE_VERSION))
        .execute(&mut connection)
        .expect("newer migration");
    let before = journal(&mut connection);
    assert_eq!(before.len(), versions.len() + 1);
    let error = store.ensure_schema_compatible().await.expect_err("outdated peer");
    assert!(matches!(error, Error::PeerDatabaseNewer { version_found, version_expected }
        if version_found as usize == before.len() && version_expected as usize == versions.len()));
    assert_eq!(journal(&mut connection), before);
}

#[tokio::test]
async fn same_count_foreign_migration_is_incompatible() {
    let (_directory, store, mut connection, versions) = fixture();
    let latest = versions.last().expect("populated journal");
    diesel::update(migrations::table.filter(migrations::version.eq(latest)))
        .set(migrations::version.eq(FUTURE_VERSION))
        .execute(&mut connection)
        .expect("foreign migration identity");
    let before = journal(&mut connection);
    assert_eq!(before.len(), versions.len());
    let error = store.ensure_schema_compatible().await.expect_err("foreign schema");
    assert!(matches!(error, Error::PeerDatabaseNewer { version_found, version_expected }
        if version_found as usize == versions.len() && version_found == version_expected));
    assert_eq!(journal(&mut connection), before);
}

#[tokio::test]
async fn missing_migration_journal_is_refused_without_recreating_it() {
    use diesel::connection::SimpleConnection;
    let (_directory, store, mut connection, versions) = fixture();
    assert!(!versions.is_empty());
    connection
        .batch_execute("DROP TABLE __diesel_schema_migrations")
        .expect("missing journal fixture");
    assert!(matches!(store.ensure_schema_compatible().await, Err(Error::Store { .. })));
    assert!(migrations::table.select(migrations::version).load::<String>(&mut connection).is_err());
}

#[tokio::test]
async fn emptied_journal_does_not_pass_the_compatibility_check() {
    let (_directory, store, mut connection, versions) = fixture();
    assert!(!versions.is_empty());
    let removed =
        diesel::delete(migrations::table).execute(&mut connection).expect("empty journal fixture");
    assert_eq!(removed, versions.len());
    assert!(matches!(store.ensure_schema_compatible().await,
        Err(Error::Migration { version_found: 0, version_expected }) if version_expected as usize == versions.len()));
    assert!(journal(&mut connection).is_empty());
}

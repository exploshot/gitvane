use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::Error;
use store::{open_migrated, open_peer_sql_store, sql_database_path, MIGRATIONS};

#[test]
fn a_peer_refuses_pending_migrations_without_applying_them() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("migrated database");
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert!(!embedded.is_empty());
    let before = connection.applied_migrations().expect("applied migrations");
    assert_eq!(before.len(), embedded.len());

    connection.revert_last_migration(MIGRATIONS).expect("latest migration reverted");
    let reverted = connection.applied_migrations().expect("reverted migrations");
    assert!(!reverted.is_empty());
    assert_eq!(reverted.len() + 1, before.len());
    drop(connection);

    match open_peer_sql_store(directory.path()) {
        Ok(_) => panic!("peer applied a pending migration"),
        Err(Error::Migration { version_found, version_expected }) => {
            assert_eq!(usize::try_from(version_found).expect("count fits usize"), reverted.len());
            assert_eq!(
                usize::try_from(version_expected).expect("count fits usize"),
                embedded.len()
            );
        }
        Err(other) => panic!("peer returned the wrong error: {other:?}"),
    }

    let rendered = path.to_str().expect("database path is utf-8");
    let mut unchanged = SqliteConnection::establish(rendered).expect("database reopened");
    assert_eq!(unchanged.applied_migrations().expect("applied migrations"), reverted);
}

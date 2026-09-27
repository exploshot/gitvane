use std::sync::mpsc::sync_channel;

use crate::redb_sqlite_migration::{import_legacy_rows, LegacyRow, LegacyRowMessage};
use crate::sql::tables::DURABLE_ACCOUNT_REGISTRY_TABLE;

#[test]
fn producer_panic_after_a_row_rolls_back_rows_and_completion_marker() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::open_app_sql_store(root.path()).unwrap();
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    let (sender, receiver) = sync_channel(0);
    let producer = std::thread::spawn(move || {
        sender
            .send(LegacyRowMessage::Row(LegacyRow {
                table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                security: false,
                key: "partial".to_owned(),
                payload: vec![1],
            }))
            .unwrap();
        panic!("producer stopped after sending a row");
    });
    let imported = store.call_blocking(move |connection| {
        import_legacy_rows(connection, &source, receiver).map(drop)
    });
    assert!(producer.join().is_err());
    assert!(matches!(
        imported,
        Err(shared_errors::Error::Store { operation: "migrate_legacy_durable_state", .. })
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    for table in [DURABLE_ACCOUNT_REGISTRY_TABLE, "durable_import_completion"] {
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table} must roll back when the producer panics");
    }
}

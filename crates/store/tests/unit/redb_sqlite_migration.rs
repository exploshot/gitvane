use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel};
use std::time::Duration;

use redb::{ReadableTable, ReadableTableMetadata};

use crate::redb_sqlite_migration::{
    LEGACY_IMPORT_BATCH_ROWS, LEGACY_ROW_CHANNEL_CAPACITY, LegacyRow, LegacyRowMessage,
    LegacySqlImport, import_legacy_rows, read_rows,
};
use crate::schema::ACCOUNT_REGISTRY_TABLE;
use crate::sql::payload_bytes_of;
use crate::sql::tables::DURABLE_ACCOUNT_REGISTRY_TABLE;

const STREAM_ROW_COUNT: usize = 256;
const STREAM_ROW_BYTES: usize = 32 * 1024;
const STREAM_PRODUCER_BUDGET_BYTES: usize = 4 * 1024 * 1024;
const FIRST_STREAM_ROW: &str = "row-000";
const STREAM_SIGNAL_TIMEOUT: Duration = Duration::from_secs(5);
const SLOW_PRODUCER_PAUSE: Duration = Duration::from_secs(4);
const WRITER_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const INTERRUPTED_ROW_COUNT: usize = LEGACY_IMPORT_BATCH_ROWS as usize;
const FAILED_BATCH_ROW_INDEX: usize = INTERRUPTED_ROW_COUNT + INTERRUPTED_ROW_COUNT / 2;
const SLOW_STREAM_ROW_COUNT: usize = INTERRUPTED_ROW_COUNT - 1;
const LARGE_IMPORT_ROW_COUNT: usize = INTERRUPTED_ROW_COUNT * 4 + 1;
const LARGE_IMPORT_ROW_BYTES: usize = 64 * 1024;

thread_local! {
    static TRACK_PRODUCER_ALLOCATIONS: Cell<bool> = const { Cell::new(false) };
}

static PRODUCER_ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

struct ProducerAllocator;

unsafe impl GlobalAlloc for ProducerAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() && TRACK_PRODUCER_ALLOCATIONS.try_with(Cell::get).is_ok_and(|track| track)
        {
            PRODUCER_ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(ptr, layout, new_size) };
        if !next.is_null()
            && TRACK_PRODUCER_ALLOCATIONS.try_with(Cell::get).is_ok_and(|track| track)
        {
            PRODUCER_ALLOCATED_BYTES.fetch_add(new_size, Ordering::Relaxed);
        }
        next
    }
}

#[global_allocator]
static ALLOCATOR: ProducerAllocator = ProducerAllocator;

#[test]
fn legacy_row_reader_allocation_stays_bounded_before_first_receive() {
    assert_eq!(LEGACY_ROW_CHANNEL_CAPACITY, 0);
    let database = redb::Database::builder()
        .create_with_backend(redb::backends::InMemoryBackend::new())
        .unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(ACCOUNT_REGISTRY_TABLE).unwrap();
        let payload = vec![b'x'; STREAM_ROW_BYTES];
        for index in 0..STREAM_ROW_COUNT {
            table.insert(format!("row-{index:03}").as_str(), payload.as_slice()).unwrap();
        }
        assert_eq!(table.len().unwrap() as usize, STREAM_ROW_COUNT);
        let first_row_bytes = table.get(FIRST_STREAM_ROW).unwrap().unwrap().value().len();
        assert!(table.len().unwrap() as usize * first_row_bytes > STREAM_PRODUCER_BUDGET_BYTES);
    }
    write.commit().unwrap();
    let write = database.begin_write().unwrap();
    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    let (validated, first_row) = channel();
    PRODUCER_ALLOCATED_BYTES.store(0, Ordering::Relaxed);
    std::thread::scope(|scope| {
        let write = &write;
        let producer = scope.spawn(move || {
            TRACK_PRODUCER_ALLOCATIONS.set(true);
            let result = read_rows(
                write,
                ACCOUNT_REGISTRY_TABLE,
                DURABLE_ACCOUNT_REGISTRY_TABLE,
                false,
                |key, _| {
                    if key == FIRST_STREAM_ROW {
                        validated.send(()).unwrap();
                    }
                    Ok(())
                },
                &sender,
            );
            TRACK_PRODUCER_ALLOCATIONS.set(false);
            result
        });
        let first_row_result = first_row.recv_timeout(STREAM_SIGNAL_TIMEOUT);
        let allocated_bytes = PRODUCER_ALLOCATED_BYTES.load(Ordering::Relaxed);
        let rows = receiver
            .into_iter()
            .map(|message| match message {
                LegacyRowMessage::Row(row) => {
                    assert_eq!(row.payload.len(), STREAM_ROW_BYTES);
                    row
                }
                _ => panic!("reader emitted an unexpected message"),
            })
            .count();
        producer.join().unwrap().unwrap();
        first_row_result.unwrap();
        assert_eq!(rows, STREAM_ROW_COUNT);
        assert!(
            allocated_bytes < STREAM_PRODUCER_BUDGET_BYTES,
            "producer allocated {allocated_bytes} bytes before the consumer received a row"
        );
    });
}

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
    let imported = store.write_blocking(payload_bytes_of(&source).unwrap(), move |connection| {
        import_legacy_rows(connection, &source, receiver).map(drop)
    });
    assert!(producer.join().is_err());
    assert!(matches!(
        imported,
        Err(shared_errors::Error::Store { operation: "migrate_legacy_durable_state", .. })
    ));
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let mut query = connection
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('durable_account_registry', 'durable_import_completion')")
        .unwrap();
    let tables: Vec<String> =
        query.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(tables.len(), 2);
    for table in tables {
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table} must roll back when the producer panics");
    }
}

#[test]
fn slow_legacy_reader_does_not_reserve_writer_before_completion() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::open_app_sql_store(root.path()).unwrap();
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    std::thread::scope(|scope| {
        let importer = scope.spawn(|| {
            store.write_blocking(payload_bytes_of(&source)?, move |connection| {
                import_legacy_rows(connection, &source, receiver)
            })
        });
        for index in 0..SLOW_STREAM_ROW_COUNT - 1 {
            sender
                .send(LegacyRowMessage::Row(LegacyRow {
                    table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                    security: false,
                    key: format!("batch-{index:03}"),
                    payload: vec![1],
                }))
                .unwrap();
        }
        let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
        connection.busy_timeout(WRITER_BUSY_TIMEOUT).unwrap();
        connection.execute_batch("BEGIN IMMEDIATE").unwrap();
        let before_completion: i64 = connection
            .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before_completion, 0);
        std::thread::sleep(SLOW_PRODUCER_PAUSE);
        connection.execute_batch("COMMIT").unwrap();
        sender
            .send(LegacyRowMessage::Row(LegacyRow {
                table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                security: false,
                key: "last-row".to_owned(),
                payload: vec![1],
            }))
            .unwrap();
        let before_completion: i64 = connection
            .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before_completion, 0);
        sender.send(LegacyRowMessage::Complete).unwrap();
        drop(sender);
        let result = importer.join().unwrap().unwrap();
        let LegacySqlImport::Imported { counts } = result else {
            panic!("import must finish after the slow reader resumes");
        };
        assert_eq!(counts[DURABLE_ACCOUNT_REGISTRY_TABLE], SLOW_STREAM_ROW_COUNT as u64);
        let imported: i64 = connection
            .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
            .unwrap();
        assert_eq!(imported, SLOW_STREAM_ROW_COUNT as i64);
    });
}

#[test]
fn interrupted_import_rolls_back_partial_batch_and_resumes() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::open_app_sql_store(root.path()).unwrap();
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    std::fs::write(&source, []).unwrap();
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let interrupted_key = format!("resume-{FAILED_BATCH_ROW_INDEX:03}");
    connection
        .execute_batch(&format!(
            "CREATE TRIGGER interrupt_late_row BEFORE INSERT ON durable_account_registry
             WHEN NEW.record_key = '{interrupted_key}'
             BEGIN SELECT RAISE(ABORT, 'interrupted import'); END"
        ))
        .unwrap();
    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    std::thread::scope(|scope| {
        let importer = scope.spawn(|| {
            store.write_blocking(payload_bytes_of(&source)?, move |connection| {
                import_legacy_rows(connection, &source, receiver)
            })
        });
        for index in 0..=FAILED_BATCH_ROW_INDEX {
            sender
                .send(LegacyRowMessage::Row(LegacyRow {
                    table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                    security: false,
                    key: format!("resume-{index:03}"),
                    payload: vec![1],
                }))
                .unwrap();
        }
        sender.send(LegacyRowMessage::Complete).unwrap();
        assert!(importer.join().unwrap().is_err());
    });
    connection.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    let imported_before_retry: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported_before_retry, INTERRUPTED_ROW_COUNT as i64);
    let incomplete: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(incomplete, 0);
    assert!(matches!(
        crate::open_peer_sql_store(root.path()),
        Err(shared_errors::Error::StoreBusy { .. })
    ));
    connection.execute_batch("DROP TRIGGER interrupt_late_row").unwrap();

    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    std::thread::scope(|scope| {
        let importer = scope.spawn(|| {
            store.write_blocking(payload_bytes_of(&source)?, move |connection| {
                import_legacy_rows(connection, &source, receiver)
            })
        });
        for index in 0..=FAILED_BATCH_ROW_INDEX {
            sender
                .send(LegacyRowMessage::Row(LegacyRow {
                    table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                    security: false,
                    key: format!("resume-{index:03}"),
                    payload: vec![1],
                }))
                .unwrap();
        }
        sender.send(LegacyRowMessage::Complete).unwrap();
        let result = importer.join().unwrap().unwrap();
        let LegacySqlImport::Imported { counts } = result else {
            panic!("retry must finish the import");
        };
        assert_eq!(counts[DURABLE_ACCOUNT_REGISTRY_TABLE], (FAILED_BATCH_ROW_INDEX + 1) as u64);
    });
    let imported: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported, (FAILED_BATCH_ROW_INDEX + 1) as i64);
    let completed: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(completed, 1);
    crate::open_peer_sql_store(root.path()).unwrap();
}

#[test]
fn failed_completion_marker_keeps_imported_rows_for_resume() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::open_app_sql_store(root.path()).unwrap();
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER interrupt_completion BEFORE INSERT ON durable_import_completion
             BEGIN SELECT RAISE(ABORT, 'interrupted completion'); END",
        )
        .unwrap();
    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    std::thread::scope(|scope| {
        let importer = scope.spawn(|| {
            store.write_blocking(payload_bytes_of(&source)?, move |connection| {
                import_legacy_rows(connection, &source, receiver)
            })
        });
        sender
            .send(LegacyRowMessage::Row(LegacyRow {
                table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                security: false,
                key: "marker-failure".to_owned(),
                payload: vec![1],
            }))
            .unwrap();
        sender.send(LegacyRowMessage::Complete).unwrap();
        assert!(importer.join().unwrap().is_err());
    });
    connection.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    let imported: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported, 1);
    let completed: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(completed, 0);
    connection.execute_batch("DROP TRIGGER interrupt_completion").unwrap();

    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    std::thread::scope(|scope| {
        let importer = scope.spawn(|| {
            store.write_blocking(payload_bytes_of(&source)?, move |connection| {
                import_legacy_rows(connection, &source, receiver)
            })
        });
        sender
            .send(LegacyRowMessage::Row(LegacyRow {
                table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                security: false,
                key: "marker-failure".to_owned(),
                payload: vec![1],
            }))
            .unwrap();
        sender.send(LegacyRowMessage::Complete).unwrap();
        let LegacySqlImport::Imported { counts } = importer.join().unwrap().unwrap() else {
            panic!("retry must finish the import");
        };
        assert_eq!(counts[DURABLE_ACCOUNT_REGISTRY_TABLE], 1);
    });
    let imported: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported, 1);
    let completed: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(completed, 1);
}

#[test]
fn legacy_import_many_rows_completes() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::open_app_sql_store(root.path()).unwrap();
    let source = root.path().join("state.redb").to_str().unwrap().to_owned();
    let (sender, receiver) = sync_channel(LEGACY_ROW_CHANNEL_CAPACITY);
    std::thread::scope(|scope| {
        let importer = scope.spawn(|| {
            store.write_blocking(payload_bytes_of(&source)?, move |connection| {
                import_legacy_rows(connection, &source, receiver)
            })
        });
        for index in 0..LARGE_IMPORT_ROW_COUNT {
            sender
                .send(LegacyRowMessage::Row(LegacyRow {
                    table: DURABLE_ACCOUNT_REGISTRY_TABLE,
                    security: false,
                    key: format!("large-{index:03}"),
                    payload: vec![b'x'; LARGE_IMPORT_ROW_BYTES],
                }))
                .unwrap();
        }
        sender.send(LegacyRowMessage::Complete).unwrap();
        let LegacySqlImport::Imported { counts } = importer.join().unwrap().unwrap() else {
            panic!("large import must finish");
        };
        assert_eq!(counts[DURABLE_ACCOUNT_REGISTRY_TABLE], LARGE_IMPORT_ROW_COUNT as u64);
    });
    let connection = rusqlite::Connection::open(root.path().join("state.sqlite3")).unwrap();
    let imported: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_account_registry", [], |row| row.get(0))
        .unwrap();
    assert!(imported > 2 * LEGACY_IMPORT_BATCH_ROWS as i64);
    assert_eq!(imported, LARGE_IMPORT_ROW_COUNT as i64);
    let imported_bytes: i64 = connection
        .query_row("SELECT SUM(LENGTH(payload)) FROM durable_account_registry", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(imported_bytes > STREAM_PRODUCER_BUDGET_BYTES as i64);
    assert_eq!(imported_bytes, (LARGE_IMPORT_ROW_COUNT * LARGE_IMPORT_ROW_BYTES) as i64);
    let completed: i64 = connection
        .query_row("SELECT COUNT(*) FROM durable_import_completion", [], |row| row.get(0))
        .unwrap();
    assert_eq!(completed, 1);
}

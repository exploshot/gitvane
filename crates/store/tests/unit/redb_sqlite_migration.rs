use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, sync_channel};
use std::time::Duration;

use redb::{ReadableTable, ReadableTableMetadata};

use crate::redb_sqlite_migration::{
    import_legacy_rows, read_rows, LegacyRow, LegacyRowMessage, LEGACY_ROW_CHANNEL_CAPACITY,
};
use crate::schema::ACCOUNT_REGISTRY_TABLE;
use crate::sql::tables::DURABLE_ACCOUNT_REGISTRY_TABLE;

const STREAM_ROW_COUNT: usize = 256;
const STREAM_ROW_BYTES: usize = 32 * 1024;
const STREAM_PRODUCER_BUDGET_BYTES: usize = 4 * 1024 * 1024;
const FIRST_STREAM_ROW: &str = "row-000";
const STREAM_SIGNAL_TIMEOUT: Duration = Duration::from_secs(5);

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

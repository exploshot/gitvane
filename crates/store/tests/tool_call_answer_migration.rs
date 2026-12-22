use redb::{Database, ReadableDatabase, TableDefinition};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, MigrationBackup, stored_engine_format};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 21;
const TOOL_CALL_KEY: [u8; 5] = [0x55, 0x0C, 1, 2, 3];
const RECORD: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 7, 1, 4, 5, 6];

#[test]
fn recorded_tool_calls_stay_unchanged_and_older_versions_are_locked_out() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    Engine::open_at(
        &path,
        DEFAULT_COMMIT_LIMITS,
        PREVIOUS_ENGINE_FORMAT,
        &[],
        MigrationBackup::Skip,
    )
    .expect("create previous engine")
    .close()
    .expect("close");
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            table.insert(TOOL_CALL_KEY.as_slice(), RECORD.as_slice()).expect("seed");
        }
        transaction.commit().expect("raw commit");
    }
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");
    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format > PREVIOUS_ENGINE_FORMAT);
    let database = Database::open(&path).expect("raw reopen");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    let stored = table.get(TOOL_CALL_KEY.as_slice()).expect("get").expect("record");
    assert_eq!(stored.value(), RECORD.as_slice());
}

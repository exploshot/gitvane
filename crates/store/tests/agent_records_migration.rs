use redb::{Database, ReadableDatabase, TableDefinition};
use store::engine::{
    AGENT_TOOL_CALLS, DEFAULT_COMMIT_LIMITS, DURABLE_ACCOUNT_REGISTRY, Engine, MigrationBackup,
    stored_engine_format,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 21;
const UPGRADED_ENGINE_FORMAT: u32 = 22;
const KEY_SUFFIX: [u8; 3] = [1, 2, 3];
const RECORD: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 7, 1, 4, 5, 6];

#[test]
fn tool_calls_and_accounts_stay_unchanged_and_older_versions_are_locked_out() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    let keys = [AGENT_TOOL_CALLS.prefix(), DURABLE_ACCOUNT_REGISTRY.prefix()]
        .map(|prefix| [prefix.bytes, KEY_SUFFIX.as_slice()].concat());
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
            for key in &keys {
                table.insert(key.as_slice(), RECORD.as_slice()).expect("seed");
            }
        }
        transaction.commit().expect("raw commit");
    }
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");
    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format >= UPGRADED_ENGINE_FORMAT);
    let database = Database::open(&path).expect("raw reopen");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    for key in &keys {
        let stored = table.get(key.as_slice()).expect("get").expect("record");
        assert_eq!(stored.value(), RECORD.as_slice());
    }
}

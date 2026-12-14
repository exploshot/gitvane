use redb::{Database, ReadableDatabase, TableDefinition};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, MigrationBackup};
use store::jira_triage::IssueWindow;

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 19;
const JIRA_PROGRESS_PREFIX: [u8; 2] = [0x31, 0x05];
const STORED_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION: u64 = 7;
const KEY_SUFFIX: [u8; 3] = [1, 2, 3];
const LEGACY_PROGRESS_PAYLOAD: [u8; 5] = [0, 0, 0, 0, 0];

fn record(payload: &[u8]) -> Vec<u8> {
    [RECORD_VERSION.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT], payload].concat()
}

#[test]
fn legacy_jira_progress_reads_back_with_the_default_window() {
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
    let key = [JIRA_PROGRESS_PREFIX.as_slice(), KEY_SUFFIX.as_slice()].concat();
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            table
                .insert(key.as_slice(), record(&LEGACY_PROGRESS_PAYLOAD).as_slice())
                .expect("seed");
        }
        transaction.commit().expect("raw commit");
    }
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");
    let database = Database::open(&path).expect("raw reopen");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    let stored = table.get(key.as_slice()).expect("get").expect("record").value().to_vec();
    let window = postcard::to_allocvec(&IssueWindow::default()).expect("encode window");
    assert_eq!(stored, record(&[LEGACY_PROGRESS_PAYLOAD.as_slice(), window.as_slice()].concat()));
}

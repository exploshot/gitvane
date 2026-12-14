use redb::{Database, ReadableDatabase, TableDefinition};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, Engine, ISSUE_MARKS, JIRA_PROGRESS, JIRA_QUEUE,
    MigrationBackup,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 18;
const RETIRED_JIRA_ISSUES_PREFIX: [u8; 2] = [0x31, 0x04];
const RETIRED_ISSUE_PAGES_PREFIX: [u8; 2] = [0x31, 0x07];
const STORED_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION: u64 = 7;
const KEY_SUFFIXES: [[u8; 3]; 2] = [[1, 2, 3], [4, 5, 6]];

fn stored() -> Vec<u8> {
    [RECORD_VERSION.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT, 0, 0]].concat()
}

fn keys_under(path: &std::path::Path, prefix: &[u8]) -> Vec<Vec<u8>> {
    let database = Database::open(path).expect("raw open");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    table
        .range(prefix..)
        .expect("range")
        .map(|entry| entry.expect("entry").0.value().to_vec())
        .take_while(|key| key.starts_with(prefix))
        .collect()
}

#[test]
fn retired_jira_cache_prefixes_are_dropped_and_durable_jira_records_survive_on_open() {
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
    let retired = [RETIRED_JIRA_ISSUES_PREFIX.as_slice(), RETIRED_ISSUE_PAGES_PREFIX.as_slice()];
    let surviving =
        [JIRA_QUEUE.prefix().bytes, JIRA_PROGRESS.prefix().bytes, ISSUE_MARKS.prefix().bytes];
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            for prefix in retired.iter().chain(surviving.iter()) {
                for suffix in KEY_SUFFIXES {
                    let key = [*prefix, suffix.as_slice()].concat();
                    table.insert(key.as_slice(), stored().as_slice()).expect("seed");
                }
            }
        }
        transaction.commit().expect("raw commit");
    }

    for prefix in retired.iter().chain(surviving.iter()) {
        assert_eq!(keys_under(&path, prefix).len(), KEY_SUFFIXES.len());
    }

    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    assert_eq!(engine.format(), ENGINE_FORMAT);
    engine.close().expect("close");

    for prefix in retired {
        assert!(keys_under(&path, prefix).is_empty());
    }
    for prefix in surviving {
        assert_eq!(keys_under(&path, prefix).len(), KEY_SUFFIXES.len());
    }
}

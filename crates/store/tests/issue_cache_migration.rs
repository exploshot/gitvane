use redb::{Database, ReadableDatabase, TableDefinition};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, Engine, MigrationBackup, stored_engine_format,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 18;
const RETIRED_JIRA_ISSUES_PREFIX: [u8; 2] = [0x31, 0x04];
const RETIRED_ISSUE_PAGES_PREFIX: [u8; 2] = [0x31, 0x07];
const JIRA_PROGRESS_PREFIX: [u8; 2] = [0x31, 0x05];
const JIRA_QUEUE_PREFIX: [u8; 2] = [0x31, 0x06];
const ISSUE_MARKS_PREFIX: [u8; 2] = [0x31, 0x08];
const STORED_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION: u64 = 7;
const KEY_SUFFIXES: [[u8; 3]; 2] = [[1, 2, 3], [4, 5, 6]];

const LEGACY_PROGRESS_PAYLOAD: [u8; 5] = [0, 0, 0, 0, 0];

fn stored(prefix: &[u8]) -> Vec<u8> {
    let payload =
        if prefix == JIRA_PROGRESS_PREFIX { LEGACY_PROGRESS_PAYLOAD.as_slice() } else { &[0, 0] };
    [RECORD_VERSION.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT], payload].concat()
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
    let surviving = [
        JIRA_PROGRESS_PREFIX.as_slice(),
        JIRA_QUEUE_PREFIX.as_slice(),
        ISSUE_MARKS_PREFIX.as_slice(),
    ];
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        {
            let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
            for prefix in retired.into_iter().chain(surviving) {
                for suffix in KEY_SUFFIXES {
                    let key = [prefix, suffix.as_slice()].concat();
                    table.insert(key.as_slice(), stored(prefix).as_slice()).expect("seed");
                }
            }
        }
        transaction.commit().expect("raw commit");
    }

    for prefix in retired.into_iter().chain(surviving) {
        assert_eq!(keys_under(&path, prefix).len(), KEY_SUFFIXES.len());
    }

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    assert_eq!(stored_engine_format(&path).expect("format"), Some(ENGINE_FORMAT));
    for prefix in retired {
        assert!(keys_under(&path, prefix).is_empty());
    }
    for prefix in surviving {
        assert_eq!(keys_under(&path, prefix).len(), KEY_SUFFIXES.len());
    }
}

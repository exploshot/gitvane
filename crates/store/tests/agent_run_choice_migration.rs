use crate::legacy_records::{RAW_RECORDS, legacy_engine};
use crate::sql_support::scratch;
use redb::{Database, ReadableDatabase};
use store::DURABLE_ENGINE_FILE_NAME;
use store::engine::{
    AGENT_RUNS, DEFAULT_COMMIT_LIMITS, Engine, KeyspacePrefix, RecordKey, stored_engine_format,
};

const PREVIOUS_ENGINE_FORMAT: u32 = 23;
const UPGRADED_ENGINE_FORMAT: u32 = 24;
const STORED_VALUE_FORMAT: u8 = 1;
const REPOSITORY: &str = "/repository/.git";
const ABSENT: Option<String> = None;
const NO_TIME: Option<i64> = None;

fn record(value: &impl serde::Serialize) -> Vec<u8> {
    let payload = postcard::to_allocvec(value).expect("payload");
    [1_u64.to_be_bytes().as_slice(), &[STORED_VALUE_FORMAT], &payload].concat()
}

fn microvm_run(id: &str) -> Vec<u8> {
    record(&(
        (id, "group", REPOSITORY, ABSENT, ABSENT, ABSENT, "\"author\"", "author", "\"completed\""),
        ("\"microVm\"", ABSENT, 1_i64, 3_i64, ABSENT, NO_TIME, ABSENT, "\"removed\"", ABSENT),
        (10_i64, 20_i64, Some(20_i64), ABSENT, ABSENT, NO_TIME, ABSENT, ABSENT, ABSENT, ABSENT),
    ))
}

fn key(prefix: KeyspacePrefix, id: &str) -> Vec<u8> {
    [prefix.bytes, RecordKey::new().text(id).as_bytes()].concat()
}

#[test]
fn a_format_23_store_with_microvm_runs_opens_as_24_unchanged() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let records =
        [(key(AGENT_RUNS.prefix(), "earlier-microvm-run"), microvm_run("earlier-microvm-run"))];
    legacy_engine(&path, PREVIOUS_ENGINE_FORMAT, &records);

    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format >= UPGRADED_ENGINE_FORMAT);
    let database = Database::open(&path).expect("raw reopen");
    let table = database.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    for (key, value) in &records {
        let stored = table.get(key.as_slice()).expect("get").expect("record");
        assert_eq!(stored.value(), value.as_slice());
    }
}

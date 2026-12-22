use shared_errors::Error;
use store::engine::{
    AGENT_LOG, AGENT_LOG_MAX_RECORDS, DEFAULT_COMMIT_LIMITS, Engine, Keyspace, PROBE_INDEX,
    PROBE_INDEXED_SOURCE, PROBE_SYNCED, RecordKey, VerifyFinding, WriteSet, compact_exclusive,
};

const OVERFLOW_RECORDS: u64 = 50;
const CHURN_RECORDS: u32 = 400;
const CHURN_VALUE_BYTES: usize = 16 * 1024;

fn open(directory: &tempfile::TempDir) -> Engine {
    Engine::open(&directory.path().join("engine.redb"), DEFAULT_COMMIT_LIMITS).expect("open")
}

fn put(engine: &Engine, keyspace: &Keyspace<String>, key: &RecordKey, value: &str) {
    let mut set = WriteSet::new();
    set.put(keyspace, key, &value.to_owned()).expect("stage");
    engine.submit(set).expect("submit").wait().expect("commit");
}

fn probe_key(index: u32) -> RecordKey {
    RecordKey::new().u32(index)
}

#[test]
fn verify_reports_dangling_and_missing_index_entries() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    put(&engine, &PROBE_INDEXED_SOURCE, &probe_key(1), "source");
    let mut dangling = WriteSet::new();
    dangling.put(&PROBE_INDEX, &probe_key(2), &()).unwrap();
    engine.submit(dangling).unwrap().wait().unwrap();
    let findings = engine.verify().unwrap();
    assert_eq!(findings.len(), 2, "{findings:?}");
    assert!(findings.iter().any(|finding| matches!(
        finding,
        VerifyFinding::DanglingIndexEntry { index, key_hex } if *index == PROBE_INDEX.name() && key_hex == "00000002"
    )));
    assert!(findings.iter().any(|finding| matches!(
        finding,
        VerifyFinding::MissingIndexEntry { index, key_hex } if *index == PROBE_INDEX.name() && key_hex == "00000001"
    )));
    engine.close().unwrap();
}

#[test]
fn agent_log_trim_enforces_the_record_limit_oldest_first() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    let total = AGENT_LOG_MAX_RECORDS as u64 + OVERFLOW_RECORDS;
    let mut set = WriteSet::new();
    for index in 0..total {
        set.put(&AGENT_LOG, &RecordKey::new().u64(index), &"line".to_owned()).unwrap();
    }
    engine.submit(set).unwrap().wait().unwrap();
    let trimmed = engine.trim_agent_log().unwrap();
    assert_eq!(trimmed.removed as u64, OVERFLOW_RECORDS);
    assert_eq!(trimmed.retained, AGENT_LOG_MAX_RECORDS);
    let snapshot = engine.snapshot().unwrap();
    assert!(snapshot.get(&AGENT_LOG, &RecordKey::new().u64(0)).unwrap().is_none());
    assert!(snapshot.get(&AGENT_LOG, &RecordKey::new().u64(OVERFLOW_RECORDS)).unwrap().is_some());
    assert_eq!(engine.trim_agent_log().unwrap().removed, 0);
    engine.close().unwrap();
}

#[test]
fn compaction_is_refused_while_a_peer_is_open_and_runs_alone() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("engine.redb");
    let engine = open(&directory);
    for index in 0..CHURN_RECORDS {
        put(&engine, &PROBE_SYNCED, &probe_key(index), &"y".repeat(CHURN_VALUE_BYTES));
    }
    for index in 0..CHURN_RECORDS {
        let mut set = WriteSet::new();
        set.delete(&PROBE_SYNCED, &probe_key(index)).unwrap();
        engine.submit(set).unwrap().wait().unwrap();
    }
    assert!(matches!(compact_exclusive(&path), Err(Error::StoreBusy { .. })));
    engine.close().unwrap();
    let compaction = compact_exclusive(&path).unwrap();
    assert!(compaction.file_bytes_before > 0);
    assert!(compaction.file_bytes_after < compaction.file_bytes_before);
    let reopened = open(&directory);
    assert_eq!(reopened.verify().unwrap(), Vec::new());
    reopened.close().unwrap();
}

#[test]
fn fallible_existence_query_stops_on_a_match_and_propagates_errors() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    for index in 0..PROBE_COUNT {
        put(&engine, &PROBE_SYNCED, &probe_key(index), "value");
    }
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(
        snapshot.scan_prefix(&PROBE_SYNCED, &RecordKey::new()).unwrap().len(),
        PROBE_COUNT as usize
    );
    let mut visited = 0;
    assert!(
        snapshot
            .try_any_in_prefix(&PROBE_SYNCED, &RecordKey::new(), |_| {
                visited += 1;
                Ok(true)
            })
            .unwrap()
    );
    assert_eq!(visited, 1);
    assert!(matches!(
        snapshot.try_any_in_prefix(&PROBE_SYNCED, &RecordKey::new(), |_| Err(
            Error::HistoryIndexCancelled
        )),
        Err(Error::HistoryIndexCancelled)
    ));
    drop(snapshot);
    engine.close().unwrap();
}

const PROBE_COUNT: u32 = 3;

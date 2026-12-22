use redb::{Database, TableDefinition};
use shared_errors::Error;
use store::engine::{
    AGENT_LOG, AGENT_LOG_MAX_BYTES, AGENT_LOG_MAX_RECORDS, DEFAULT_COMMIT_LIMITS, Engine, Keyspace,
    MetricsSnapshot, PROBE_INDEX, PROBE_INDEXED_SOURCE, PROBE_SYNCED, REGISTERED_PREFIXES,
    RecordKey, RecordVersion, VerifyFinding, WriteSet, compact_exclusive,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PROBE_COUNT: u32 = 3;
const SAMPLE_LIMIT: usize = 2;
const METRIC_WRITES: u32 = 40;
const PUBLISH_FLOOR: u64 = 9;
const DEAD_PEER_PROCESS: u32 = 4_000_000_000;
const UNREGISTERED_KEY: &[u8] = &[0x7E, 0x00, 0x01];
const PROBE_SYNCED_PREFIX: &[u8] = &[0x7F, 0x01];
const VERSION_AHEAD: u64 = 9_999;
const RAW_FORMAT: u8 = 1;
const GARBAGE_PAYLOAD: [u8; 3] = [RAW_FORMAT, 0xFF, 0xFF];
const SHORT_STRING_PAYLOAD: [u8; 3] = [RAW_FORMAT, 1, b'x'];
const OVERFLOW_RECORDS: u64 = 50;
const LARGE_RECORD_BYTES: usize = 24 * 1024 * 1024;
const LARGE_RECORDS: u64 = 3;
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

fn raw_insert(directory: &tempfile::TempDir, key: &[u8], version: u64, payload: &[u8]) {
    let database = Database::create(directory.path().join("engine.redb")).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        let stored = [version.to_be_bytes().as_slice(), payload].concat();
        table.insert(key, stored.as_slice()).expect("raw insert");
    }
    transaction.commit().expect("raw commit");
}

#[test]
fn inspect_counts_records_per_keyspace_and_decodes_samples() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    for index in 0..PROBE_COUNT {
        put(&engine, &PROBE_SYNCED, &probe_key(index), &format!("value-{index}"));
    }
    let inspection = engine.inspect(None, SAMPLE_LIMIT).unwrap();
    assert!(!inspection.keyspaces.is_empty());
    assert_eq!(inspection.keyspaces.len(), REGISTERED_PREFIXES.len());
    assert_eq!(inspection.unregistered_records, 0);
    assert!(inspection.commit_counter >= u64::from(PROBE_COUNT));
    let probe = inspection
        .keyspaces
        .iter()
        .find(|keyspace| keyspace.name == PROBE_SYNCED.name())
        .expect("probe keyspace listed");
    assert_eq!(probe.records, PROBE_COUNT as usize);
    assert_eq!(probe.samples.len(), SAMPLE_LIMIT);
    assert!(probe.samples[0].value.contains("value-0"));
    let only = engine.inspect(Some(PROBE_SYNCED.name()), 0).unwrap();
    assert_eq!(only.keyspaces.len(), 1);
    assert!(only.keyspaces[0].samples.is_empty());
    assert!(matches!(engine.inspect(Some("no.such"), 0), Err(Error::Store { .. })));
    engine.close().unwrap();
}

#[test]
fn verify_passes_an_engine_with_consistent_records_and_indexes() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    put(&engine, &PROBE_INDEXED_SOURCE, &probe_key(1), "source");
    let mut index = WriteSet::new();
    index.put(&PROBE_INDEX, &probe_key(1), &()).unwrap();
    engine.submit(index).unwrap().wait().unwrap();
    let populated = engine.inspect(Some(PROBE_INDEX.name()), 0).unwrap();
    assert_eq!(populated.keyspaces[0].records, 1);
    assert_eq!(engine.verify().unwrap(), Vec::new());
    engine.close().unwrap();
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
fn verify_reports_unregistered_undecodable_and_future_versioned_records() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    put(&engine, &PROBE_SYNCED, &probe_key(0), "healthy");
    engine.close().unwrap();
    raw_insert(&directory, UNREGISTERED_KEY, 1, &SHORT_STRING_PAYLOAD);
    let corrupt_key = [PROBE_SYNCED_PREFIX, probe_key(1).as_bytes()].concat();
    raw_insert(&directory, &corrupt_key, 1, &GARBAGE_PAYLOAD);
    let future_key = [PROBE_SYNCED_PREFIX, probe_key(2).as_bytes()].concat();
    raw_insert(&directory, &future_key, VERSION_AHEAD, &SHORT_STRING_PAYLOAD);
    let engine = open(&directory);
    let findings = engine.verify().unwrap();
    assert_eq!(findings.len(), 3, "{findings:?}");
    assert!(findings.iter().any(|f| matches!(f, VerifyFinding::UnregisteredKey { .. })));
    assert!(findings.iter().any(|f| matches!(f, VerifyFinding::UndecodableValue { .. })));
    assert!(findings.iter().any(|f| matches!(
        f,
        VerifyFinding::VersionAheadOfCounter { version, .. } if *version == VERSION_AHEAD
    )));
    engine.close().unwrap();
}

#[test]
fn a_peer_file_without_a_held_lock_is_not_reported_and_is_retired() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    for index in 0..METRIC_WRITES {
        put(&engine, &PROBE_SYNCED, &probe_key(index), "value");
    }
    let peers_directory = directory.path().join("engine.peers");
    let dead_file = peers_directory.join(format!("{DEAD_PEER_PROCESS}.json"));
    std::fs::write(&dead_file, serde_json::to_vec(&engine.metrics()).unwrap()).unwrap();
    let json_files = std::fs::read_dir(&peers_directory)
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().path().extension().is_some_and(|e| e == "json"))
        .count();
    assert_eq!(json_files, 2);
    let reported = engine.peer_metrics().unwrap();
    assert_eq!(reported.len(), 1);
    assert_eq!(reported[0].process_id, std::process::id());
    assert!(!dead_file.exists());
    engine.close().unwrap();
}

#[test]
fn metrics_count_commits_conflicts_and_latency_samples() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    for index in 0..METRIC_WRITES {
        put(&engine, &PROBE_SYNCED, &probe_key(index), "value");
    }
    let mut stale = WriteSet::new();
    stale.put_if(&PROBE_SYNCED, &probe_key(0), RecordVersion::ABSENT, &"late".to_owned()).unwrap();
    assert!(engine.submit(stale).unwrap().wait().is_err());
    let metrics = engine.metrics();
    assert_eq!(metrics.writes_committed, u64::from(METRIC_WRITES));
    assert_eq!(metrics.write_conflicts, 1);
    assert_eq!(metrics.queue_depth, 0);
    assert_eq!(metrics.enqueue_to_durable.samples, METRIC_WRITES as usize);
    assert!(metrics.enqueue_to_durable.p99_micros >= metrics.enqueue_to_durable.p50_micros);
    assert!(metrics.enqueue_to_durable.p99_micros > 0);
    assert!(metrics.lock_wait.samples >= METRIC_WRITES as usize);
    assert_eq!(metrics.conflict_rate_basis_points(), 10_000 / (u64::from(METRIC_WRITES) + 1));
    let peers = engine.peer_metrics().unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].process_id, std::process::id());
    assert!(peers[0].metrics.writes_committed >= PUBLISH_FLOOR);
    engine.close().unwrap();
    let reopened = open(&directory);
    assert!(reopened.peer_metrics().unwrap().is_empty());
    reopened.close().unwrap();
}

#[test]
fn metrics_aggregate_sums_counts_and_keeps_the_worst_latency() {
    assert_eq!(MetricsSnapshot::aggregate(&[]), None);
    let mut first = MetricsSnapshot { writes_committed: 3, ..MetricsSnapshot::default() };
    first.lock_wait.p99_micros = 7;
    let mut second = MetricsSnapshot { writes_committed: 4, ..MetricsSnapshot::default() };
    second.lock_wait.p99_micros = 9;
    let total = MetricsSnapshot::aggregate(&[first, second]).unwrap();
    assert_eq!(total.writes_committed, 7);
    assert_eq!(total.lock_wait.p99_micros, 9);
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
fn agent_log_trim_enforces_the_byte_limit() {
    let directory = tempfile::tempdir().unwrap();
    let engine = open(&directory);
    assert!(LARGE_RECORD_BYTES as u64 * LARGE_RECORDS > AGENT_LOG_MAX_BYTES as u64);
    for index in 0..LARGE_RECORDS {
        put(&engine, &AGENT_LOG, &RecordKey::new().u64(index), &"x".repeat(LARGE_RECORD_BYTES));
    }
    let trimmed = engine.trim_agent_log().unwrap();
    assert_eq!(trimmed.removed, 1);
    assert_eq!(trimmed.retained, LARGE_RECORDS as usize - 1);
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

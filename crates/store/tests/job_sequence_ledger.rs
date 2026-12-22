use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, LEDGER_HIGH_WATER, RecordKey};
use store::{JobSequenceLedger, LedgerHighWater, MAX_ADMITTED_QUERY_KEYS};

const LEDGER_DIRECTORY: &str = "job-sequences";
const DATABASE_FILE: &str = "sequences.redb";

fn ledger_path(root: &std::path::Path) -> std::path::PathBuf {
    root.join(LEDGER_DIRECTORY).join(DATABASE_FILE)
}

fn high_water(root: &std::path::Path) -> LedgerHighWater {
    let engine = Engine::open(&ledger_path(root), DEFAULT_COMMIT_LIMITS).unwrap();
    let water =
        engine.snapshot().unwrap().get(&LEDGER_HIGH_WATER, &RecordKey::new()).unwrap().unwrap();
    engine.close().unwrap();
    water.value
}

#[test]
fn reopening_skips_every_sequence_issued_before_shutdown() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(first.reserve_next(0).unwrap(), 1);
    assert_eq!(first.reserve_next(0).unwrap(), 2);
    drop(first);

    let mut second = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(second.max_sequence().unwrap(), 2);
    assert_eq!(second.reserve_next(0).unwrap(), 3);
}

#[test]
fn admitted_sequences_remain_rejected_after_reopening() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = JobSequenceLedger::open(directory.path()).unwrap();
    for _ in 0..10 {
        first.reserve_next(0).unwrap();
    }
    assert!(matches!(
        first.accept("repository:unissued", u32::MAX),
        Err(shared_errors::Error::Validation { .. })
    ));
    assert!(first.accept("repository:key", 9).unwrap());
    drop(first);

    let mut second = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(second.last_sequence("repository:key").unwrap(), Some(9));
    assert!(!second.accept("repository:key", 9).unwrap());
    assert!(!second.accept("repository:key", 8).unwrap());
    assert!(second.accept("repository:key", 10).unwrap());
    assert!(second.accept("repository:other", 1).unwrap());
}

#[test]
fn eviction_preserves_a_raised_rejection_floor() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    for _ in 0..MAX_ADMITTED_QUERY_KEYS + 1 {
        ledger.reserve_next(0).unwrap();
    }
    for sequence in 1..=MAX_ADMITTED_QUERY_KEYS {
        assert!(ledger.accept(&format!("retained:{sequence}"), sequence as u32).unwrap());
    }
    drop(ledger);
    let engine = Engine::open(&ledger_path(directory.path()), DEFAULT_COMMIT_LIMITS).unwrap();
    let water =
        engine.snapshot().unwrap().get(&LEDGER_HIGH_WATER, &RecordKey::new()).unwrap().unwrap();
    let raised = LedgerHighWater { rejection_floor: water.value.sequence, ..water.value };
    let mut set = store::engine::WriteSet::new();
    set.put_if(&LEDGER_HIGH_WATER, &RecordKey::new(), water.version, &raised).unwrap();
    engine.submit(set).unwrap().wait().unwrap();
    engine.close().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.reserve_next(0).unwrap(), (MAX_ADMITTED_QUERY_KEYS + 2) as u32);
    assert!(ledger.accept("overflow", (MAX_ADMITTED_QUERY_KEYS + 2) as u32).unwrap());
    assert!(!ledger.accept("unseen", (MAX_ADMITTED_QUERY_KEYS + 1) as u32).unwrap());
    drop(ledger);
    assert_eq!(high_water(directory.path()).rejection_floor, MAX_ADMITTED_QUERY_KEYS as u32 + 1);
}

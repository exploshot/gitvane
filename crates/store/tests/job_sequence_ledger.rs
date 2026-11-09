use store::engine::{
    DEFAULT_COMMIT_LIMITS, Engine, LEDGER_ARCHIVED_MARKS, LEDGER_HIGH_WATER, LEDGER_MARKS,
    RecordKey,
};
use store::{JobSequenceLedger, LedgerHighWater, MAX_ADMITTED_QUERY_KEYS};

const LEDGER_DIRECTORY: &str = "job-sequences";
const DATABASE_FILE: &str = "sequences.redb";
const KEY_COUNT: u32 = 1_024;

struct LedgerCounts {
    active: usize,
    archived: usize,
    water: LedgerHighWater,
}

fn ledger_path(root: &std::path::Path) -> std::path::PathBuf {
    root.join(LEDGER_DIRECTORY).join(DATABASE_FILE)
}

fn counts(root: &std::path::Path) -> LedgerCounts {
    let engine = Engine::open(&ledger_path(root), DEFAULT_COMMIT_LIMITS).unwrap();
    let snapshot = engine.snapshot().unwrap();
    let counts = LedgerCounts {
        active: snapshot.scan_prefix(&LEDGER_MARKS, &RecordKey::new()).unwrap().len(),
        archived: snapshot.scan_prefix(&LEDGER_ARCHIVED_MARKS, &RecordKey::new()).unwrap().len(),
        water: snapshot.get(&LEDGER_HIGH_WATER, &RecordKey::new()).unwrap().unwrap().value,
    };
    drop(snapshot);
    engine.close().unwrap();
    counts
}

#[test]
fn reserves_a_global_sequence_without_a_key_capacity() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    for sequence in 1..=KEY_COUNT {
        assert_eq!(ledger.reserve_next(0).unwrap(), sequence);
    }
    assert_eq!(ledger.max_sequence().unwrap(), KEY_COUNT);
    assert_eq!(ledger.reserve_next(KEY_COUNT + 1).unwrap(), KEY_COUNT + 2);
    for index in 0..=MAX_ADMITTED_QUERY_KEYS {
        assert!(ledger.accept(&format!("unissued:{index}"), u32::MAX).unwrap());
    }
    assert_eq!(ledger.max_sequence().unwrap(), KEY_COUNT + 2);
    assert_eq!(ledger.reserve_next(0).unwrap(), KEY_COUNT + 3);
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
fn a_first_read_issued_before_pruning_is_admitted_and_pruned_keys_stay_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    for _ in 0..MAX_ADMITTED_QUERY_KEYS + 3 {
        ledger.reserve_next(0).unwrap();
    }
    assert!(matches!(
        ledger.accept("window:unissued", u32::MAX),
        Err(shared_errors::Error::Validation { .. })
    ));
    for sequence in 2..=MAX_ADMITTED_QUERY_KEYS + 2 {
        assert!(ledger.accept(&format!("window:{sequence}"), sequence as u32).unwrap());
    }
    drop(ledger);
    assert_eq!(counts(directory.path()).active, MAX_ADMITTED_QUERY_KEYS as usize);
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert!(ledger.accept("window:pending", 1).unwrap());
    assert_eq!(ledger.last_sequence("window:2").unwrap(), Some(2));
    assert!(!ledger.accept("window:2", 2).unwrap());
    drop(ledger);

    let mut reopened = JobSequenceLedger::open(directory.path()).unwrap();
    assert!(!reopened.accept("window:2", 2).unwrap());
    assert!(!reopened.accept("window:pending", 1).unwrap());
    assert!(reopened.accept("window:2", (MAX_ADMITTED_QUERY_KEYS + 3) as u32).unwrap());
    assert_eq!(
        reopened.last_sequence("window:2").unwrap(),
        Some((MAX_ADMITTED_QUERY_KEYS + 3) as u32)
    );
}

#[test]
fn archive_stays_bounded_and_expired_keys_remain_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let mut ledger = JobSequenceLedger::open(directory.path()).unwrap();
    let total = MAX_ADMITTED_QUERY_KEYS * 2 + 1;
    assert_eq!(ledger.reserve_next((total - 1) as u32).unwrap(), total as u32);
    for sequence in 1..=total {
        assert!(ledger.accept(&format!("window:{sequence}"), sequence as u32).unwrap());
    }
    assert!(!ledger.accept("window:1", 1).unwrap());
    assert!(!ledger.accept("window:2", 2).unwrap());
    drop(ledger);
    let stored = counts(directory.path());
    assert_eq!(stored.active, MAX_ADMITTED_QUERY_KEYS as usize);
    assert_eq!(stored.archived, MAX_ADMITTED_QUERY_KEYS as usize);
    assert_eq!(stored.water.rejection_floor, 1);

    let mut reopened = JobSequenceLedger::open(directory.path()).unwrap();
    assert!(!reopened.accept("window:1", 1).unwrap());
    assert!(!reopened.accept("window:2", 2).unwrap());
    let next = reopened.reserve_next(0).unwrap();
    assert_eq!(next, total as u32 + 1);
    assert!(reopened.accept("window:new", next).unwrap());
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
    assert_eq!(counts(directory.path()).water.rejection_floor, MAX_ADMITTED_QUERY_KEYS as u32 + 1);
}

#[cfg(unix)]
#[test]
fn first_open_creates_private_directory() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let ledger = JobSequenceLedger::open(directory.path()).unwrap();
    assert_eq!(ledger.max_sequence().unwrap(), 0);
    let ledger_directory = directory.path().join(LEDGER_DIRECTORY);
    assert_eq!(std::fs::metadata(ledger_directory).unwrap().permissions().mode() & 0o777, 0o700);
}

#[cfg(feature = "test-support")]
#[test]
fn failed_reservation_does_not_advance_the_high_water_mark() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    ledger.fail_next_write();
    assert!(matches!(ledger.reserve_next(0), Err(shared_errors::Error::Store { .. })));
    assert_eq!(ledger.max_sequence().unwrap(), 0);
    assert_eq!(ledger.reserve_next(0).unwrap(), 1);
}

#[cfg(feature = "test-support")]
#[test]
fn failed_admission_keeps_the_incumbent_mark() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    assert!(ledger.accept("repository:key", 7).unwrap());
    ledger.fail_next_accept_write();
    assert!(matches!(ledger.accept("repository:key", 8), Err(shared_errors::Error::Store { .. })));
    assert_eq!(ledger.last_sequence("repository:key").unwrap(), Some(7));
    assert!(!ledger.accept("repository:key", 7).unwrap());
    assert!(ledger.accept("repository:key", 8).unwrap());
}

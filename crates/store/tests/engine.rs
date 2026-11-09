use std::{
    collections::BTreeMap,
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};

use shared_errors::Error;
use store::engine::{
    COMMIT_COUNTER, CommitLimits, DEFAULT_COMMIT_LIMITS, DurabilityClass, Engine, Keyspace,
    KeyspacePrefix, LEASE_LEDGER, MAX_BATCH_DELAY, PROBE_RELAXED, PROBE_SYNCED, PrefixCollision,
    REGISTERED_PREFIXES, RecordKey, RecordVersion, WriteSet, prefix_collisions,
};

const ENGINE_FILE: &str = "engine.redb";
const CONTENDERS: usize = 8;
const LONG_LINGER: Duration = Duration::from_secs(5);

fn engine_path(directory: &tempfile::TempDir) -> std::path::PathBuf {
    directory.path().join(ENGINE_FILE)
}

fn open(directory: &tempfile::TempDir, limits: CommitLimits) -> Engine {
    Engine::open(&engine_path(directory), limits).expect("open engine")
}

fn put(
    engine: &Engine,
    keyspace: &Keyspace<String>,
    key: &RecordKey,
    value: &str,
) -> RecordVersion {
    let mut set = WriteSet::new();
    set.put(keyspace, key, &value.to_owned()).expect("stage put");
    engine.submit(set).expect("submit").wait().expect("commit")
}

fn put_if(
    engine: &Engine,
    keyspace: &Keyspace<String>,
    key: &RecordKey,
    expected: RecordVersion,
    value: &str,
) -> Result<RecordVersion, Error> {
    let mut set = WriteSet::new();
    set.put_if(keyspace, key, expected, &value.to_owned()).expect("stage put_if");
    engine.submit(set).expect("submit").wait()
}

fn assert_conflict(result: Result<RecordVersion, Error>, expected: RecordVersion) -> u64 {
    match result {
        Err(Error::StoreWriteConflict { keyspace, expected: seen_expected, found }) => {
            assert_eq!(keyspace, PROBE_SYNCED.name());
            assert_eq!(seen_expected, expected.get());
            found
        }
        other => panic!("expected a write conflict, got {other:?}"),
    }
}

#[test]
fn concurrent_versioned_writes_admit_exactly_one_winner() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = Arc::new(open(&directory, DEFAULT_COMMIT_LIMITS));
    let key = RecordKey::new().text("draft");
    let base = put(&engine, &PROBE_SYNCED, &key, "base");
    let barrier = Arc::new(Barrier::new(CONTENDERS));
    let contenders: Vec<_> = (0..CONTENDERS)
        .map(|index| {
            let engine = Arc::clone(&engine);
            let barrier = Arc::clone(&barrier);
            let key = key.clone();
            thread::spawn(move || {
                barrier.wait();
                (index, put_if(&engine, &PROBE_SYNCED, &key, base, &format!("writer-{index}")))
            })
        })
        .collect();
    let results: Vec<_> =
        contenders.into_iter().map(|handle| handle.join().expect("contender")).collect();
    assert_eq!(results.len(), CONTENDERS);
    let (winners, losers): (Vec<_>, Vec<_>) =
        results.into_iter().partition(|(_, result)| result.is_ok());
    assert_eq!(winners.len(), 1);
    assert_eq!(losers.len(), CONTENDERS - 1);
    let (winner_index, winner_result) = &winners[0];
    let winner_version = *winner_result.as_ref().expect("winner");
    assert!(winner_version > base);
    for (_, result) in losers {
        assert_eq!(assert_conflict(result, base), winner_version.get());
    }
    let snapshot = engine.snapshot().expect("snapshot");
    let record = snapshot.get(&PROBE_SYNCED, &key).expect("get").expect("record present");
    assert_eq!(record.version, winner_version);
    assert_eq!(record.value, format!("writer-{winner_index}"));
}

#[test]
fn disjoint_versioned_writes_never_conflict() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = Arc::new(open(&directory, DEFAULT_COMMIT_LIMITS));
    let barrier = Arc::new(Barrier::new(CONTENDERS));
    let writers: Vec<_> = (0..CONTENDERS)
        .map(|index| {
            let engine = Arc::clone(&engine);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let key = RecordKey::new().text("disjoint").u64(index as u64);
                barrier.wait();
                put_if(&engine, &PROBE_SYNCED, &key, RecordVersion::ABSENT, "created")
            })
        })
        .collect();
    let results: Vec<_> =
        writers.into_iter().map(|handle| handle.join().expect("writer")).collect();
    assert_eq!(results.len(), CONTENDERS);
    assert!(results.iter().all(Result::is_ok), "{results:?}");
}

#[test]
fn stale_versions_conflict_after_delete_and_recreate() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let key = RecordKey::new().text("recreated");
    let first = put(&engine, &PROBE_SYNCED, &key, "first");
    let mut delete = WriteSet::new();
    delete.delete_if(&PROBE_SYNCED, &key, first).expect("stage delete");
    engine.submit(delete).expect("submit delete").wait().expect("delete");
    let absent =
        engine.snapshot().expect("snapshot").version(&PROBE_SYNCED, &key).expect("version");
    assert_eq!(absent, RecordVersion::ABSENT);
    let recreated = put(&engine, &PROBE_SYNCED, &key, "second");
    assert!(recreated > first);
    let found = assert_conflict(put_if(&engine, &PROBE_SYNCED, &key, first, "stale"), first);
    assert_eq!(found, recreated.get());
    let found = assert_conflict(
        put_if(&engine, &PROBE_SYNCED, &key, RecordVersion::ABSENT, "create"),
        RecordVersion::ABSENT,
    );
    assert_eq!(found, recreated.get());
    let reread =
        engine.snapshot().expect("snapshot").version(&PROBE_SYNCED, &key).expect("version");
    put_if(&engine, &PROBE_SYNCED, &key, reread, "retried").expect("retry after re-read");
}

#[test]
fn conflicting_write_set_applies_none_of_its_writes() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let fresh = RecordKey::new().text("fresh");
    let stale = RecordKey::new().text("stale");
    let stale_version = put(&engine, &PROBE_SYNCED, &stale, "current");
    let mut set = WriteSet::new();
    set.put_if(&PROBE_SYNCED, &fresh, RecordVersion::ABSENT, &"new".to_owned()).expect("stage");
    set.put_if(&PROBE_SYNCED, &stale, RecordVersion::ABSENT, &"lost".to_owned()).expect("stage");
    let result = engine.submit(set).expect("submit").wait();
    assert_eq!(assert_conflict(result, RecordVersion::ABSENT), stale_version.get());
    let snapshot = engine.snapshot().expect("snapshot");
    assert_eq!(snapshot.get(&PROBE_SYNCED, &fresh).expect("get"), None);
    let kept = snapshot.get(&PROBE_SYNCED, &stale).expect("get").expect("record present");
    assert_eq!((kept.version, kept.value.as_str()), (stale_version, "current"));
}

#[test]
fn group_commit_batches_up_to_the_write_cap() {
    const WRITES: usize = 10;
    let directory = tempfile::tempdir().expect("tempdir");
    let limits = CommitLimits { max_batch_writes: 4, max_batch_delay: Duration::from_millis(500) };
    let engine = open(&directory, limits);
    let pending: Vec<_> = (0..WRITES)
        .map(|index| {
            let mut set = WriteSet::new();
            set.put(&PROBE_RELAXED, &RecordKey::new().u64(index as u64), &"queued".to_owned())
                .expect("stage");
            engine.submit(set).expect("submit")
        })
        .collect();
    let versions: Vec<_> = pending.into_iter().map(|write| write.wait().expect("commit")).collect();
    let mut batch_sizes = BTreeMap::<RecordVersion, usize>::new();
    for version in &versions {
        *batch_sizes.entry(*version).or_default() += 1;
    }
    assert_eq!(versions.len(), WRITES);
    assert_eq!(batch_sizes.values().sum::<usize>(), versions.len());
    assert_eq!(batch_sizes.values().copied().collect::<Vec<_>>(), vec![4, 4, 2]);
    let last = *batch_sizes.keys().next_back().expect("at least one batch");
    assert_eq!(engine.snapshot().expect("snapshot").commit_counter().expect("counter"), last);
    engine.close().expect("close");
}

#[test]
fn synced_writes_commit_without_lingering() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine =
        open(&directory, CommitLimits { max_batch_writes: 256, max_batch_delay: LONG_LINGER });
    let started = Instant::now();
    put(&engine, &PROBE_SYNCED, &RecordKey::new().text("synced"), "now");
    assert!(started.elapsed() < LONG_LINGER, "synced write waited {:?}", started.elapsed());
}

#[test]
fn relaxed_writes_coalesce_and_a_synced_write_flushes_them() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine =
        open(&directory, CommitLimits { max_batch_writes: 256, max_batch_delay: LONG_LINGER });
    let started = Instant::now();
    let relaxed: Vec<_> = (0..3_u64)
        .map(|index| {
            let mut set = WriteSet::new();
            set.put(&PROBE_RELAXED, &RecordKey::new().u64(index), &"relaxed".to_owned())
                .expect("stage");
            assert_eq!(set.durability(), DurabilityClass::Relaxed);
            engine.submit(set).expect("submit")
        })
        .collect();
    let mut flush = WriteSet::new();
    flush
        .put(&PROBE_RELAXED, &RecordKey::new().text("mixed"), &"relaxed".to_owned())
        .expect("stage");
    flush.put(&PROBE_SYNCED, &RecordKey::new().text("mixed"), &"synced".to_owned()).expect("stage");
    assert_eq!(flush.durability(), DurabilityClass::Synced);
    let flushed = engine.submit(flush).expect("submit").wait().expect("commit");
    let relaxed: Vec<_> = relaxed.into_iter().map(|write| write.wait().expect("commit")).collect();
    assert!(started.elapsed() < LONG_LINGER, "flush waited {:?}", started.elapsed());
    assert_eq!(relaxed.len(), 3);
    assert!(relaxed.iter().all(|version| *version == flushed), "{relaxed:?} vs {flushed:?}");
}

#[test]
fn commits_survive_reopen_and_publish_the_counter() {
    let directory = tempfile::tempdir().expect("tempdir");
    let key = RecordKey::new().text("durable");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let mut watcher = engine.subscribe();
    assert_eq!(*watcher.borrow_and_update(), RecordVersion::ABSENT);
    let version = put(&engine, &PROBE_SYNCED, &key, "kept");
    assert!(watcher.has_changed().expect("watch open"));
    assert_eq!(*watcher.borrow_and_update(), version);
    engine.close().expect("close");
    let reopened = open(&directory, DEFAULT_COMMIT_LIMITS);
    assert_eq!(*reopened.subscribe().borrow(), version);
    let snapshot = reopened.snapshot().expect("snapshot");
    assert_eq!(snapshot.commit_counter().expect("counter"), version);
    let record = snapshot.get(&PROBE_SYNCED, &key).expect("get").expect("record present");
    assert_eq!((record.version, record.value.as_str()), (version, "kept"));
}

#[test]
fn snapshots_do_not_observe_later_commits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let key = RecordKey::new().text("isolated");
    let before = put(&engine, &PROBE_SYNCED, &key, "before");
    let snapshot = engine.snapshot().expect("snapshot");
    put(&engine, &PROBE_SYNCED, &key, "after");
    let record = snapshot.get(&PROBE_SYNCED, &key).expect("get").expect("record present");
    assert_eq!((record.version, record.value.as_str()), (before, "before"));
    assert_eq!(snapshot.commit_counter().expect("counter"), before);
}

#[test]
fn open_refuses_out_of_range_commit_limits() {
    let directory = tempfile::tempdir().expect("tempdir");
    let limits = [
        CommitLimits { max_batch_writes: 0, max_batch_delay: Duration::ZERO },
        CommitLimits {
            max_batch_writes: 1,
            max_batch_delay: MAX_BATCH_DELAY + Duration::from_millis(1),
        },
    ];
    let refused: Vec<_> = limits
        .iter()
        .map(|limits| Engine::open(&engine_path(&directory), *limits))
        .filter(|result| matches!(result, Err(Error::Store { .. })))
        .collect();
    assert_eq!(refused.len(), limits.len());
}

#[test]
fn encoded_keys_sort_like_their_native_tuples() {
    let unsigned = [0_u64, 1, 255, 256, u64::MAX - 1, u64::MAX];
    let signed = [i64::MIN, -256, -1, 0, 1, 255, i64::MAX];
    let texts = ["", "\0", "\0\0", "a", "a\0", "a\0b", "a\u{1}", "ab", "b", "\u{ff}"];
    let mut tuples = Vec::new();
    for number in unsigned {
        for signed_number in signed {
            for text in texts {
                tuples.push((number, signed_number, text.to_owned()));
            }
        }
    }
    assert_eq!(tuples.len(), unsigned.len() * signed.len() * texts.len());
    assert!(tuples.len() > 1);
    let mut native = tuples.clone();
    native.sort();
    let mut encoded: Vec<_> = tuples
        .into_iter()
        .map(|tuple| {
            let key = RecordKey::new().u64(tuple.0).i64(tuple.1).text(&tuple.2);
            (key.as_bytes().to_vec(), tuple)
        })
        .collect();
    encoded.sort();
    let by_bytes: Vec<_> = encoded.into_iter().map(|(_, tuple)| tuple).collect();
    assert_eq!(by_bytes.len(), native.len());
    assert_eq!(by_bytes, native);
}

#[test]
fn delete_prefix_removes_only_the_prefix_and_leaves_siblings() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let doomed = [1_i64, 2, 3];
    for position in doomed {
        put(&engine, &PROBE_RELAXED, &RecordKey::new().text("prune").i64(position), "doomed");
    }
    put(&engine, &PROBE_RELAXED, &RecordKey::new().text("pruned").i64(1), "sibling");
    put(&engine, &PROBE_SYNCED, &RecordKey::new().text("prune").i64(1), "other keyspace");
    let before = engine.snapshot().expect("snapshot");
    let everything = before.scan_prefix(&PROBE_RELAXED, &RecordKey::new()).expect("scan");
    assert_eq!(everything.len(), doomed.len() + 1);
    let mut set = WriteSet::new();
    set.delete_prefix(&PROBE_RELAXED, &RecordKey::new().text("prune"))
        .expect("stage prefix delete");
    assert!(!set.is_empty());
    engine.submit(set).expect("submit").wait().expect("commit");
    let after = engine.snapshot().expect("snapshot");
    let survivors = after.scan_prefix(&PROBE_RELAXED, &RecordKey::new()).expect("scan");
    assert_eq!(survivors.len(), 1);
    assert_eq!(survivors[0].0, RecordKey::new().text("pruned").i64(1));
    let other = after.scan_prefix(&PROBE_SYNCED, &RecordKey::new().text("prune")).expect("scan");
    assert_eq!(other.len(), 1);
}

#[test]
fn scan_prefix_returns_only_the_prefix_in_key_order() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let inserted = [42_i64, -3, i64::MIN, 0, 5];
    for position in inserted {
        put(&engine, &PROBE_RELAXED, &RecordKey::new().text("scan").i64(position), "inside");
    }
    put(&engine, &PROBE_RELAXED, &RecordKey::new().text("scanner").i64(1), "sibling");
    put(&engine, &PROBE_SYNCED, &RecordKey::new().text("scan").i64(1), "other keyspace");
    let snapshot = engine.snapshot().expect("snapshot");
    let records =
        snapshot.scan_prefix(&PROBE_RELAXED, &RecordKey::new().text("scan")).expect("scan");
    assert_eq!(records.len(), inserted.len());
    let mut expected = inserted.to_vec();
    expected.sort();
    let expected_keys: Vec<_> =
        expected.into_iter().map(|position| RecordKey::new().text("scan").i64(position)).collect();
    let scanned_keys: Vec<_> = records.iter().map(|(key, _)| key.clone()).collect();
    assert_eq!(scanned_keys, expected_keys);
    assert!(records.iter().all(|(_, record)| record.value == "inside"));
}

#[test]
fn registered_keyspaces_have_disjoint_prefixes() {
    assert!(!REGISTERED_PREFIXES.is_empty());
    for keyspace in [
        COMMIT_COUNTER.prefix(),
        LEASE_LEDGER.prefix(),
        PROBE_SYNCED.prefix(),
        PROBE_RELAXED.prefix(),
    ] {
        assert!(REGISTERED_PREFIXES.contains(&keyspace), "{} is not registered", keyspace.name);
    }
    assert_eq!(prefix_collisions(REGISTERED_PREFIXES), Vec::new());
}

#[test]
fn prefix_collisions_detect_overlap_and_duplicate_names() {
    let prefixes = [
        KeyspacePrefix { name: "alpha", bytes: &[0x01] },
        KeyspacePrefix { name: "beta", bytes: &[0x01, 0x02] },
        KeyspacePrefix { name: "gamma", bytes: &[0x02, 0x01] },
        KeyspacePrefix { name: "delta", bytes: &[0x02, 0x02] },
        KeyspacePrefix { name: "alpha", bytes: &[0x03] },
    ];
    assert_eq!(
        prefix_collisions(&prefixes),
        vec![
            PrefixCollision { first: "alpha", second: "beta" },
            PrefixCollision { first: "alpha", second: "alpha" },
        ]
    );
    assert_eq!(prefix_collisions(&prefixes[2..4]), Vec::new());
    assert_eq!(prefixes[2..4].len(), 2);
}

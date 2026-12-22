use shared_errors::Error;
use std::{
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};
use store::engine::{
    ADVISORY_REJECTED, AGENT_LOG, COMMIT_COUNTER, CommitLimits, DEFAULT_COMMIT_LIMITS,
    DurabilityClass, Engine, Keyspace, LEASE_LEDGER, PINNED_REPOSITORIES, REGISTERED_PREFIXES,
    RecordKey, RecordVersion, STACK_PLAN_TITLES, WriteSet, prefix_collisions,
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
            assert_eq!(keyspace, STACK_PLAN_TITLES.name());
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
    let base = put(&engine, &STACK_PLAN_TITLES, &key, "base");
    let barrier = Arc::new(Barrier::new(CONTENDERS));
    let contenders: Vec<_> = (0..CONTENDERS)
        .map(|index| {
            let engine = Arc::clone(&engine);
            let barrier = Arc::clone(&barrier);
            let key = key.clone();
            thread::spawn(move || {
                barrier.wait();
                (index, put_if(&engine, &STACK_PLAN_TITLES, &key, base, &format!("writer-{index}")))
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
    let record = snapshot.get(&STACK_PLAN_TITLES, &key).expect("get").expect("record present");
    assert_eq!(record.version, winner_version);
    assert_eq!(record.value, format!("writer-{winner_index}"));
}

#[test]
fn stale_versions_conflict_after_delete_and_recreate() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let key = RecordKey::new().text("recreated");
    let first = put(&engine, &STACK_PLAN_TITLES, &key, "first");
    let mut delete = WriteSet::new();
    delete.delete_if(&STACK_PLAN_TITLES, &key, first).expect("stage delete");
    engine.submit(delete).expect("submit delete").wait().expect("delete");
    let absent =
        engine.snapshot().expect("snapshot").version(&STACK_PLAN_TITLES, &key).expect("version");
    assert_eq!(absent, RecordVersion::ABSENT);
    let recreated = put(&engine, &STACK_PLAN_TITLES, &key, "second");
    assert!(recreated > first);
    let found = assert_conflict(put_if(&engine, &STACK_PLAN_TITLES, &key, first, "stale"), first);
    assert_eq!(found, recreated.get());
    let found = assert_conflict(
        put_if(&engine, &STACK_PLAN_TITLES, &key, RecordVersion::ABSENT, "create"),
        RecordVersion::ABSENT,
    );
    assert_eq!(found, recreated.get());
    let reread =
        engine.snapshot().expect("snapshot").version(&STACK_PLAN_TITLES, &key).expect("version");
    put_if(&engine, &STACK_PLAN_TITLES, &key, reread, "retried").expect("retry after re-read");
}

#[test]
fn conflicting_write_set_applies_none_of_its_writes() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let fresh = RecordKey::new().text("fresh");
    let stale = RecordKey::new().text("stale");
    let stale_version = put(&engine, &STACK_PLAN_TITLES, &stale, "current");
    let mut set = WriteSet::new();
    set.put_if(&STACK_PLAN_TITLES, &fresh, RecordVersion::ABSENT, &"new".to_owned())
        .expect("stage");
    set.put_if(&STACK_PLAN_TITLES, &stale, RecordVersion::ABSENT, &"lost".to_owned())
        .expect("stage");
    let result = engine.submit(set).expect("submit").wait();
    assert_eq!(assert_conflict(result, RecordVersion::ABSENT), stale_version.get());
    let snapshot = engine.snapshot().expect("snapshot");
    assert_eq!(snapshot.get(&STACK_PLAN_TITLES, &fresh).expect("get"), None);
    let kept = snapshot.get(&STACK_PLAN_TITLES, &stale).expect("get").expect("record present");
    assert_eq!((kept.version, kept.value.as_str()), (stale_version, "current"));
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
            set.put(
                &ADVISORY_REJECTED,
                &RecordKey::new().u64(index),
                &("relaxed".to_owned(), "value".to_owned()),
            )
            .expect("stage");
            assert_eq!(set.durability(), DurabilityClass::Relaxed);
            engine.submit(set).expect("submit")
        })
        .collect();
    let mut flush = WriteSet::new();
    flush
        .put(
            &ADVISORY_REJECTED,
            &RecordKey::new().text("mixed"),
            &("relaxed".to_owned(), "value".to_owned()),
        )
        .expect("stage");
    flush
        .put(&STACK_PLAN_TITLES, &RecordKey::new().text("mixed"), &"synced".to_owned())
        .expect("stage");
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
    let version = put(&engine, &STACK_PLAN_TITLES, &key, "kept");
    assert!(watcher.has_changed().expect("watch open"));
    assert_eq!(*watcher.borrow_and_update(), version);
    engine.close().expect("close");
    let reopened = open(&directory, DEFAULT_COMMIT_LIMITS);
    assert_eq!(*reopened.subscribe().borrow(), version);
    let snapshot = reopened.snapshot().expect("snapshot");
    assert_eq!(snapshot.commit_counter().expect("counter"), version);
    let record = snapshot.get(&STACK_PLAN_TITLES, &key).expect("get").expect("record present");
    assert_eq!((record.version, record.value.as_str()), (version, "kept"));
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
        put(&engine, &AGENT_LOG, &RecordKey::new().text("prune").i64(position), "doomed");
    }
    put(&engine, &AGENT_LOG, &RecordKey::new().text("pruned").i64(1), "sibling");
    put(&engine, &STACK_PLAN_TITLES, &RecordKey::new().text("prune").i64(1), "other keyspace");
    let before = engine.snapshot().expect("snapshot");
    let everything = before.scan_prefix(&AGENT_LOG, &RecordKey::new()).expect("scan");
    assert_eq!(everything.len(), doomed.len() + 1);
    let mut set = WriteSet::new();
    set.delete_prefix(&AGENT_LOG, &RecordKey::new().text("prune")).expect("stage prefix delete");
    assert!(!set.is_empty());
    engine.submit(set).expect("submit").wait().expect("commit");
    let after = engine.snapshot().expect("snapshot");
    let survivors = after.scan_prefix(&AGENT_LOG, &RecordKey::new()).expect("scan");
    assert_eq!(survivors.len(), 1);
    assert_eq!(survivors[0].0, RecordKey::new().text("pruned").i64(1));
    let other =
        after.scan_prefix(&STACK_PLAN_TITLES, &RecordKey::new().text("prune")).expect("scan");
    assert_eq!(other.len(), 1);
}

#[test]
fn registered_keyspaces_have_disjoint_prefixes() {
    assert!(!REGISTERED_PREFIXES.is_empty());
    for keyspace in [
        COMMIT_COUNTER.prefix(),
        LEASE_LEDGER.prefix(),
        STACK_PLAN_TITLES.prefix(),
        AGENT_LOG.prefix(),
    ] {
        assert!(REGISTERED_PREFIXES.contains(&keyspace), "{} is not registered", keyspace.name);
    }
    assert_eq!(prefix_collisions(REGISTERED_PREFIXES), Vec::new());
}

#[test]
fn an_optimistic_write_never_overwrites_what_another_writer_changed_after_its_reads() {
    let directory = tempfile::tempdir().expect("tempdir");
    let engine = open(&directory, DEFAULT_COMMIT_LIMITS);
    let list = RecordKey::new().text("list");
    let summary = RecordKey::new().text("summary");
    let members = RecordKey::new().text("member");
    let entry = |name: &str| members.clone().text(name);
    put(&engine, &STACK_PLAN_TITLES, &list, "a");
    put(&engine, &STACK_PLAN_TITLES, &entry("a"), "a");
    let foreign_writes: [&dyn Fn(); 3] = [
        &|| {
            put(&engine, &STACK_PLAN_TITLES, &list, "ab");
        },
        &|| {
            put(&engine, &STACK_PLAN_TITLES, &entry("b"), "b");
        },
        &|| {
            put(&engine, &PINNED_REPOSITORIES, &list, "unrelated");
        },
    ];
    let mut attempts = 0;

    engine
        .commit_optimistic(|snapshot| {
            let stored = snapshot.get(&STACK_PLAN_TITLES, &list)?.expect("stored list").value;
            let population = snapshot.keys_in_prefix(&STACK_PLAN_TITLES, &members)?.len();
            if let Some(write) = foreign_writes.get(attempts) {
                write();
            }
            attempts += 1;
            let mut writes = WriteSet::new();
            writes.put(&STACK_PLAN_TITLES, &list, &format!("{stored}c"))?;
            writes.put(&STACK_PLAN_TITLES, &summary, &population.to_string())?;
            Ok((writes, ()))
        })
        .expect("optimistic commit");

    let snapshot = engine.snapshot().expect("snapshot");
    let value =
        |key: &RecordKey| snapshot.get(&STACK_PLAN_TITLES, key).expect("get").unwrap().value;
    assert_eq!(value(&list), "abc");
    assert_eq!(value(&summary), "2");
    assert_eq!(attempts, foreign_writes.len(), "an unrelated write must not cause a retry");
}

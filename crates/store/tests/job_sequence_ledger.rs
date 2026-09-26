use store::JobSequenceLedger;

const PREVIOUS_MARK_CAPACITY: usize = 65_536;
const FIRST_KEY: &str = "first";
const DISTINCT_KEY_PREFIX: &str = "key-";
const TEST_MARK_CAPACITY: usize = 2;
const STRESS_KEY_COUNT: usize = 1_024;
const STRESS_KEY_BYTES: usize = 256;
const STRESS_DATABASE_BYTES: u64 = 64 * 1_024;

#[test]
fn fresh_keys_remain_available_after_previous_mark_capacity() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    ledger.put(FIRST_KEY, 1).unwrap();
    for index in 0..PREVIOUS_MARK_CAPACITY {
        ledger.put(&format!("{DISTINCT_KEY_PREFIX}{index}"), 1).unwrap();
    }

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    assert_eq!(
        ledger.get(&format!("{DISTINCT_KEY_PREFIX}{}", PREVIOUS_MARK_CAPACITY - 1)).unwrap(),
        Some(1)
    );
    ledger.put(FIRST_KEY, 2).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(2));
}

#[test]
fn full_ledger_retains_oldest_sequence_and_accepts_fresh_keys() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    ledger.put("oldest", 1).unwrap();
    ledger.put("retained", 2).unwrap();
    ledger.put("fresh", 1).unwrap();

    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(2));
    assert_eq!(ledger.get("fresh").unwrap(), Some(1));

    ledger.put("newest", 1).unwrap();
    assert_eq!(ledger.get("retained").unwrap(), Some(2));
    assert_eq!(ledger.get("fresh").unwrap(), Some(1));
    assert_eq!(ledger.get("newest").unwrap(), Some(1));
}

#[test]
fn evicted_sequence_rejects_replay_and_allows_higher_sequence() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    ledger.put(FIRST_KEY, 3).unwrap();
    ledger.put("second", 1).unwrap();
    ledger.put("third", 1).unwrap();

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(3));
    ledger.put(FIRST_KEY, 4).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(4));
}

#[test]
fn unrelated_evicted_keys_do_not_assign_a_sequence_to_a_fresh_key() {
    let mut ledger = JobSequenceLedger::with_capacity(1).unwrap();
    for key in [
        "collision-1396102",
        "collision-4408243",
        "collision-9076326",
        "collision-14201281",
        "last-retained",
    ] {
        ledger.put(key, 1).unwrap();
    }

    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), None);
    ledger.put("fresh-unsubmitted", 1).unwrap();
    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), Some(1));
}

#[test]
fn repeated_distinct_keys_keep_temporary_database_bounded() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    for index in 0..STRESS_KEY_COUNT {
        let key = format!("{index:0>width$}", width = STRESS_KEY_BYTES);
        ledger.put(&key, 1).unwrap();
    }

    assert!(ledger.allocated_bytes().unwrap() <= STRESS_DATABASE_BYTES);
    let newest = format!("{:0>width$}", STRESS_KEY_COUNT - 1, width = STRESS_KEY_BYTES);
    assert_eq!(ledger.get(&newest).unwrap(), Some(1));
}

#[test]
fn evicted_history_retains_mark_after_many_distinct_keys() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    let key_count = STRESS_KEY_COUNT;
    assert!(key_count > TEST_MARK_CAPACITY * 2);

    ledger.put(FIRST_KEY, 3).unwrap();
    for index in 0..key_count {
        ledger.put(&format!("{DISTINCT_KEY_PREFIX}{index}"), 1).unwrap();
    }

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(3));
    assert_eq!(ledger.get(&format!("{DISTINCT_KEY_PREFIX}0")).unwrap(), Some(1));
    assert_eq!(ledger.get(&format!("{DISTINCT_KEY_PREFIX}1")).unwrap(), Some(1));
    assert_eq!(
        ledger
            .get(&format!("{DISTINCT_KEY_PREFIX}{}", key_count - TEST_MARK_CAPACITY - 1))
            .unwrap(),
        Some(1)
    );
    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), None);
    ledger.put(FIRST_KEY, 4).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(4));
}

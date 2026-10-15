use shared_errors::Error;
use store::JobSequenceLedger;

const PREVIOUS_MARK_CAPACITY: usize = 65_536;
const PRODUCTION_MARK_CAPACITY: usize = 131_072;
const FIRST_KEY: &str = "first";
const DISTINCT_KEY_PREFIX: &str = "key-";
const TEST_MARK_CAPACITY: usize = 2;
const STRESS_KEY_COUNT: usize = 1_024;
const STRESS_KEY_BYTES: usize = 256;
const STRESS_DATABASE_BYTES: u64 = 64 * 1_024;
const HISTORY_PAGE_LIMIT: i64 = 32_768;
const OVERFLOW_KEY_BYTES: usize = 16 * 1_024;
const LEDGER_WRITE_OPERATION: &str = "write";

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
fn full_ledger_accepts_fresh_keys_and_archives_evicted_sequence_marks() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    ledger.put("oldest", 1).unwrap();
    ledger.put("retained", 2).unwrap();

    ledger.put("fresh", 1).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(2));
    assert_eq!(ledger.get("fresh").unwrap(), Some(1));

    ledger.put("retained", 3).unwrap();
    assert_eq!(ledger.get("retained").unwrap(), Some(3));
    ledger.put("newest", 1).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(3));
    assert_eq!(ledger.get("fresh").unwrap(), Some(1));
    assert_eq!(ledger.get("newest").unwrap(), Some(1));

    ledger.put("oldest", 0).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(1));
    ledger.put("oldest", 4).unwrap();
    assert_eq!(ledger.get("oldest").unwrap(), Some(4));
}

#[test]
fn production_capacity_preserves_the_first_sequence_mark() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    for index in 0..PRODUCTION_MARK_CAPACITY {
        ledger.put(&format!("{DISTINCT_KEY_PREFIX}{index}"), 1).unwrap();
    }
    let last_retained = format!("{DISTINCT_KEY_PREFIX}{}", PRODUCTION_MARK_CAPACITY - 1);
    ledger.put(FIRST_KEY, 1).unwrap();
    assert_eq!(ledger.get(&format!("{DISTINCT_KEY_PREFIX}0")).unwrap(), Some(1));
    assert_eq!(ledger.get(&last_retained).unwrap(), Some(1));
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    ledger.put(&last_retained, 2).unwrap();
    assert_eq!(ledger.get(&last_retained).unwrap(), Some(2));
}

#[test]
fn retained_sequence_allows_higher_sequence_at_capacity() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    ledger.put(FIRST_KEY, 3).unwrap();
    ledger.put("second", 1).unwrap();

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(3));
    ledger.put(FIRST_KEY, 4).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(4));
}

#[test]
fn full_ledger_archives_the_existing_sequence_when_accepting_a_fresh_key() {
    let mut ledger = JobSequenceLedger::with_capacity(1).unwrap();
    ledger.put("retained", 1).unwrap();

    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), None);
    ledger.put("fresh-unsubmitted", 1).unwrap();
    assert_eq!(ledger.get("fresh-unsubmitted").unwrap(), Some(1));
    assert_eq!(ledger.get("retained").unwrap(), Some(1));
}

#[test]
fn repeated_sequence_updates_keep_temporary_database_bounded() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    let first = format!("{FIRST_KEY:0>width$}", width = STRESS_KEY_BYTES);
    let second = format!("{DISTINCT_KEY_PREFIX:0>width$}", width = STRESS_KEY_BYTES);
    for index in 0..STRESS_KEY_COUNT {
        let sequence = u32::try_from(index + 1).unwrap();
        ledger.put(&first, sequence).unwrap();
        ledger.put(&second, sequence).unwrap();
    }

    assert!(ledger.allocated_bytes().unwrap() <= STRESS_DATABASE_BYTES);
    assert_eq!(ledger.get(&first).unwrap(), Some(u32::try_from(STRESS_KEY_COUNT).unwrap()));
    assert_eq!(ledger.get(&second).unwrap(), Some(u32::try_from(STRESS_KEY_COUNT).unwrap()));
    ledger.put("third", 1).unwrap();
    assert_eq!(ledger.get("third").unwrap(), Some(1));
}

#[test]
fn distinct_key_churn_keeps_temporary_database_bounded() {
    let mut ledger = JobSequenceLedger::with_capacity(TEST_MARK_CAPACITY).unwrap();
    for index in 0..TEST_MARK_CAPACITY {
        let key = format!("{index:0>width$}", width = STRESS_KEY_BYTES);
        ledger.put(&key, 1).unwrap();
    }

    for index in TEST_MARK_CAPACITY..STRESS_KEY_COUNT {
        let key = format!("{index:0>width$}", width = STRESS_KEY_BYTES);
        ledger.put(&key, 1).unwrap();
    }
    assert!(ledger.allocated_bytes().unwrap() <= STRESS_DATABASE_BYTES);
    let latest = format!("{:0>width$}", TEST_MARK_CAPACITY - 1, width = STRESS_KEY_BYTES);
    assert_eq!(ledger.get(&latest).unwrap(), Some(1));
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

#[test]
fn repeated_eviction_keeps_the_greatest_historical_sequence() {
    let mut ledger = JobSequenceLedger::with_capacity(1).unwrap();
    ledger.put(FIRST_KEY, 5).unwrap();
    ledger.put("second", 1).unwrap();
    ledger.put(FIRST_KEY, 2).unwrap();
    ledger.put("third", 1).unwrap();

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(5));
    assert_eq!(ledger.get("second").unwrap(), Some(1));
    assert_eq!(ledger.get("third").unwrap(), Some(1));
}

#[test]
fn attached_history_is_capped_and_a_full_history_refuses_eviction_atomically() {
    let mut ledger = JobSequenceLedger::with_capacity(1).unwrap();
    assert_eq!(ledger.history_page_limit().unwrap(), HISTORY_PAGE_LIMIT);
    ledger.put(FIRST_KEY, 1).unwrap();
    let large_key = "k".repeat(OVERFLOW_KEY_BYTES);
    ledger.put(&large_key, 2).unwrap();
    let pages = ledger.history_page_count().unwrap();
    assert!(pages > 0);
    assert_eq!(ledger.set_history_page_limit(pages).unwrap(), pages);

    match ledger.put("overflow", 3) {
        Err(Error::Store { operation, .. }) => assert_eq!(operation, LEDGER_WRITE_OPERATION),
        other => panic!("expected a typed history overflow error, got {other:?}"),
    }
    assert_eq!(ledger.history_page_count().unwrap(), pages);
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    assert_eq!(ledger.get(&large_key).unwrap(), Some(2));
    assert_eq!(ledger.get("overflow").unwrap(), None);
}

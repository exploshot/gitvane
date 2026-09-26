use store::JobSequenceLedger;

const PREVIOUS_MARK_CAPACITY: usize = 65_536;
const FIRST_KEY: &str = "first";
const DISTINCT_KEY_PREFIX: &str = "key-";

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

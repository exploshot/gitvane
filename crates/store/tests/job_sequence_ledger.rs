use store::{JobSequenceLedger, MAX_ADMITTED_QUERY_KEYS};

#[test]
fn eviction_preserves_a_raised_rejection_floor() {
    let mut ledger = JobSequenceLedger::new().unwrap();
    let population = MAX_ADMITTED_QUERY_KEYS as u32 * 2 + 1;
    let admitted = (1..=population)
        .filter(|sequence| ledger.accept(&format!("retained:{sequence}"), *sequence).unwrap())
        .count();
    assert_eq!(admitted, population as usize);
    assert!(admitted > MAX_ADMITTED_QUERY_KEYS as usize);
    assert!(!ledger.accept("unseen", 1).unwrap());
    assert_eq!(ledger.last_sequence("retained:1").unwrap(), None);
    assert!(!ledger.accept(&format!("retained:{population}"), population).unwrap());
    assert!(ledger.accept("newest", population + 1).unwrap());
}

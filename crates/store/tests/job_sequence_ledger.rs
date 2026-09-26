use shared_errors::Error;
use store::JobSequenceLedger;

const CAPACITY: usize = 2;
const FIRST_KEY: &str = "first";
const SECOND_KEY: &str = "second";
const THIRD_KEY: &str = "third";

#[test]
fn sequence_marks_survive_capacity_pressure_without_unbounded_growth() {
    let mut ledger = JobSequenceLedger::with_capacity(CAPACITY).unwrap();
    ledger.put(FIRST_KEY, 1).unwrap();
    ledger.put(SECOND_KEY, 1).unwrap();

    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));
    assert!(matches!(ledger.put(THIRD_KEY, 1), Err(Error::Store { .. })));
    assert_eq!(ledger.get(THIRD_KEY).unwrap(), None);
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(1));

    ledger.put(FIRST_KEY, 2).unwrap();
    assert_eq!(ledger.get(FIRST_KEY).unwrap(), Some(2));
    assert_eq!(ledger.get(SECOND_KEY).unwrap(), Some(1));
}

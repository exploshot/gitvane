use store::engine::{DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, Engine};

use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};

const REMOVED_FAMILY: [u8; 1] = [0x50];
const REMOVED_KEYSPACES: [[u8; 2]; 2] = [[0x50, 0x01], [0x50, 0x02]];

#[test]
fn rows_of_a_removed_family_stay_untouched_across_an_open() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    let records: Vec<RawRecord> = REMOVED_KEYSPACES
        .into_iter()
        .map(|prefix| ([prefix.as_slice(), &[1, 2, 3]].concat(), vec![0; 10]))
        .collect();
    legacy_engine(&path, ENGINE_FORMAT, &records);

    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open");
    let inspection = engine.inspect(None, 0).expect("inspect");
    engine.close().expect("close");

    assert_eq!(inspection.unregistered_records, records.len());
    assert_eq!(records_with_prefix(&path, &REMOVED_FAMILY), records);
}

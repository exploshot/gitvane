use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use crate::sql_support::scratch;
use store::DURABLE_ENGINE_FILE_NAME;
use store::engine::{
    AUTOMATIC_REVIEWS, DEFAULT_COMMIT_LIMITS, Engine, RecordKey, TEAM_SPACES, stored_engine_format,
};

const PREVIOUS_ENGINE_FORMAT: u32 = 27;
const STORED_VALUE: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 1, 1, 7];

#[test]
fn a_store_without_automatic_reviews_opens_and_keeps_its_records() {
    let directory = scratch();
    let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
    let key = [TEAM_SPACES.prefix().bytes, RecordKey::new().text("kept").as_bytes()].concat();
    let record: RawRecord = (key.clone(), STORED_VALUE.to_vec());
    legacy_engine(&path, PREVIOUS_ENGINE_FORMAT, std::slice::from_ref(&record));

    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let reviews = engine
        .snapshot()
        .expect("snapshot")
        .scan_prefix(&AUTOMATIC_REVIEWS, &RecordKey::new())
        .expect("reviews");
    assert!(reviews.is_empty());
    engine.close().expect("close");

    let format = stored_engine_format(&path).expect("format").expect("stored format");
    assert!(format > PREVIOUS_ENGINE_FORMAT);
    assert_eq!(records_with_prefix(&path, &key), [record]);
}

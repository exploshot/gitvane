use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct CacheRecord {
    revision: u64,
    name: String,
}

#[test]
fn bounded_record_codec_round_trips_fixed_integer_records() {
    let record = CacheRecord { revision: 7, name: "record".to_owned() };
    let encoded = crate::bounded_record_codec::encode(&record, 64, "cache", "cache_v1")
        .expect("encode record");

    assert_eq!(encoded.len(), 2 * std::mem::size_of::<u64>() + record.name.len());
    assert!(matches!(
        crate::bounded_record_codec::decode::<CacheRecord>(
            &encoded,
            64,
            "cache",
            "cache_v1",
            "oversized record",
        ),
        Ok(value) if value == record
    ));
}

#[test]
fn bounded_record_codec_rejects_oversized_and_trailing_data() {
    let record = CacheRecord { revision: 7, name: "record".to_owned() };
    let encoded = crate::bounded_record_codec::encode(&record, 64, "cache", "cache_v1")
        .expect("encode record");
    let oversized = crate::bounded_record_codec::decode::<CacheRecord>(
        &encoded,
        (encoded.len() - 1) as u64,
        "cache",
        "cache_v1",
        "oversized record",
    );
    let mut trailing = encoded;
    trailing.push(0);
    let trailing = crate::bounded_record_codec::decode::<CacheRecord>(
        &trailing,
        64,
        "cache",
        "cache_v1",
        "oversized record",
    );

    assert!(oversized.is_err());
    assert!(trailing.is_err());
}

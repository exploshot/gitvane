use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct CacheRecord {
    revision: u64,
    name: String,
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
    let trailing_free_length = encoded.len();
    let mut trailing = encoded;
    trailing.push(0);
    let trailing = crate::bounded_record_codec::decode::<CacheRecord>(
        &trailing,
        64,
        "cache",
        "cache_v1",
        "oversized record",
    );

    let over_write = crate::bounded_record_codec::encode(
        &record,
        (trailing_free_length - 1) as u64,
        "cache",
        "cache_v1",
    );
    let huge_prefix = crate::bounded_record_codec::decode::<Vec<u64>>(
        &[0xff, 0xff, 0xff, 0xff, 0x0f],
        64,
        "cache",
        "cache_v1",
        "oversized record",
    );

    assert!(oversized.is_err());
    assert!(over_write.is_err());
    assert!(huge_prefix.is_err());
    assert!(trailing.is_err());
}

#[path = "../src/retry_after.rs"]
mod retry_after_source;

use std::time::{Duration, UNIX_EPOCH};

use retry_after_source::{ParsedRetryAfter, RetryAfterParseError, parse_retry_after};

const REFERENCE_EPOCH_SECONDS: u64 = 1_893_456_000;
const FUTURE_DATE: &[u8] = b"Tue, 01 Jan 2030 00:00:10 GMT";
const PAST_DATE: &[u8] = b"Tue, 01 Jan 2030 00:00:00 GMT";
const PRE_EPOCH_DATE: &[u8] = b"Sun, 06 Nov 1966 08:49:37 GMT";
const OVERFLOWING_SECONDS: &[u8] = b"18446744073709551616";
const U64_MAX_SECONDS: &[u8] = b"18446744073709551615";
const MALFORMED_VALUE: &[u8] = b"later";
const OVERSIZED_VALUE: &[u8] = &[b'1'; 129];

#[test]
fn shared_parser_resolves_dates_bounds_and_numeric_overflow() {
    let reference_time = UNIX_EPOCH + Duration::from_secs(REFERENCE_EPOCH_SECONDS);
    let cases = [
        (FUTURE_DATE, Ok(ParsedRetryAfter::Seconds(10))),
        (PAST_DATE, Ok(ParsedRetryAfter::Seconds(0))),
        (PRE_EPOCH_DATE, Err(RetryAfterParseError::Invalid)),
        (U64_MAX_SECONDS, Ok(ParsedRetryAfter::Seconds(u64::MAX))),
        (OVERFLOWING_SECONDS, Ok(ParsedRetryAfter::Overflow)),
        (MALFORMED_VALUE, Err(RetryAfterParseError::Invalid)),
        (OVERSIZED_VALUE, Err(RetryAfterParseError::Invalid)),
    ];
    assert!(!cases.is_empty());
    for (raw, expected) in cases {
        assert_eq!(parse_retry_after(raw, reference_time), expected);
    }
}

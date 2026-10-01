#[path = "../src/issue_retry_after.rs"]
mod issue_retry_after;

use issue_retry_after::{cooldown, FALLBACK_RETRY_SECONDS, MAX_RETRY_SECONDS};
use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

const OVERFLOWING_RETRY_AFTER: &str = "18446744073709551616";
const U64_BOUNDARY_RETRY_AFTER: &str = "18446744073709551615";
const NON_NUMERIC_RETRY_AFTER: &str = "later";

#[test]
fn an_overflowing_numeric_retry_after_uses_the_maximum_cooldown() {
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static(OVERFLOWING_RETRY_AFTER));

    assert_eq!(cooldown(&headers), MAX_RETRY_SECONDS);
}

#[test]
fn the_u64_boundary_is_accepted_and_capped() {
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static(U64_BOUNDARY_RETRY_AFTER));

    assert_eq!(cooldown(&headers), MAX_RETRY_SECONDS);
}

#[test]
fn non_numeric_retry_after_uses_the_fallback() {
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static(NON_NUMERIC_RETRY_AFTER));

    assert_eq!(cooldown(&headers), FALLBACK_RETRY_SECONDS);
}

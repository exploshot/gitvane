use std::time::SystemTime;

use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::retry_after::{ParsedRetryAfter, RetryAfterParseError, parse_retry_after};

pub const FALLBACK_RETRY_SECONDS: u64 = 60;
pub const MIN_RETRY_SECONDS: u64 = 1;
pub const MAX_RETRY_SECONDS: u64 = 86_400;

pub fn cooldown(headers: &HeaderMap) -> u64 {
    let parsed = headers.get(RETRY_AFTER).and_then(|header| {
        match parse_retry_after(header.as_bytes(), SystemTime::now()) {
            Ok(ParsedRetryAfter::Seconds(seconds)) => Some(seconds),
            Ok(ParsedRetryAfter::Overflow) => Some(MAX_RETRY_SECONDS),
            Err(RetryAfterParseError::Invalid) => None,
        }
    });
    match parsed {
        Some(seconds) => seconds.clamp(MIN_RETRY_SECONDS, MAX_RETRY_SECONDS),
        None => FALLBACK_RETRY_SECONDS.clamp(MIN_RETRY_SECONDS, MAX_RETRY_SECONDS),
    }
}

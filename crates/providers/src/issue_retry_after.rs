use std::num::IntErrorKind;
use std::time::SystemTime;

use reqwest::header::{HeaderMap, RETRY_AFTER};

pub const FALLBACK_RETRY_SECONDS: u64 = 60;
pub const MIN_RETRY_SECONDS: u64 = 1;
pub const MAX_RETRY_SECONDS: u64 = 86_400;
const MAX_RETRY_HEADER_BYTES: usize = 128;

pub fn cooldown(headers: &HeaderMap) -> u64 {
    let parsed = headers.get(RETRY_AFTER).and_then(|header| {
        let value = header.to_str().ok()?;
        if value.len() > MAX_RETRY_HEADER_BYTES {
            return None;
        }
        if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
            return match value.parse::<u64>() {
                Ok(seconds) => Some(seconds),
                Err(error) if *error.kind() == IntErrorKind::PosOverflow => Some(MAX_RETRY_SECONDS),
                Err(_) => None,
            };
        }
        let deadline = httpdate::parse_http_date(value).ok()?;
        let seconds = match deadline.duration_since(SystemTime::now()) {
            Ok(remaining) => remaining.as_secs(),
            Err(_) => 0,
        };
        Some(seconds)
    });
    match parsed {
        Some(seconds) => seconds.clamp(MIN_RETRY_SECONDS, MAX_RETRY_SECONDS),
        None => FALLBACK_RETRY_SECONDS.clamp(MIN_RETRY_SECONDS, MAX_RETRY_SECONDS),
    }
}

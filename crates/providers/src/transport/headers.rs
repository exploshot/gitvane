use reqwest::header::HeaderMap;
use shared_errors::{Error, Result};

pub const MAX_HEADER_DIGITS: usize = 18;
pub const RATE_LIMIT_LIMIT_HEADERS: [&str; 2] = ["x-ratelimit-limit", "ratelimit-limit"];
pub const RATE_LIMIT_REMAINING_HEADERS: [&str; 2] =
    ["x-ratelimit-remaining", "ratelimit-remaining"];
pub const RATE_LIMIT_RESET_HEADERS: [&str; 2] = ["x-ratelimit-reset", "ratelimit-reset"];
pub const RETRY_AFTER_HEADER: &str = "retry-after";

const DECIMAL_RADIX: u64 = 10;
const ASCII_ZERO: u8 = b'0';
const MALFORMED_NUMERIC_HEADER: &str = "provider numeric header is malformed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderReading {
    Absent,
    Value(u64),
    Malformed,
}

pub(crate) fn decimal(digits: &[u8]) -> u64 {
    digits.iter().fold(0, |total, byte| {
        total
            .saturating_mul(DECIMAL_RADIX)
            .saturating_add(u64::from(byte.saturating_sub(ASCII_ZERO)))
    })
}

pub fn read_numeric_header(headers: &HeaderMap, name: &str) -> HeaderReading {
    let Some(value) = headers.get(name) else {
        return HeaderReading::Absent;
    };
    let raw = value.as_bytes().trim_ascii();
    let well_formed =
        !raw.is_empty() && raw.len() <= MAX_HEADER_DIGITS && raw.iter().all(u8::is_ascii_digit);
    if !well_formed {
        return HeaderReading::Malformed;
    }
    HeaderReading::Value(decimal(raw))
}

pub fn read_first_numeric_header(headers: &HeaderMap, names: &[&str]) -> HeaderReading {
    for name in names {
        match read_numeric_header(headers, name) {
            HeaderReading::Absent => continue,
            found => return found,
        }
    }
    HeaderReading::Absent
}

fn resolved(reading: HeaderReading) -> Result<Option<u64>> {
    match reading {
        HeaderReading::Absent => Ok(None),
        HeaderReading::Value(value) => Ok(Some(value)),
        HeaderReading::Malformed => {
            Err(Error::Validation { reason: MALFORMED_NUMERIC_HEADER.to_owned() })
        }
    }
}

pub fn numeric_header(headers: &HeaderMap, name: &str) -> Result<Option<u64>> {
    resolved(read_numeric_header(headers, name))
}

pub fn first_numeric_header(headers: &HeaderMap, names: &[&str]) -> Result<Option<u64>> {
    resolved(read_first_numeric_header(headers, names))
}

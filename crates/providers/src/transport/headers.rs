use std::time::{Duration, UNIX_EPOCH};

use reqwest::header::HeaderMap;
use shared_errors::{Error, Result};
use shared_types::pull_request_inbox::MAX_CONDITIONAL_VALIDATOR_BYTES;

use crate::contract::time::Timestamp;

pub const MAX_HEADER_DIGITS: usize = 18;
const MAX_RETRY_AFTER_DATE_BYTES: usize = 128;
const MALFORMED_RETRY_AFTER_DATE: &str = "provider retry-after date is malformed";
const MALFORMED_SERVER_DATE: &str = "provider date header is malformed";
pub const DATE_HEADER: &str = "date";
pub const RATE_LIMIT_LIMIT_HEADERS: [&str; 2] = ["x-ratelimit-limit", "ratelimit-limit"];
pub const RATE_LIMIT_REMAINING_HEADERS: [&str; 2] =
    ["x-ratelimit-remaining", "ratelimit-remaining"];
pub const RATE_LIMIT_RESET_HEADERS: [&str; 2] = ["x-ratelimit-reset", "ratelimit-reset"];
pub const RETRY_AFTER_HEADER: &str = "retry-after";
pub const ETAG_HEADER: &str = "etag";
pub const LAST_MODIFIED_HEADER: &str = "last-modified";
pub const IF_NONE_MATCH_HEADER: &str = "if-none-match";
pub const IF_MODIFIED_SINCE_HEADER: &str = "if-modified-since";
pub const POLL_INTERVAL_HEADER: &str = "x-poll-interval";
pub const MAX_VALIDATOR_BYTES: usize = MAX_CONDITIONAL_VALIDATOR_BYTES;
pub const MIN_POLL_INTERVAL_SECONDS: u64 = 60;
pub const MAX_POLL_INTERVAL_SECONDS: u64 = 3_600;

const DECIMAL_RADIX: u64 = 10;
const ASCII_ZERO: u8 = b'0';
pub const MALFORMED_NUMERIC_HEADER: &str = "provider numeric header is malformed";
const MALFORMED_POLL_INTERVAL: &str = "provider poll interval header is malformed";
const WEAK_ETAG_PREFIX: &[u8] = b"W/";
const ETAG_QUOTE: u8 = b'"';
const HEADER_SPACE: u8 = b' ';
const MIN_QUOTED_ETAG_BYTES: usize = 2;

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
    if headers.get_all(name).iter().count() > 1 {
        return HeaderReading::Malformed;
    }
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
    let mut found = None;
    for name in names {
        match read_numeric_header(headers, name) {
            HeaderReading::Absent => continue,
            HeaderReading::Malformed => return HeaderReading::Malformed,
            HeaderReading::Value(value) => {
                if found.is_some_and(|previous| previous != value) {
                    return HeaderReading::Malformed;
                }
                found = Some(value);
            }
        }
    }
    match found {
        Some(value) => HeaderReading::Value(value),
        None => HeaderReading::Absent,
    }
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

pub fn retry_after_date_seconds(raw: &[u8], now: &Timestamp) -> Result<u64> {
    if raw.len() > MAX_RETRY_AFTER_DATE_BYTES {
        return Err(Error::Validation { reason: MALFORMED_RETRY_AFTER_DATE.to_owned() });
    }
    let value = std::str::from_utf8(raw)
        .map_err(|_| Error::Validation { reason: MALFORMED_RETRY_AFTER_DATE.to_owned() })?;
    let date = httpdate::parse_http_date(value)
        .map_err(|_| Error::Validation { reason: MALFORMED_RETRY_AFTER_DATE.to_owned() })?;
    if date < UNIX_EPOCH {
        return Ok(0);
    }
    let seconds = date
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Validation { reason: MALFORMED_RETRY_AFTER_DATE.to_owned() })?
        .as_secs();
    Ok(seconds.saturating_sub(now.seconds_since_epoch()))
}

pub fn server_clock_offset_seconds(headers: &HeaderMap, local_seconds: i64) -> Result<Option<i64>> {
    let Some(value) = headers.get(DATE_HEADER) else {
        return Ok(None);
    };
    let malformed = || Error::Validation { reason: MALFORMED_SERVER_DATE.to_owned() };
    if value.len() > MAX_RETRY_AFTER_DATE_BYTES {
        return Err(malformed());
    }
    let text = value.to_str().map_err(|_| malformed())?;
    let date = httpdate::parse_http_date(text).map_err(|_| malformed())?;
    let server_seconds = date.duration_since(UNIX_EPOCH).map_err(|_| malformed())?.as_secs();
    let server_seconds = i64::try_from(server_seconds).map_err(|_| malformed())?;
    Ok(Some(server_seconds.saturating_sub(local_seconds)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidatorReading {
    Absent,
    Valid(String),
    Malformed,
}

fn single_header<'a>(
    headers: &'a HeaderMap,
    name: &str,
) -> Option<std::result::Result<&'a [u8], ()>> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return Some(Err(()));
    }
    Some(Ok(first.as_bytes()))
}

fn is_quoted_opaque_tag(opaque: &[u8]) -> bool {
    opaque.len() >= MIN_QUOTED_ETAG_BYTES
        && opaque.first() == Some(&ETAG_QUOTE)
        && opaque.last() == Some(&ETAG_QUOTE)
        && opaque[1..opaque.len() - 1]
            .iter()
            .all(|byte| byte.is_ascii_graphic() && *byte != ETAG_QUOTE)
}

pub fn is_valid_etag(raw: &[u8]) -> bool {
    if raw.len() > MAX_VALIDATOR_BYTES {
        return false;
    }
    match raw.strip_prefix(WEAK_ETAG_PREFIX) {
        Some(weak) => is_quoted_opaque_tag(weak),
        None => is_quoted_opaque_tag(raw),
    }
}

pub fn is_valid_last_modified(raw: &[u8]) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_VALIDATOR_BYTES
        && raw.first() != Some(&HEADER_SPACE)
        && raw.last() != Some(&HEADER_SPACE)
        && raw.iter().all(|byte| byte.is_ascii_graphic() || *byte == HEADER_SPACE)
}

fn read_validator(headers: &HeaderMap, name: &str, accepts: fn(&[u8]) -> bool) -> ValidatorReading {
    match single_header(headers, name) {
        None => ValidatorReading::Absent,
        Some(Err(())) => ValidatorReading::Malformed,
        Some(Ok(raw)) if accepts(raw) => match std::str::from_utf8(raw) {
            Ok(text) => ValidatorReading::Valid(text.to_owned()),
            Err(_) => ValidatorReading::Malformed,
        },
        Some(Ok(_)) => ValidatorReading::Malformed,
    }
}

pub fn read_etag(headers: &HeaderMap) -> ValidatorReading {
    read_validator(headers, ETAG_HEADER, is_valid_etag)
}

pub fn read_last_modified(headers: &HeaderMap) -> ValidatorReading {
    read_validator(headers, LAST_MODIFIED_HEADER, is_valid_last_modified)
}

pub fn clamp_poll_interval(seconds: u64) -> Duration {
    Duration::from_secs(seconds.clamp(MIN_POLL_INTERVAL_SECONDS, MAX_POLL_INTERVAL_SECONDS))
}

pub fn poll_interval(headers: &HeaderMap) -> Result<Option<Duration>> {
    if headers.get_all(POLL_INTERVAL_HEADER).iter().count() > 1 {
        return Err(Error::Validation { reason: MALFORMED_POLL_INTERVAL.to_owned() });
    }
    match read_numeric_header(headers, POLL_INTERVAL_HEADER) {
        HeaderReading::Absent => Ok(None),
        HeaderReading::Value(seconds) => Ok(Some(clamp_poll_interval(seconds))),
        HeaderReading::Malformed => {
            Err(Error::Validation { reason: MALFORMED_POLL_INTERVAL.to_owned() })
        }
    }
}

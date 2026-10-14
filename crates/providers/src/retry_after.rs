use std::num::IntErrorKind;
use std::time::SystemTime;

pub const MAX_RETRY_AFTER_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryAfterParseError {
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParsedRetryAfter {
    Seconds(u64),
    Overflow,
}

pub(crate) fn parse_retry_after(
    raw: &[u8],
    reference_time: SystemTime,
) -> std::result::Result<ParsedRetryAfter, RetryAfterParseError> {
    if raw.len() > MAX_RETRY_AFTER_BYTES {
        return Err(RetryAfterParseError::Invalid);
    }
    if raw.iter().any(|byte| !(b' '..=b'~').contains(byte)) {
        return Err(RetryAfterParseError::Invalid);
    }
    let value = std::str::from_utf8(raw).map_err(|_| RetryAfterParseError::Invalid)?;
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return match value.parse::<u64>() {
            Ok(seconds) => Ok(ParsedRetryAfter::Seconds(seconds)),
            Err(error) if *error.kind() == IntErrorKind::PosOverflow => {
                Ok(ParsedRetryAfter::Overflow)
            }
            Err(_) => Err(RetryAfterParseError::Invalid),
        };
    }
    let deadline = httpdate::parse_http_date(value).map_err(|_| RetryAfterParseError::Invalid)?;
    let seconds = match deadline.duration_since(reference_time) {
        Ok(remaining) => remaining.as_secs(),
        Err(_) => 0,
    };
    Ok(ParsedRetryAfter::Seconds(seconds))
}

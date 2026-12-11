use std::num::TryFromIntError;
use std::time::{SystemTime, SystemTimeError, UNIX_EPOCH};

#[derive(Debug)]
pub enum UnixMillisError {
    Clock(SystemTimeError),
    Overflow(TryFromIntError),
}

pub fn now() -> std::result::Result<i64, UnixMillisError> {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).map_err(UnixMillisError::Clock)?;
    i64::try_from(elapsed.as_millis()).map_err(UnixMillisError::Overflow)
}

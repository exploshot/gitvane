use crate::symbols;
use std::fmt::Display;
use std::time::SystemTime;

use chrono::{DateTime, Local, TimeZone, Utc};
use shared_errors::{Error, Result};

use crate::copy;
pub use crate::copy::ago_long as relative_long;
pub use texts::age::age_short as relative_short;

pub const MILLIS_PER_SECOND: i64 = 1_000;
pub(crate) const SECONDS_PER_MINUTE: i64 = 60;
pub(crate) const SECONDS_PER_HOUR: i64 = 3_600;
pub(crate) const SECONDS_PER_DAY: i64 = 86_400;
const RELATIVE_BUCKET_SECONDS: i64 = SECONDS_PER_MINUTE;

pub fn stored_notice(sign_in: bool, rest: Option<String>) -> Option<String> {
    let sign_in = sign_in.then(|| copy::STORED_SIGN_IN_AGAIN.as_str().to_owned());
    let parts: Vec<String> = sign_in.into_iter().chain(rest).collect();
    (!parts.is_empty()).then(|| parts.join(symbols::STORED_SEPARATOR))
}

pub fn stored_age(fetched_millis: i64, now_seconds: i64) -> String {
    copy::stored_from(relative_short(fetched_millis / MILLIS_PER_SECOND, now_seconds))
}

pub fn relative_bucket(now: SystemTime) -> i64 {
    epoch_seconds(now).div_euclid(RELATIVE_BUCKET_SECONDS)
}

pub fn epoch_seconds(now: SystemTime) -> i64 {
    DateTime::<Utc>::from(now).timestamp()
}

pub fn checked_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at).with_timezone(zone).format(copy::CHECKED_FORMAT.as_str()).to_string()
}

pub fn opened_label<Tz: TimeZone>(millis: i64, zone: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from_timestamp_millis(millis)
        .filter(|_| millis > 0)
        .map(|at| at.with_timezone(zone).format(copy::OPENED_FORMAT.as_str()).to_string())
}

pub fn day_label<Tz: TimeZone>(millis: i64, zone: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from_timestamp_millis(millis)
        .map(|at| at.with_timezone(zone).format(copy::DAY_FORMAT.as_str()).to_string())
}

pub fn message_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at)
        .with_timezone(zone)
        .format(copy::MESSAGE_TIME_FORMAT.as_str())
        .to_string()
}

pub fn log_time_label<Tz: TimeZone>(token: &str, zone: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    DateTime::parse_from_rfc3339(token)
        .ok()
        .map(|at| at.with_timezone(zone).format(copy::CHECK_LOG_TIME_FORMAT.as_str()).to_string())
}

pub fn local_label(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format(copy::FETCHED_FORMAT.as_str()).to_string()
}

pub fn absolute_label(millis: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(millis).map(local_label)
}

pub fn grant_time_label(unix_seconds: i64, subject: &str) -> Result<String> {
    let granted = DateTime::from_timestamp(unix_seconds, 0).ok_or_else(|| Error::Validation {
        reason: format!("{}: {subject}", copy::REPO_SETTINGS_GRANT_TIMESTAMP_INVALID),
    })?;
    Ok(local_label(granted))
}

pub fn fetched_label(millis: Option<i64>) -> String {
    match millis.and_then(absolute_label) {
        Some(label) => label,
        None => copy::FETCHED_UNAVAILABLE.to_owned(),
    }
}

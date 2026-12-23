use std::fmt::Display;
use std::time::SystemTime;

use chrono::{DateTime, Local, TimeZone, Utc};
use shared_errors::{Error, Result};

use crate::copy;

const RELATIVE_NOW_SECONDS: i64 = 45;
pub(crate) const MILLIS_PER_SECOND: i64 = 1_000;
pub(crate) const SECONDS_PER_MINUTE: i64 = 60;
pub(crate) const SECONDS_PER_HOUR: i64 = 3_600;
pub(crate) const SECONDS_PER_DAY: i64 = 86_400;
const RELATIVE_UNITS: [(i64, i64, &str); 3] = [
    (SECONDS_PER_MINUTE, 1, "s"),
    (SECONDS_PER_HOUR, SECONDS_PER_MINUTE, "m"),
    (SECONDS_PER_DAY, SECONDS_PER_HOUR, "h"),
];
const RELATIVE_LONGEST_SUFFIX: &str = "d";
const RELATIVE_BUCKET_SECONDS: i64 = SECONDS_PER_MINUTE;

pub fn relative_bucket(now: SystemTime) -> i64 {
    epoch_seconds(now).div_euclid(RELATIVE_BUCKET_SECONDS)
}

pub fn relative_short(timestamp: i64, now: i64) -> String {
    let elapsed = now.saturating_sub(timestamp).max(0);
    if elapsed < RELATIVE_NOW_SECONDS {
        return copy::RELATIVE_NOW.to_owned();
    }
    for (limit, divisor, suffix) in RELATIVE_UNITS {
        if elapsed < limit {
            return copy::relative_elapsed(elapsed / divisor, suffix);
        }
    }
    copy::relative_elapsed(elapsed / SECONDS_PER_DAY, RELATIVE_LONGEST_SUFFIX)
}

pub fn epoch_seconds(now: SystemTime) -> i64 {
    DateTime::<Utc>::from(now).timestamp()
}

pub fn checked_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at).with_timezone(zone).format(copy::CHECKED_FORMAT).to_string()
}

pub fn opened_label<Tz: TimeZone>(millis: i64, zone: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from_timestamp_millis(millis)
        .filter(|_| millis > 0)
        .map(|at| at.with_timezone(zone).format(copy::OPENED_FORMAT).to_string())
}

pub fn message_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at).with_timezone(zone).format(copy::MESSAGE_TIME_FORMAT).to_string()
}

pub fn log_time_label<Tz: TimeZone>(token: &str, zone: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    DateTime::parse_from_rfc3339(token)
        .ok()
        .map(|at| at.with_timezone(zone).format(copy::CHECK_LOG_TIME_FORMAT).to_string())
}

pub fn local_label(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format(copy::FETCHED_FORMAT).to_string()
}

pub fn absolute_label(millis: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(millis).map(local_label)
}

pub fn clock_label(unix_seconds: i64) -> Option<String> {
    DateTime::from_timestamp(unix_seconds, 0)
        .map(|at| at.with_timezone(&Local).format(copy::CHECKED_FORMAT).to_string())
}

pub fn grant_time_label(unix_seconds: i64, subject: &str) -> Result<String> {
    let granted = DateTime::from_timestamp(unix_seconds, 0).ok_or_else(|| Error::Validation {
        reason: format!("{}: {subject}", copy::REPO_SETTINGS_GRANT_TIMESTAMP_INVALID),
    })?;
    Ok(local_label(granted))
}

pub fn fetched_label(millis: Option<i64>) -> String {
    match millis.and_then(DateTime::<Utc>::from_timestamp_millis) {
        Some(at) => at.format(copy::FETCHED_FORMAT).to_string(),
        None => copy::FETCHED_UNAVAILABLE.to_owned(),
    }
}

struct RelativeUnit {
    divisor_seconds: i64,
    singular: Option<&'static str>,
    plural: &'static str,
}

const SECOND: RelativeUnit =
    RelativeUnit { divisor_seconds: 1, singular: None, plural: copy::RELATIVE_SECONDS };
const MINUTE: RelativeUnit = RelativeUnit {
    divisor_seconds: SECONDS_PER_MINUTE,
    singular: Some(copy::RELATIVE_MINUTE_AGO),
    plural: copy::RELATIVE_MINUTES,
};
const HOUR: RelativeUnit = RelativeUnit {
    divisor_seconds: SECONDS_PER_HOUR,
    singular: Some(copy::RELATIVE_HOUR_AGO),
    plural: copy::RELATIVE_HOURS,
};
const DAY: RelativeUnit = RelativeUnit {
    divisor_seconds: SECONDS_PER_DAY,
    singular: Some(copy::RELATIVE_YESTERDAY),
    plural: copy::RELATIVE_DAYS,
};

pub fn relative_long(now_seconds: i64, timestamp: i64) -> String {
    let elapsed = now_seconds.saturating_sub(timestamp).max(0);
    if elapsed < RELATIVE_NOW_SECONDS {
        return copy::RELATIVE_NOW.to_owned();
    }
    let unit = if elapsed < MINUTE.divisor_seconds {
        SECOND
    } else if elapsed < HOUR.divisor_seconds {
        MINUTE
    } else if elapsed < DAY.divisor_seconds {
        HOUR
    } else {
        DAY
    };
    match (elapsed / unit.divisor_seconds, unit.singular) {
        (1, Some(singular)) => singular.to_owned(),
        (amount, _) => copy::relative_plural(amount, unit.plural),
    }
}

pub fn fetch_time_label(seconds: Option<i64>) -> String {
    match seconds.and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0)) {
        Some(at) => local_label(at),
        None => copy::FETCHED_UNAVAILABLE.to_owned(),
    }
}

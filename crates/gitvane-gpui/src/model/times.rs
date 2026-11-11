use std::fmt::Display;
use std::time::SystemTime;

use chrono::{DateTime, TimeZone, Utc};

use crate::copy;

const RELATIVE_NOW_SECONDS: i64 = 45;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const RELATIVE_UNITS: [(i64, i64, &str); 3] = [
    (SECONDS_PER_MINUTE, 1, "s"),
    (SECONDS_PER_HOUR, SECONDS_PER_MINUTE, "m"),
    (SECONDS_PER_DAY, SECONDS_PER_HOUR, "h"),
];
const RELATIVE_LONGEST_SUFFIX: &str = "d";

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

pub fn message_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at).with_timezone(zone).format(copy::MESSAGE_TIME_FORMAT).to_string()
}

const NOW_SECONDS: i64 = 45;

struct RelativeUnit {
    divisor_seconds: i64,
    singular: &'static str,
    plural: &'static str,
}

const SECOND: RelativeUnit =
    RelativeUnit { divisor_seconds: 1, singular: "1 second ago", plural: "seconds" };
const MINUTE: RelativeUnit =
    RelativeUnit { divisor_seconds: 60, singular: "1 minute ago", plural: "minutes" };
const HOUR: RelativeUnit =
    RelativeUnit { divisor_seconds: 3_600, singular: "1 hour ago", plural: "hours" };
const DAY: RelativeUnit =
    RelativeUnit { divisor_seconds: 86_400, singular: "yesterday", plural: "days" };

pub fn relative_long(now_seconds: i64, timestamp: i64) -> String {
    let elapsed = now_seconds.saturating_sub(timestamp).max(0);
    if elapsed < NOW_SECONDS {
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
    match elapsed / unit.divisor_seconds {
        1 => unit.singular.to_owned(),
        amount => copy::relative_plural(amount, unit.plural),
    }
}

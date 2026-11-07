use std::fmt::Display;
use std::time::SystemTime;

use chrono::{DateTime, TimeZone, Utc};

use crate::copy;

pub fn opened_label<Tz: TimeZone>(millis: i64, zone: &Tz) -> Option<String>
where
    Tz::Offset: Display,
{
    DateTime::from_timestamp_millis(millis)
        .map(|utc| utc.with_timezone(zone).format(copy::OPENED_FORMAT).to_string())
}

pub fn checked_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at).with_timezone(zone).format(copy::CHECKED_FORMAT).to_string()
}

use std::fmt::Display;
use std::time::SystemTime;

use chrono::{DateTime, TimeZone, Utc};

use crate::copy;

pub fn checked_label<Tz: TimeZone>(at: SystemTime, zone: &Tz) -> String
where
    Tz::Offset: Display,
{
    DateTime::<Utc>::from(at).with_timezone(zone).format(copy::CHECKED_FORMAT).to_string()
}

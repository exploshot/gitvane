use std::time::SystemTime;

use chrono::{DateTime, Local};

use crate::copy;

pub(crate) fn opened_label(millis: i64) -> String {
    match DateTime::from_timestamp_millis(millis) {
        Some(utc) => utc.with_timezone(&Local).format(copy::OPENED_FORMAT).to_string(),
        None => copy::UNKNOWN.to_owned(),
    }
}

pub(crate) fn checked_label(at: SystemTime) -> String {
    DateTime::<Local>::from(at).format(copy::CHECKED_FORMAT).to_string()
}

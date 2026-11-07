use std::time::{Duration, SystemTime};

use chrono::{FixedOffset, Utc};
use gitvane_gpui::model::times::{checked_label, opened_label};

const SECONDS_PER_HOUR: i32 = 3600;
const AFTERNOON_SECONDS: u64 = 13 * SECONDS_PER_HOUR as u64 + HALF_HOUR_SECONDS;
const HALF_HOUR_SECONDS: u64 = 1800;
const MILLIS_PER_HOUR: i64 = 3_600_000;
const LATE_UTC_HOURS: i64 = 23;

#[test]
fn opened_label_formats_day_and_month_in_the_injected_zone() {
    let late_utc = LATE_UTC_HOURS * MILLIS_PER_HOUR;
    assert_eq!(opened_label(late_utc, &Utc).as_deref(), Some("Jan 1"));
    let ahead = FixedOffset::east_opt(2 * SECONDS_PER_HOUR).expect("offset in range");
    assert_eq!(opened_label(late_utc, &ahead).as_deref(), Some("Jan 2"));
}

#[test]
fn opened_label_is_absent_for_an_unrepresentable_timestamp() {
    assert_eq!(opened_label(i64::MAX, &Utc), None);
    assert_eq!(opened_label(i64::MIN, &Utc), None);
}

#[test]
fn checked_label_formats_the_time_in_the_injected_zone() {
    let afternoon = SystemTime::UNIX_EPOCH + Duration::from_secs(AFTERNOON_SECONDS);
    assert_eq!(checked_label(afternoon, &Utc), "1:30 PM");
    let behind = FixedOffset::west_opt(SECONDS_PER_HOUR).expect("offset in range");
    assert_eq!(checked_label(afternoon, &behind), "12:30 PM");
}

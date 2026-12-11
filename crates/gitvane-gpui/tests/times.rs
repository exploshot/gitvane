use std::time::{Duration, SystemTime};

use chrono::{FixedOffset, Utc};
use gitvane_gpui::model::times::checked_label;

const SECONDS_PER_HOUR: i32 = 3600;
const AFTERNOON_SECONDS: u64 = 13 * SECONDS_PER_HOUR as u64 + HALF_HOUR_SECONDS;
const HALF_HOUR_SECONDS: u64 = 1800;

#[test]
fn checked_label_formats_the_time_in_the_injected_zone() {
    let afternoon = SystemTime::UNIX_EPOCH + Duration::from_secs(AFTERNOON_SECONDS);
    assert_eq!(checked_label(afternoon, &Utc), "1:30 PM");
    let behind = FixedOffset::west_opt(SECONDS_PER_HOUR).expect("offset in range");
    assert_eq!(checked_label(afternoon, &behind), "12:30 PM");
}

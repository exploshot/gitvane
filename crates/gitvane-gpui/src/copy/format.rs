use gitvane_core::relative_time::{AgeUnit, relative_age};

const THOUSANDS_GROUP: usize = 3;
const BYTE_UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
const BYTE_LAST_UNIT: &str = "TiB";
const BYTE_UNIT_STEP: u128 = 1024;
const BYTE_DECIMAL_SCALE: f64 = 10.0;

pub fn group_thousands(value: u64) -> String {
    let digits = value.to_string();
    let lead = digits.len() % THOUSANDS_GROUP;
    let mut grouped = String::with_capacity(digits.len() * 2);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (index + THOUSANDS_GROUP - lead).is_multiple_of(THOUSANDS_GROUP) {
            grouped.push_str(&super::FORMAT_THOUSANDS_SEPARATOR);
        }
        grouped.push(digit);
    }
    grouped
}

pub fn decimal(value: impl Into<f64>, digits: usize) -> String {
    let value = value.into();
    format!("{value:.digits$}").replace('.', &super::FORMAT_DECIMAL_SEPARATOR)
}

pub fn scaled_bytes(bytes: u128) -> String {
    if bytes < BYTE_UNIT_STEP {
        return format!("{bytes} B");
    }
    let step = BYTE_UNIT_STEP as f64;
    let mut value = bytes as f64;
    for unit in BYTE_UNITS {
        value /= step;
        let rounded = (value * BYTE_DECIMAL_SCALE).round() / BYTE_DECIMAL_SCALE;
        if rounded < step {
            return format!("{} {unit}", decimal(rounded, 1));
        }
    }
    format!("{} {BYTE_LAST_UNIT}", decimal(value / step, 1))
}

pub fn ago_short(timestamp: i64, now: i64) -> String {
    match relative_age(timestamp, now) {
        None => super::RELATIVE_NOW.to_owned(),
        Some((amount, AgeUnit::Seconds)) => super::ago_seconds(amount),
        Some((amount, AgeUnit::Minutes)) => super::ago_minutes(amount),
        Some((amount, AgeUnit::Hours)) => super::ago_hours(amount),
        Some((amount, AgeUnit::Days)) => super::ago_days(amount),
    }
}

pub fn fetch_relative(last_fetched_unix: Option<i64>, now: i64) -> Option<String> {
    let timestamp = last_fetched_unix?;
    (timestamp <= now).then(|| ago_short(timestamp, now))
}

pub fn ago_long(now: i64, timestamp: i64) -> String {
    match relative_age(timestamp, now) {
        None => super::RELATIVE_NOW.to_owned(),
        Some((amount, AgeUnit::Seconds)) => super::relative_seconds(amount),
        Some((amount, AgeUnit::Minutes)) => super::relative_minutes(amount),
        Some((amount, AgeUnit::Hours)) => super::relative_hours(amount),
        Some((amount, AgeUnit::Days)) => super::relative_days(amount),
    }
}

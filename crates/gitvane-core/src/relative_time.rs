const RELATIVE_NOW_SECONDS: i64 = 45;
const RELATIVE_NOW: &str = "now";
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const RELATIVE_UNITS: [(i64, i64, AgeUnit); 3] = [
    (SECONDS_PER_MINUTE, 1, AgeUnit::Seconds),
    (SECONDS_PER_HOUR, SECONDS_PER_MINUTE, AgeUnit::Minutes),
    (SECONDS_PER_DAY, SECONDS_PER_HOUR, AgeUnit::Hours),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgeUnit {
    Seconds,
    Minutes,
    Hours,
    Days,
}

impl AgeUnit {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Seconds => "s",
            Self::Minutes => "m",
            Self::Hours => "h",
            Self::Days => "d",
        }
    }
}

pub fn relative_age(timestamp: i64, now: i64) -> Option<(i64, AgeUnit)> {
    let elapsed = now.saturating_sub(timestamp).max(0);
    if elapsed < RELATIVE_NOW_SECONDS {
        return None;
    }
    for (limit, divisor, unit) in RELATIVE_UNITS {
        if elapsed < limit {
            return Some((elapsed / divisor, unit));
        }
    }
    Some((elapsed / SECONDS_PER_DAY, AgeUnit::Days))
}

pub fn fetch_relative(last_fetched_unix: Option<i64>, now: i64) -> Option<String> {
    let timestamp = last_fetched_unix?;
    (timestamp <= now).then(|| relative_short(timestamp, now))
}

pub fn relative_short(timestamp: i64, now: i64) -> String {
    match relative_age(timestamp, now) {
        Some((amount, unit)) => format!("{amount}{} ago", unit.suffix()),
        None => RELATIVE_NOW.to_owned(),
    }
}

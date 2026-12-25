const RELATIVE_NOW_SECONDS: i64 = 45;
const RELATIVE_NOW: &str = "now";
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const RELATIVE_UNITS: [(i64, i64, &str); 3] = [
    (SECONDS_PER_MINUTE, 1, "s"),
    (SECONDS_PER_HOUR, SECONDS_PER_MINUTE, "m"),
    (SECONDS_PER_DAY, SECONDS_PER_HOUR, "h"),
];
const RELATIVE_LONGEST_SUFFIX: &str = "d";

pub fn fetch_relative(last_fetched_unix: Option<i64>, now: i64) -> Option<String> {
    let timestamp = last_fetched_unix?;
    (timestamp <= now).then(|| relative_short(timestamp, now))
}

pub fn relative_short(timestamp: i64, now: i64) -> String {
    let elapsed = now.saturating_sub(timestamp).max(0);
    if elapsed < RELATIVE_NOW_SECONDS {
        return RELATIVE_NOW.to_owned();
    }
    for (limit, divisor, suffix) in RELATIVE_UNITS {
        if elapsed < limit {
            return format!("{}{suffix} ago", elapsed / divisor);
        }
    }
    format!("{}{RELATIVE_LONGEST_SUFFIX} ago", elapsed / SECONDS_PER_DAY)
}

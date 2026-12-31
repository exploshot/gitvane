use jiff::civil::{DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, Zoned};
use shared_types::agent_runtime::IsolationClass;

// forms of codex-rs/protocol/src/error.rs at tag rust-v0.157.0
const LIMIT_HEAD: &str = "You’ve hit your usage limit";
const BARE_HEAD_REST: &str = ".";
const BARE_RETRY: &str = " Try again at ";
const CLAUSE_HEAD_RESTS: [&str; 2] = [". ", " for "];
const CLAUSE_RETRY: &str = " or try again at ";
const SENTENCE_END: &str = ".";
const TIME_FORMAT: &str = "%-I:%M %p";
const MONTH_DAY_FORMAT: &str = "%b %-d";
const YEAR_TIME_FORMAT: &str = "%Y %-I:%M %p";
const DAY_SUFFIX_BYTES: usize = 2;
const PRINTED_PRECISION: SignedDuration = SignedDuration::from_mins(1);
const MAX_RESET_AHEAD: SignedDuration = SignedDuration::from_hours(31 * 24);

pub fn cli_clock(isolation: IsolationClass) -> Zoned {
    Timestamp::now().to_zoned(match isolation {
        IsolationClass::MicroVm => TimeZone::UTC,
        IsolationClass::Host => TimeZone::system(),
    })
}

pub(crate) fn codex_reset_at(message: &str, now: &Zoned) -> Option<Timestamp> {
    let message = message.replace('\'', "’");
    let body = message.strip_prefix(LIMIT_HEAD)?.strip_suffix(SENTENCE_END)?;
    let printed = match body.rsplit_once(CLAUSE_RETRY) {
        Some((rest, printed)) if CLAUSE_HEAD_RESTS.iter().any(|head| rest.starts_with(head)) => {
            printed
        }
        _ => body.strip_prefix(BARE_HEAD_REST)?.strip_prefix(BARE_RETRY)?,
    };
    let reset = match printed.split_once(", ") {
        Some((month_day, year_time)) => dated_reset(month_day, year_time, now.time_zone())?,
        None => daily_reset(printed, now)?,
    };
    let ahead = reset.duration_since(now.timestamp());
    (ahead.is_positive() && ahead <= MAX_RESET_AHEAD).then_some(reset)
}

fn daily_reset(printed: &str, now: &Zoned) -> Option<Timestamp> {
    let time = Time::strptime(TIME_FORMAT, printed).ok()?;
    if time.strftime(TIME_FORMAT).to_string() != printed {
        return None;
    }
    let today = end_of_minute(now.date().to_datetime(time), now.time_zone())?;
    if today > now.timestamp() {
        return Some(today);
    }
    end_of_minute(now.date().tomorrow().ok()?.to_datetime(time), now.time_zone())
}

fn dated_reset(month_day: &str, year_time: &str, zone: &TimeZone) -> Option<Timestamp> {
    let (date, suffix) =
        month_day.split_at_checked(month_day.len().checked_sub(DAY_SUFFIX_BYTES)?)?;
    let format = format!("{MONTH_DAY_FORMAT} {YEAR_TIME_FORMAT}");
    let printed = format!("{date} {year_time}");
    let at = DateTime::strptime(&format, &printed).ok()?;
    if at.strftime(&format).to_string() != printed || suffix != day_suffix(at.day()) {
        return None;
    }
    end_of_minute(at, zone)
}

fn end_of_minute(at: DateTime, zone: &TimeZone) -> Option<Timestamp> {
    at.to_zoned(zone.clone()).ok()?.timestamp().checked_add(PRINTED_PRECISION).ok()
}

fn day_suffix(day: i8) -> &'static str {
    match (day, day % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    }
}

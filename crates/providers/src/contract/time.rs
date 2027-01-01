use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime};
use serde_json::Value;
use shared_errors::{Error, Result};

use crate::wire::{MAX_TIMESTAMP_BYTES, present, rejected};

const DATE_LENGTH: usize = 10;
const MINIMUM_LENGTH: usize = 20;
const DATE_SEPARATOR: char = '-';
const TIME_SEPARATOR: char = ':';
const DATE_TIME_SEPARATOR: u8 = b'T';
const ZULU: u8 = b'Z';
const PLUS: u8 = b'+';
const MINUS: u8 = b'-';
const FRACTION_SEPARATOR: u8 = b'.';
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const MAX_MONTH: i64 = 12;
const LONG_MONTH_DAYS: i64 = 31;
const SHORT_MONTH_DAYS: i64 = 30;
const FEBRUARY_DAYS: i64 = 28;
const MAX_HOUR: i64 = 23;
const MAX_MINUTE: i64 = 59;
const MAX_SECOND: i64 = 60;
const OFFSET_COLON_LENGTH: usize = 5;
const OFFSET_COLON_POSITION: usize = 2;
const MAX_OFFSET_HOURS: i64 = 23;
const MIN_YEAR: i64 = 1_970;
const MAX_YEAR: i64 = 9_999;
const MAX_CLOCK_SECONDS: u64 = i64::MAX as u64;
const MAX_REPORTED_SECONDS: i64 = u32::MAX as i64;
const EPOCH_FIELD: &str = "epoch seconds";
const RAW_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";
const UNAVAILABLE_CLOCK: &str = "the system clock is before the unix epoch";
const LEAP_SECOND_DATES: [(i32, u32, u32); 27] = [
    (1972, 6, 30),
    (1972, 12, 31),
    (1973, 12, 31),
    (1974, 12, 31),
    (1975, 12, 31),
    (1976, 12, 31),
    (1977, 12, 31),
    (1978, 12, 31),
    (1979, 12, 31),
    (1981, 6, 30),
    (1982, 6, 30),
    (1983, 6, 30),
    (1985, 6, 30),
    (1987, 12, 31),
    (1989, 12, 31),
    (1990, 12, 31),
    (1992, 6, 30),
    (1993, 6, 30),
    (1994, 6, 30),
    (1995, 12, 31),
    (1997, 6, 30),
    (1998, 12, 31),
    (2005, 12, 31),
    (2008, 12, 31),
    (2012, 6, 30),
    (2015, 6, 30),
    (2016, 12, 31),
];

pub const MIN_EPOCH_SECONDS: i64 = 0;
pub const MAX_EPOCH_SECONDS: i64 = 253_402_300_799;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp {
    epoch_seconds: i64,
    raw: String,
}

impl Timestamp {
    pub fn parse(raw: &str, field: &str) -> Result<Self> {
        let bytes = raw.as_bytes();
        if raw.len() < MINIMUM_LENGTH || raw.len() > MAX_TIMESTAMP_BYTES || !raw.is_ascii() {
            return Err(rejected(field));
        }
        let (date, remainder) = raw.split_at(DATE_LENGTH);
        if bytes.get(DATE_LENGTH) != Some(&DATE_TIME_SEPARATOR) {
            return Err(rejected(field));
        }
        let midnight = calendar_date(date, field)?;
        let (clock, offset_seconds) = split_offset(&remainder[1..], field)?;
        let (hour, minute, second) = clock_time(clock, field)?;
        if second == MAX_SECOND && !valid_leap_second(midnight, hour, minute, offset_seconds) {
            return Err(rejected(field));
        }
        let epoch_seconds =
            midnight + hour * SECONDS_PER_HOUR + minute * SECONDS_PER_MINUTE + second
                - offset_seconds;
        if !(MIN_EPOCH_SECONDS..=MAX_EPOCH_SECONDS).contains(&epoch_seconds) {
            return Err(rejected(field));
        }
        Ok(Self { epoch_seconds, raw: raw.to_owned() })
    }

    pub fn from_field(value: &Value, field: &str) -> Result<Self> {
        let raw = present(value, field)?.as_str().ok_or_else(|| rejected(field))?;
        Self::parse(raw, field)
    }

    pub fn optional_from_field(value: &Value, field: &str) -> Result<Option<Self>> {
        match value.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(raw)) => Self::parse(raw, field).map(Some),
            Some(_) => Err(rejected(field)),
        }
    }

    pub fn from_epoch_seconds(epoch_seconds: i64) -> Result<Self> {
        if !(MIN_EPOCH_SECONDS..=MAX_EPOCH_SECONDS).contains(&epoch_seconds) {
            return Err(rejected(EPOCH_FIELD));
        }
        let moment =
            DateTime::from_timestamp(epoch_seconds, 0).ok_or_else(|| rejected(EPOCH_FIELD))?;
        let raw = moment.format(RAW_FORMAT).to_string();
        Ok(Self { epoch_seconds, raw })
    }

    pub fn plus_seconds(&self, seconds: u64) -> Result<Self> {
        let offset = i64::try_from(seconds).map_err(|_| rejected(EPOCH_FIELD))?;
        let shifted =
            self.epoch_seconds.checked_add(offset).ok_or_else(|| rejected(EPOCH_FIELD))?;
        Self::from_epoch_seconds(shifted)
    }

    pub fn epoch_seconds(&self) -> i64 {
        self.epoch_seconds
    }

    pub fn is_unchanged_since(&self, since: &Self) -> bool {
        self.epoch_seconds <= since.epoch_seconds
    }

    pub fn seconds_since_epoch(&self) -> u64 {
        self.epoch_seconds.max(MIN_EPOCH_SECONDS).unsigned_abs()
    }

    pub fn seconds_since(&self, earlier: &Self) -> i64 {
        self.epoch_seconds.saturating_sub(earlier.epoch_seconds)
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

fn calendar_date(date: &str, field: &str) -> Result<i64> {
    let mut parts = date.split(DATE_SEPARATOR);
    let year = numeric(parts.next(), 4, field)?;
    let month = numeric(parts.next(), 2, field)?;
    let day = numeric(parts.next(), 2, field)?;
    let in_range = (MIN_YEAR..=MAX_YEAR).contains(&year)
        && (1..=MAX_MONTH).contains(&month)
        && (1..=match month {
            2 => FEBRUARY_DAYS + i64::from(year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)),
            4 | 6 | 9 | 11 => SHORT_MONTH_DAYS,
            _ => LONG_MONTH_DAYS,
        })
            .contains(&day)
        && parts.next().is_none();
    if !in_range {
        return Err(rejected(field));
    }
    let parsed = date.parse::<NaiveDate>().map_err(|_| rejected(field))?;
    Ok(parsed.and_time(NaiveTime::MIN).and_utc().timestamp())
}

fn clock_time(clock: &str, field: &str) -> Result<(i64, i64, i64)> {
    let without_fraction =
        match clock.as_bytes().iter().position(|byte| *byte == FRACTION_SEPARATOR) {
            Some(position) => {
                let (head, tail) = clock.split_at(position);
                if tail.len() < 2 || !tail[1..].bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(rejected(field));
                }
                head
            }
            None => clock,
        };
    let mut parts = without_fraction.split(TIME_SEPARATOR);
    let hour = numeric(parts.next(), 2, field)?;
    let minute = numeric(parts.next(), 2, field)?;
    let second = numeric(parts.next(), 2, field)?;
    let in_range =
        hour <= MAX_HOUR && minute <= MAX_MINUTE && second <= MAX_SECOND && parts.next().is_none();
    if !in_range {
        return Err(rejected(field));
    }
    Ok((hour, minute, second))
}

fn split_offset<'a>(remainder: &'a str, field: &str) -> Result<(&'a str, i64)> {
    let bytes = remainder.as_bytes();
    let last = bytes.last().ok_or_else(|| rejected(field))?;
    if *last == ZULU {
        return Ok((&remainder[..remainder.len() - 1], 0));
    }
    let position = bytes
        .iter()
        .rposition(|byte| *byte == PLUS || *byte == MINUS)
        .ok_or_else(|| rejected(field))?;
    let (clock, offset) = remainder.split_at(position);
    let sign = if offset.as_bytes().first() == Some(&MINUS) { -1 } else { 1 };
    let digits = &offset[1..];
    if digits.len() != OFFSET_COLON_LENGTH
        || digits.as_bytes()[OFFSET_COLON_POSITION] != TIME_SEPARATOR as u8
        || !digits
            .bytes()
            .enumerate()
            .filter(|(index, _)| *index != OFFSET_COLON_POSITION)
            .all(|(_, byte)| byte.is_ascii_digit())
    {
        return Err(rejected(field));
    }
    let hour_digits = &digits[..2];
    let minute_digits = &digits[3..];
    let hours = numeric(Some(hour_digits), 2, field)?;
    let minutes = numeric(Some(minute_digits), 2, field)?;
    if hours > MAX_OFFSET_HOURS || minutes > MAX_MINUTE {
        return Err(rejected(field));
    }
    Ok((clock, sign * (hours * SECONDS_PER_HOUR + minutes * SECONDS_PER_MINUTE)))
}

fn valid_leap_second(midnight: i64, hour: i64, minute: i64, offset_seconds: i64) -> bool {
    let effective_utc =
        midnight + hour * SECONDS_PER_HOUR + minute * SECONDS_PER_MINUTE + MAX_SECOND
            - offset_seconds;
    if effective_utc.rem_euclid(SECONDS_PER_DAY) != 0 {
        return false;
    }
    DateTime::from_timestamp(effective_utc - SECONDS_PER_DAY, 0).is_some_and(|previous| {
        LEAP_SECOND_DATES.contains(&(previous.year(), previous.month(), previous.day()))
    })
}

fn numeric(part: Option<&str>, width: usize, field: &str) -> Result<i64> {
    let digits = part.ok_or_else(|| rejected(field))?;
    if digits.len() != width || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(rejected(field));
    }
    digits.parse::<i64>().map_err(|_| rejected(field))
}

pub fn seconds_as_i64(value: u64) -> i64 {
    value.min(MAX_CLOCK_SECONDS) as i64
}

pub fn seconds_as_u32(value: i64) -> u32 {
    value.clamp(0, MAX_REPORTED_SECONDS) as u32
}

pub trait Clock: Send + Sync {
    fn unix_seconds(&self) -> Result<i64>;

    fn now(&self) -> Result<Timestamp> {
        Timestamp::from_epoch_seconds(self.unix_seconds()?)
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn unix_seconds(&self) -> Result<i64> {
        let elapsed = std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .map_err(|_| Error::Ipc { detail: UNAVAILABLE_CLOCK.to_owned() })?;
        Ok(seconds_as_i64(elapsed.as_secs()))
    }
}

pub type SleepFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

pub trait Sleeper: Send + Sync {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_>;
}

pub struct TokioSleeper;

impl Sleeper for TokioSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        Box::pin(tokio::time::sleep(duration))
    }
}

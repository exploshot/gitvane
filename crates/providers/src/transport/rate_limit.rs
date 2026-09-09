use std::sync::{Mutex, MutexGuard};

use reqwest::{header::HeaderMap, StatusCode};
use shared_errors::{Error, Result};

use crate::{
    contract::{identity::AccountScope, time::Timestamp},
    transport::bounded::BoundedFifoMap,
};

pub const MAX_RETRY_AFTER_SECONDS: u64 = 300;
pub const DEFAULT_RATE_LIMIT_COOLOFF_SECONDS: u64 = 60;
pub const MAX_RATE_LIMIT_RESET_HORIZON_SECONDS: u64 = 3_600;
pub const MAX_TRACKED_RATE_LIMIT_ACCOUNTS: usize = 64;
pub const MAX_RATE_LIMIT_HEADER_DIGITS: usize = 18;

const RETRY_AFTER_HEADER: &str = "retry-after";
const RESET_HEADERS: [&str; 2] = ["x-ratelimit-reset", "ratelimit-reset"];
const LIMIT_HEADERS: [&str; 2] = ["x-ratelimit-limit", "ratelimit-limit"];
const REMAINING_HEADERS: [&str; 2] = ["x-ratelimit-remaining", "ratelimit-remaining"];
const NEGATIVE_SIGN: u8 = b'-';
const ASCII_ZERO: u8 = b'0';
const DECIMAL_RADIX: u64 = 10;
const EXHAUSTED_BUDGET: u64 = 0;
const POISONED_LEDGER: &str = "provider rate limit ledger is unavailable";
const OVERSIZED_LEDGER: &str = "provider rate limit ledger exceeds its tracked account ceiling";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryRejection {
    Empty,
    Negative,
    NotNumeric,
}

impl RetryRejection {
    pub fn detail(self) -> &'static str {
        match self {
            Self::Empty => "the provider sent an empty Retry-After header",
            Self::Negative => "the provider sent a negative Retry-After header",
            Self::NotNumeric => "the provider sent a non-numeric Retry-After header",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryAdvice {
    Absent,
    Rejected { reason: RetryRejection },
    Wait { seconds: u64, clamped: bool },
}

impl RetryAdvice {
    pub fn seconds(self) -> Option<u64> {
        match self {
            Self::Wait { seconds, .. } => Some(seconds.min(MAX_RETRY_AFTER_SECONDS)),
            Self::Absent | Self::Rejected { .. } => None,
        }
    }

    pub fn rejection(self) -> Option<RetryRejection> {
        match self {
            Self::Rejected { reason } => Some(reason),
            Self::Absent | Self::Wait { .. } => None,
        }
    }
}

pub fn retry_advice(headers: &HeaderMap) -> RetryAdvice {
    let Some(value) = headers.get(RETRY_AFTER_HEADER) else {
        return RetryAdvice::Absent;
    };
    let raw = value.as_bytes().trim_ascii();
    if raw.is_empty() {
        return RetryAdvice::Rejected { reason: RetryRejection::Empty };
    }
    if raw.first() == Some(&NEGATIVE_SIGN) {
        return RetryAdvice::Rejected { reason: RetryRejection::Negative };
    }
    if !raw.iter().all(u8::is_ascii_digit) {
        return RetryAdvice::Rejected { reason: RetryRejection::NotNumeric };
    }
    if raw.len() > MAX_RATE_LIMIT_HEADER_DIGITS {
        return RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true };
    }
    let seconds = decimal(raw);
    if seconds > MAX_RETRY_AFTER_SECONDS {
        return RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true };
    }
    RetryAdvice::Wait { seconds, clamped: false }
}

fn decimal(digits: &[u8]) -> u64 {
    digits.iter().fold(0, |total, byte| {
        total
            .saturating_mul(DECIMAL_RADIX)
            .saturating_add(u64::from(byte.saturating_sub(ASCII_ZERO)))
    })
}

fn header_number(headers: &HeaderMap, names: &[&str]) -> Option<u64> {
    for name in names {
        let Some(value) = headers.get(*name) else {
            continue;
        };
        let raw = value.as_bytes().trim_ascii();
        let numeric = !raw.is_empty()
            && raw.len() <= MAX_RATE_LIMIT_HEADER_DIGITS
            && raw.iter().all(u8::is_ascii_digit);
        if numeric {
            return Some(decimal(raw));
        }
    }
    None
}

fn reset_wait(headers: &HeaderMap, now: &Timestamp) -> u64 {
    let Some(reset) = header_number(headers, &RESET_HEADERS) else {
        return DEFAULT_RATE_LIMIT_COOLOFF_SECONDS;
    };
    let wait = reset.saturating_sub(now.seconds_since_epoch());
    if wait == 0 || wait > MAX_RATE_LIMIT_RESET_HORIZON_SECONDS {
        return DEFAULT_RATE_LIMIT_COOLOFF_SECONDS;
    }
    wait.min(MAX_RETRY_AFTER_SECONDS)
}

pub fn cool_off_seconds(headers: &HeaderMap, now: &Timestamp) -> u64 {
    match retry_advice(headers).seconds() {
        Some(seconds) => seconds.min(MAX_RETRY_AFTER_SECONDS),
        None => reset_wait(headers, now),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitState {
    limit: Option<u64>,
    remaining: Option<u64>,
    limited_until: Option<Timestamp>,
}

impl RateLimitState {
    pub fn limit(&self) -> Option<u64> {
        self.limit
    }

    pub fn remaining(&self) -> Option<u64> {
        self.remaining
    }

    pub fn limited_until(&self) -> Option<&Timestamp> {
        self.limited_until.as_ref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateLimitVerdict {
    Available { remaining: Option<u64> },
    Limited { until: Timestamp, retry_in_seconds: u64 },
}

impl RateLimitVerdict {
    pub fn is_limited(&self) -> bool {
        matches!(self, Self::Limited { .. })
    }

    pub fn retry_in_seconds(&self) -> u64 {
        match self {
            Self::Limited { retry_in_seconds, .. } => *retry_in_seconds,
            Self::Available { .. } => 0,
        }
    }
}

pub struct RateLimitLedger {
    accounts: Mutex<BoundedFifoMap<RateLimitState>>,
}

impl RateLimitLedger {
    pub fn new() -> Result<Self> {
        Self::with_capacity(MAX_TRACKED_RATE_LIMIT_ACCOUNTS)
    }

    pub fn with_capacity(capacity: usize) -> Result<Self> {
        if capacity > MAX_TRACKED_RATE_LIMIT_ACCOUNTS {
            return Err(Error::Validation { reason: OVERSIZED_LEDGER.to_owned() });
        }
        Ok(Self { accounts: Mutex::new(BoundedFifoMap::new(capacity)?) })
    }

    fn locked(&self) -> Result<MutexGuard<'_, BoundedFifoMap<RateLimitState>>> {
        self.accounts.lock().map_err(|_| Error::Validation { reason: POISONED_LEDGER.to_owned() })
    }

    pub fn observe(
        &self,
        scope: &AccountScope,
        status: StatusCode,
        headers: &HeaderMap,
        now: &Timestamp,
    ) -> Result<RateLimitVerdict> {
        let limit = header_number(headers, &LIMIT_HEADERS);
        let remaining = header_number(headers, &REMAINING_HEADERS);
        let exhausted = remaining == Some(EXHAUSTED_BUDGET);
        let limited = status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN && exhausted);
        let mut accounts = self.locked()?;
        let in_force = accounts
            .get(&scope.id())
            .and_then(|state| state.limited_until.clone())
            .filter(|until| until.epoch_seconds() > now.epoch_seconds());
        let limited_until = match (limited, in_force) {
            (false, retained) => retained,
            (true, None) => Some(now.plus_seconds(cool_off_seconds(headers, now))?),
            (true, Some(retained)) => {
                let advised = now.plus_seconds(cool_off_seconds(headers, now))?;
                Some(if retained.epoch_seconds() >= advised.epoch_seconds() {
                    retained
                } else {
                    advised
                })
            }
        };
        let state = RateLimitState { limit, remaining, limited_until: limited_until.clone() };
        accounts.insert(&scope.id(), state);
        drop(accounts);
        Ok(verdict_for(limited_until, remaining, now))
    }

    pub fn verdict(&self, scope: &AccountScope, now: &Timestamp) -> Result<RateLimitVerdict> {
        let accounts = self.locked()?;
        let Some(state) = accounts.get(&scope.id()) else {
            return Ok(RateLimitVerdict::Available { remaining: None });
        };
        let in_force =
            state.limited_until.clone().filter(|until| until.epoch_seconds() > now.epoch_seconds());
        Ok(verdict_for(in_force, state.remaining, now))
    }

    pub fn state(&self, scope: &AccountScope) -> Result<Option<RateLimitState>> {
        Ok(self.locked()?.get(&scope.id()).cloned())
    }

    pub fn tracked(&self) -> Result<usize> {
        Ok(self.locked()?.len())
    }
}

fn verdict_for(
    limited_until: Option<Timestamp>,
    remaining: Option<u64>,
    now: &Timestamp,
) -> RateLimitVerdict {
    match limited_until {
        Some(until) => {
            let retry_in_seconds =
                until.seconds_since_epoch().saturating_sub(now.seconds_since_epoch());
            RateLimitVerdict::Limited { until, retry_in_seconds }
        }
        None => RateLimitVerdict::Available { remaining },
    }
}

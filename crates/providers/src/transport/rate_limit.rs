use std::sync::{Mutex, MutexGuard};

use reqwest::{header::HeaderMap, StatusCode};
use shared_errors::{Error, Result};

use crate::{
    contract::{identity::AccountScope, time::Timestamp},
    transport::{
        bounded::BoundedFifoMap,
        headers::{
            decimal, first_numeric_header, MAX_HEADER_DIGITS as MAX_RATE_LIMIT_HEADER_DIGITS,
            RATE_LIMIT_LIMIT_HEADERS, RATE_LIMIT_REMAINING_HEADERS, RATE_LIMIT_RESET_HEADERS,
            RETRY_AFTER_HEADER,
        },
    },
};

pub const MAX_RETRY_AFTER_SECONDS: u64 = 300;
pub const DEFAULT_RATE_LIMIT_COOLOFF_SECONDS: u64 = 60;
pub const MAX_RATE_LIMIT_RESET_HORIZON_SECONDS: u64 = 3_600;
pub const MAX_TRACKED_RATE_LIMIT_ACCOUNTS: usize = 64;

const NEGATIVE_SIGN: u8 = b'-';
const EXHAUSTED_BUDGET: u64 = 0;
const POISONED_LEDGER: &str = "provider rate limit ledger is unavailable";
const OVERSIZED_LEDGER: &str = "provider rate limit ledger exceeds its tracked account ceiling";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryRejection {
    Empty,
    Negative,
    NotNumeric,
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

fn reset_wait(headers: &HeaderMap, now: &Timestamp) -> Result<u64> {
    let Some(reset) = first_numeric_header(headers, &RATE_LIMIT_RESET_HEADERS)? else {
        return Ok(DEFAULT_RATE_LIMIT_COOLOFF_SECONDS);
    };
    let wait = reset.saturating_sub(now.seconds_since_epoch());
    if wait == 0 || wait > MAX_RATE_LIMIT_RESET_HORIZON_SECONDS {
        return Ok(DEFAULT_RATE_LIMIT_COOLOFF_SECONDS);
    }
    Ok(wait.max(DEFAULT_RATE_LIMIT_COOLOFF_SECONDS).min(MAX_RETRY_AFTER_SECONDS))
}

pub fn cool_off_seconds(headers: &HeaderMap, now: &Timestamp) -> Result<u64> {
    match retry_advice(headers).seconds() {
        Some(seconds) => {
            Ok(seconds.max(DEFAULT_RATE_LIMIT_COOLOFF_SECONDS).min(MAX_RETRY_AFTER_SECONDS))
        }
        None => reset_wait(headers, now),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitHeaderFault {
    Limit,
    Remaining,
}

fn numeric_or_fault(
    headers: &HeaderMap,
    names: &[&str],
    fault: RateLimitHeaderFault,
    faults: &mut Vec<RateLimitHeaderFault>,
) -> Option<u64> {
    match first_numeric_header(headers, names) {
        Ok(value) => value,
        Err(_) => {
            faults.push(fault);
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitState {
    limit: Option<u64>,
    remaining: Option<u64>,
    limited_until: Option<Timestamp>,
    header_faults: Vec<RateLimitHeaderFault>,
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

    pub fn header_faults(&self) -> &[RateLimitHeaderFault] {
        &self.header_faults
    }

    fn is_expired(&self, now: &Timestamp) -> bool {
        match &self.limited_until {
            Some(until) => until.epoch_seconds() <= now.epoch_seconds(),
            None => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateLimitVerdict {
    Available { remaining: Option<u64> },
    Limited { until: Timestamp, retry_in_seconds: u64, clamped: bool },
}

impl RateLimitVerdict {
    pub fn clamped(&self) -> bool {
        match self {
            Self::Limited { clamped, .. } => *clamped,
            Self::Available { .. } => false,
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
        let mut header_faults = Vec::new();
        let limit = numeric_or_fault(
            headers,
            &RATE_LIMIT_LIMIT_HEADERS,
            RateLimitHeaderFault::Limit,
            &mut header_faults,
        );
        let remaining = numeric_or_fault(
            headers,
            &RATE_LIMIT_REMAINING_HEADERS,
            RateLimitHeaderFault::Remaining,
            &mut header_faults,
        );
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
            (true, None) => Some(now.plus_seconds(cool_off_seconds(headers, now)?)?),
            (true, Some(retained)) => {
                let advised = now.plus_seconds(cool_off_seconds(headers, now)?)?;
                Some(if retained.epoch_seconds() >= advised.epoch_seconds() {
                    retained
                } else {
                    advised
                })
            }
        };
        let state = RateLimitState {
            limit,
            remaining,
            limited_until: limited_until.clone(),
            header_faults,
        };
        accounts.insert_evicting_expired(&scope.id(), state, |existing| existing.is_expired(now));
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
            let raw_seconds = until.seconds_since_epoch().saturating_sub(now.seconds_since_epoch());
            let retry_in_seconds = raw_seconds.min(MAX_RETRY_AFTER_SECONDS);
            let clamped = raw_seconds > MAX_RETRY_AFTER_SECONDS;
            RateLimitVerdict::Limited { until, retry_in_seconds, clamped }
        }
        None => RateLimitVerdict::Available { remaining },
    }
}

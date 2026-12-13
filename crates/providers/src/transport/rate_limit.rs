use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use reqwest::{StatusCode, header::HeaderMap};
use shared_errors::{Error, RateLimitKind, Result};

use crate::{
    contract::{identity::AccountScope, time::Timestamp},
    transport::{
        bounded::BoundedFifoMap,
        diagnostics::{CredentialSource, is_secondary_rate_limit},
        headers::{
            HeaderReading, MAX_HEADER_DIGITS as MAX_RATE_LIMIT_HEADER_DIGITS,
            RATE_LIMIT_LIMIT_HEADERS, RATE_LIMIT_REMAINING_HEADERS, RATE_LIMIT_RESET_HEADERS,
            RATE_LIMIT_RESOURCE_HEADER, RETRY_AFTER_HEADER, decimal, read_first_numeric_header,
            retry_after_date_seconds,
        },
    },
    wire::invalid,
};

pub const MAX_RETRY_AFTER_SECONDS: u64 = 300;
pub const MIN_RATE_LIMIT_COOLOFF_SECONDS: u64 = 60;
pub const MAX_RATE_LIMIT_RESET_HORIZON_SECONDS: u64 = 3_600;
pub const MAX_TRACKED_RATE_LIMIT_ACCOUNTS: usize = 64;
pub const BACKGROUND_RESERVE_FLOOR_DIVISOR: u64 = 10;
pub const GITHUB_CORE_RESOURCE: &str = "core";
pub const GITHUB_GRAPHQL_RESOURCE: &str = "graphql";
pub const GITHUB_SEARCH_RESOURCE: &str = "search";
pub const GITHUB_CODE_SEARCH_RESOURCE: &str = "code_search";
const BUDGETED_RESOURCES: [&str; 4] = [
    GITHUB_CORE_RESOURCE,
    GITHUB_GRAPHQL_RESOURCE,
    GITHUB_SEARCH_RESOURCE,
    GITHUB_CODE_SEARCH_RESOURCE,
];

const _: () = assert!(MIN_RATE_LIMIT_COOLOFF_SECONDS <= MAX_RETRY_AFTER_SECONDS);

const NEGATIVE_SIGN: u8 = b'-';
const EXHAUSTED_BUDGET: u64 = 0;
const UNREPRESENTABLE_RESET: &str = "provider rate limit reset is outside the supported range";
const POISONED_LEDGER: &str = "provider rate limit ledger is unavailable";
const OVERSIZED_LEDGER: &str = "provider rate limit ledger exceeds its tracked account ceiling";
const FULL_LEDGER: &str = "provider rate limit ledger is full of active cooldowns";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryAdvice {
    Absent,
    Rejected,
    Wait { seconds: u64, clamped: bool },
}

impl RetryAdvice {
    pub fn seconds(self) -> Option<u64> {
        match self {
            Self::Wait { seconds, .. } => Some(seconds.min(MAX_RETRY_AFTER_SECONDS)),
            Self::Absent | Self::Rejected => None,
        }
    }
}

pub fn retry_advice(headers: &HeaderMap, now: &Timestamp) -> Result<RetryAdvice> {
    let Some(value) = headers.get(RETRY_AFTER_HEADER) else {
        return Ok(RetryAdvice::Absent);
    };
    let raw = value.as_bytes().trim_ascii();
    if raw.is_empty() || raw.first() == Some(&NEGATIVE_SIGN) {
        return Ok(RetryAdvice::Rejected);
    }
    let seconds = if raw.iter().all(u8::is_ascii_digit) {
        if raw.len() > MAX_RATE_LIMIT_HEADER_DIGITS {
            return Ok(RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true });
        }
        decimal(raw)
    } else {
        retry_after_date_seconds(raw, now)?
    };
    if seconds > MAX_RETRY_AFTER_SECONDS {
        return Ok(RetryAdvice::Wait { seconds: MAX_RETRY_AFTER_SECONDS, clamped: true });
    }
    Ok(RetryAdvice::Wait { seconds, clamped: false })
}

pub fn reset_at(headers: &HeaderMap, now: &Timestamp) -> Result<Option<i64>> {
    if let Some(seconds) = retry_advice(headers, now)?.seconds() {
        return Ok(Some(now.plus_seconds(seconds)?.epoch_seconds()));
    }
    reset_header_at(headers, now)
}

fn reset_header_at(headers: &HeaderMap, now: &Timestamp) -> Result<Option<i64>> {
    let HeaderReading::Value(reset) = read_first_numeric_header(headers, &RATE_LIMIT_RESET_HEADERS)
    else {
        return Ok(None);
    };
    bounded_reset(reset, now).map(Some)
}

pub fn bounded_reset(reset: u64, now: &Timestamp) -> Result<i64> {
    let earliest = now.seconds_since_epoch();
    let latest = now.plus_seconds(MAX_RATE_LIMIT_RESET_HORIZON_SECONDS)?.seconds_since_epoch();
    let bounded = reset.max(earliest).min(latest);
    i64::try_from(bounded).map_err(|_| invalid(UNREPRESENTABLE_RESET))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitHeaderFault {
    Limit,
    Remaining,
    Reset,
}

impl RateLimitHeaderFault {
    pub fn label(self) -> &'static str {
        match self {
            Self::Limit => "limit header malformed",
            Self::Remaining => "remaining header malformed",
            Self::Reset => "reset header malformed",
        }
    }
}

fn numeric_or_fault(
    headers: &HeaderMap,
    names: &[&str],
    fault: RateLimitHeaderFault,
    faults: &mut Vec<RateLimitHeaderFault>,
) -> Option<u64> {
    match read_first_numeric_header(headers, names) {
        HeaderReading::Value(value) => Some(value),
        HeaderReading::Absent => None,
        HeaderReading::Malformed => {
            faults.push(fault);
            None
        }
    }
}

fn reset_wait(headers: &HeaderMap, now: &Timestamp, faults: &mut Vec<RateLimitHeaderFault>) -> u64 {
    let Some(reset) =
        numeric_or_fault(headers, &RATE_LIMIT_RESET_HEADERS, RateLimitHeaderFault::Reset, faults)
    else {
        return MIN_RATE_LIMIT_COOLOFF_SECONDS;
    };
    let wait = reset.saturating_sub(now.seconds_since_epoch());
    if wait == 0 || wait > MAX_RATE_LIMIT_RESET_HORIZON_SECONDS {
        return MIN_RATE_LIMIT_COOLOFF_SECONDS;
    }
    wait.clamp(MIN_RATE_LIMIT_COOLOFF_SECONDS, MAX_RETRY_AFTER_SECONDS)
}

pub fn cool_off_seconds(
    headers: &HeaderMap,
    now: &Timestamp,
    faults: &mut Vec<RateLimitHeaderFault>,
) -> Result<u64> {
    Ok(match retry_advice(headers, now)?.seconds() {
        Some(seconds) => seconds.clamp(MIN_RATE_LIMIT_COOLOFF_SECONDS, MAX_RETRY_AFTER_SECONDS),
        None => reset_wait(headers, now, faults),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RateLimitState {
    remaining: Option<u64>,
    limited_until: Option<Timestamp>,
    limited_kind: RateLimitKind,
    reserve_until: Option<i64>,
    header_faults: Vec<RateLimitHeaderFault>,
}

struct RateLimitObservation {
    remaining: Option<u64>,
    reserve_until: Option<i64>,
    limited: bool,
    kind: RateLimitKind,
    cool_off: u64,
    header_faults: Vec<RateLimitHeaderFault>,
}

impl RateLimitState {
    fn is_expired(&self, now: &Timestamp) -> bool {
        match &self.limited_until {
            Some(until) => until.epoch_seconds() <= now.epoch_seconds(),
            None => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateLimitStatus {
    Available { remaining: Option<u64> },
    Limited { until: Timestamp, retry_in_seconds: u64, clamped: bool, kind: RateLimitKind },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitVerdict {
    pub status: RateLimitStatus,
    pub header_faults: Vec<RateLimitHeaderFault>,
}

pub struct RateLimitLedger {
    accounts: Mutex<BoundedFifoMap<RateLimitState>>,
}

enum ResourceHeader {
    Budgeted(&'static str),
    Unbudgeted,
}

fn resource_header(headers: &HeaderMap) -> ResourceHeader {
    let mut values = headers.get_all(RATE_LIMIT_RESOURCE_HEADER).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return ResourceHeader::Unbudgeted;
    };
    match BUDGETED_RESOURCES.into_iter().find(|known| known.as_bytes() == value.as_bytes()) {
        Some(known) => ResourceHeader::Budgeted(known),
        None => ResourceHeader::Unbudgeted,
    }
}

pub(crate) fn budgeted_resource<'a>(headers: &HeaderMap, expected: &'a str) -> &'a str {
    match resource_header(headers) {
        ResourceHeader::Budgeted(resource) => resource,
        ResourceHeader::Unbudgeted => expected,
    }
}

static PROCESS_LEDGER: OnceLock<Arc<RateLimitLedger>> = OnceLock::new();

pub(crate) fn ledger_for(source: CredentialSource) -> Result<Arc<RateLimitLedger>> {
    match source {
        CredentialSource::Stored => {
            if let Some(shared) = PROCESS_LEDGER.get() {
                return Ok(Arc::clone(shared));
            }
            let created = Arc::new(RateLimitLedger::new()?);
            Ok(Arc::clone(PROCESS_LEDGER.get_or_init(|| created)))
        }
        CredentialSource::Supplied => Ok(Arc::new(RateLimitLedger::new()?)),
    }
}

pub fn process_ledger() -> Result<Arc<RateLimitLedger>> {
    ledger_for(CredentialSource::Stored)
}

fn ledger_key(scope: &AccountScope, resource: &str) -> String {
    format!("{}|{resource}", scope.id())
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
        self.observe_for(scope, GITHUB_CORE_RESOURCE, status, headers, now)
    }

    pub fn observe_for(
        &self,
        scope: &AccountScope,
        expected_resource: &str,
        status: StatusCode,
        headers: &HeaderMap,
        now: &Timestamp,
    ) -> Result<RateLimitVerdict> {
        let resource = budgeted_resource(headers, expected_resource);
        self.observe_key(&ledger_key(scope, resource), status, headers, now)
    }

    pub fn observe_key(
        &self,
        key: &str,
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
        let secondary = is_secondary_rate_limit(status, headers);
        let kind = if secondary { RateLimitKind::Secondary } else { RateLimitKind::Primary };
        let limited = secondary
            || status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN && exhausted);
        let cool_off = if limited {
            cool_off_seconds(headers, now, &mut header_faults)?
        } else {
            reset_wait(headers, now, &mut header_faults)
        };
        let reserve_needed = remaining
            .zip(limit)
            .is_some_and(|(left, limit)| left < limit / BACKGROUND_RESERVE_FLOOR_DIVISOR);
        let reserve_until = match (reserve_needed, limited) {
            (false, _) => None,
            (true, true) => reset_at(headers, now)?,
            (true, false) => reset_header_at(headers, now)?,
        };
        self.record(
            key,
            RateLimitObservation {
                remaining,
                reserve_until,
                limited,
                kind,
                cool_off,
                header_faults,
            },
            now,
        )
    }

    // see NGG-336: a body-only GitHub secondary limit gets the minimum cool-off.
    pub fn observe_secondary_limit_for(
        &self,
        scope: &AccountScope,
        expected_resource: &str,
        headers: &HeaderMap,
        now: &Timestamp,
    ) -> Result<RateLimitVerdict> {
        let resource = budgeted_resource(headers, expected_resource);
        let mut header_faults = Vec::new();
        let remaining = numeric_or_fault(
            headers,
            &RATE_LIMIT_REMAINING_HEADERS,
            RateLimitHeaderFault::Remaining,
            &mut header_faults,
        );
        let cool_off = match retry_advice(headers, now)?.seconds() {
            Some(seconds) => seconds.clamp(MIN_RATE_LIMIT_COOLOFF_SECONDS, MAX_RETRY_AFTER_SECONDS),
            None => MIN_RATE_LIMIT_COOLOFF_SECONDS,
        };
        self.record(
            &ledger_key(scope, resource),
            RateLimitObservation {
                remaining,
                reserve_until: None,
                limited: true,
                kind: RateLimitKind::Secondary,
                cool_off,
                header_faults,
            },
            now,
        )
    }

    fn record(
        &self,
        key: &str,
        observation: RateLimitObservation,
        now: &Timestamp,
    ) -> Result<RateLimitVerdict> {
        let RateLimitObservation {
            remaining,
            reserve_until,
            limited,
            kind,
            cool_off,
            header_faults,
        } = observation;
        let mut accounts = self.locked()?;
        let retained_state = accounts.get(key);
        let retained_kind = retained_state.map_or(kind, |state| state.limited_kind);
        let in_force = retained_state
            .and_then(|state| state.limited_until.clone())
            .filter(|until| until.epoch_seconds() > now.epoch_seconds());
        let (limited_until, limited_kind) = match (limited, in_force) {
            (false, retained) => (retained, retained_kind),
            (true, None) => (Some(now.plus_seconds(cool_off)?), kind),
            (true, Some(retained)) => {
                let advised = now.plus_seconds(cool_off)?;
                if retained.epoch_seconds() >= advised.epoch_seconds() {
                    (Some(retained), retained_kind)
                } else {
                    (Some(advised), kind)
                }
            }
        };
        let state = RateLimitState {
            remaining,
            limited_until: limited_until.clone(),
            limited_kind,
            reserve_until,
            header_faults: header_faults.clone(),
        };
        if !accounts.insert_evicting_expired(key, state, |existing| existing.is_expired(now)) {
            return Err(Error::Validation { reason: FULL_LEDGER.to_owned() });
        }
        drop(accounts);
        Ok(RateLimitVerdict {
            status: status_for(limited_until, remaining, limited_kind, now),
            header_faults,
        })
    }

    pub fn verdict(&self, scope: &AccountScope, now: &Timestamp) -> Result<RateLimitVerdict> {
        self.verdict_for(scope, GITHUB_CORE_RESOURCE, now)
    }

    pub fn verdict_for(
        &self,
        scope: &AccountScope,
        resource: &str,
        now: &Timestamp,
    ) -> Result<RateLimitVerdict> {
        self.verdict_key(&ledger_key(scope, resource), now)
    }

    pub fn reserve_reset_for(
        &self,
        scope: &AccountScope,
        resource: &str,
        now: &Timestamp,
    ) -> Result<Option<i64>> {
        let accounts = self.locked()?;
        Ok(accounts
            .get(&ledger_key(scope, resource))
            .and_then(|state| state.reserve_until)
            .filter(|reset| *reset > now.epoch_seconds()))
    }

    pub fn longest_retry_in_seconds(&self, now: &Timestamp) -> Result<Option<u64>> {
        let accounts = self.locked()?;
        Ok(accounts
            .values()
            .filter_map(|state| state.limited_until.as_ref())
            .map(|until| until.seconds_since_epoch().saturating_sub(now.seconds_since_epoch()))
            .filter(|seconds| *seconds > 0)
            .map(|seconds| seconds.min(MAX_RETRY_AFTER_SECONDS))
            .max())
    }

    pub fn verdict_key(&self, key: &str, now: &Timestamp) -> Result<RateLimitVerdict> {
        let accounts = self.locked()?;
        let Some(state) = accounts.get(key) else {
            return Ok(RateLimitVerdict {
                status: RateLimitStatus::Available { remaining: None },
                header_faults: Vec::new(),
            });
        };
        let in_force =
            state.limited_until.clone().filter(|until| until.epoch_seconds() > now.epoch_seconds());
        Ok(RateLimitVerdict {
            status: status_for(in_force, state.remaining, state.limited_kind, now),
            header_faults: state.header_faults.clone(),
        })
    }
}

fn status_for(
    limited_until: Option<Timestamp>,
    remaining: Option<u64>,
    kind: RateLimitKind,
    now: &Timestamp,
) -> RateLimitStatus {
    match limited_until {
        Some(until) => {
            let raw_seconds = until.seconds_since_epoch().saturating_sub(now.seconds_since_epoch());
            let retry_in_seconds = raw_seconds.min(MAX_RETRY_AFTER_SECONDS);
            let clamped = raw_seconds > MAX_RETRY_AFTER_SECONDS;
            RateLimitStatus::Limited { until, retry_in_seconds, clamped, kind }
        }
        None => RateLimitStatus::Available { remaining },
    }
}

use std::sync::Arc;

use shared_errors::{Error, Result};

use crate::{
    contract::time::{Clock, Timestamp},
    transport::{rate_limit::RateLimitLedger, validators::ValidatorCache},
};

pub const DEFAULT_STALE_AFTER_SECONDS: i64 = 300;
pub const MAX_STALE_AFTER_SECONDS: i64 = 86_400;

const UNSUPPORTED_TTL: &str = "provider freshness horizon is outside its supported bounds";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaleAfter(i64);

impl StaleAfter {
    pub fn new(seconds: i64) -> Result<Self> {
        if !(1..=MAX_STALE_AFTER_SECONDS).contains(&seconds) {
            return Err(Error::Validation { reason: UNSUPPORTED_TTL.to_owned() });
        }
        Ok(Self(seconds))
    }

    pub fn seconds(self) -> i64 {
        self.0
    }
}

impl Default for StaleAfter {
    fn default() -> Self {
        Self(DEFAULT_STALE_AFTER_SECONDS)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshnessState {
    Fresh,
    Revalidated,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
    fetched_at: Timestamp,
    checked_at: Timestamp,
    revalidated: bool,
}

impl Freshness {
    pub fn fetched(at: Timestamp) -> Self {
        Self { fetched_at: at.clone(), checked_at: at, revalidated: false }
    }

    pub fn revalidated(&self, at: Timestamp) -> Self {
        Self { fetched_at: self.fetched_at.clone(), checked_at: at, revalidated: true }
    }

    pub fn fetched_at(&self) -> &Timestamp {
        &self.fetched_at
    }

    pub fn checked_at(&self) -> &Timestamp {
        &self.checked_at
    }

    pub fn age_seconds(&self, now: &Timestamp) -> i64 {
        now.seconds_since(&self.checked_at)
    }

    pub fn state_at(&self, now: &Timestamp, horizon: StaleAfter) -> FreshnessState {
        let age = self.age_seconds(now);
        if age < 0 || age > horizon.seconds() {
            return FreshnessState::Stale;
        }
        if self.revalidated {
            return FreshnessState::Revalidated;
        }
        FreshnessState::Fresh
    }

    pub fn is_stale_at(&self, now: &Timestamp, horizon: StaleAfter) -> bool {
        self.state_at(now, horizon) == FreshnessState::Stale
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchOutcome<T> {
    Fetched { value: T, fetched_at: Timestamp },
    Unchanged { checked_at: Timestamp },
    RateLimited { until: Timestamp, retry_in_seconds: u64 },
}

impl<T> FetchOutcome<T> {
    pub fn fetched(&self) -> Option<&T> {
        match self {
            Self::Fetched { value, .. } => Some(value),
            Self::Unchanged { .. } | Self::RateLimited { .. } => None,
        }
    }

    pub fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged { .. })
    }

    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedResponse<T> {
    value: T,
    freshness: Freshness,
}

impl<T> CachedResponse<T> {
    pub fn new(value: T, fetched_at: Timestamp) -> Self {
        Self { value, freshness: Freshness::fetched(fetched_at) }
    }

    pub fn adopt(outcome: FetchOutcome<T>) -> Option<Self> {
        match outcome {
            FetchOutcome::Fetched { value, fetched_at } => Some(Self::new(value, fetched_at)),
            FetchOutcome::Unchanged { .. } | FetchOutcome::RateLimited { .. } => None,
        }
    }

    pub fn freshness(&self) -> &Freshness {
        &self.freshness
    }

    pub fn state_at(&self, now: &Timestamp, horizon: StaleAfter) -> FreshnessState {
        self.freshness.state_at(now, horizon)
    }

    pub fn stale_value(&self) -> &T {
        &self.value
    }

    pub fn fresh_value(&self, now: &Timestamp, horizon: StaleAfter) -> Option<&T> {
        match self.freshness.state_at(now, horizon) {
            FreshnessState::Fresh | FreshnessState::Revalidated => Some(&self.value),
            FreshnessState::Stale => None,
        }
    }

    pub fn apply(self, outcome: FetchOutcome<T>) -> Self {
        match outcome {
            FetchOutcome::Fetched { value, fetched_at } => Self::new(value, fetched_at),
            FetchOutcome::Unchanged { checked_at } => {
                Self { freshness: self.freshness.revalidated(checked_at), value: self.value }
            }
            FetchOutcome::RateLimited { .. } => self,
        }
    }
}

pub struct FreshnessContext {
    validators: Arc<ValidatorCache>,
    rate_limits: Arc<RateLimitLedger>,
    clock: Arc<dyn Clock>,
    horizon: StaleAfter,
}

impl FreshnessContext {
    pub fn new(clock: Arc<dyn Clock>) -> Result<Self> {
        Ok(Self {
            validators: Arc::new(ValidatorCache::new()?),
            rate_limits: Arc::new(RateLimitLedger::new()?),
            clock,
            horizon: StaleAfter::default(),
        })
    }

    pub fn shared(
        validators: Arc<ValidatorCache>,
        rate_limits: Arc<RateLimitLedger>,
        clock: Arc<dyn Clock>,
        horizon: StaleAfter,
    ) -> Self {
        Self { validators, rate_limits, clock, horizon }
    }

    pub fn validators(&self) -> &ValidatorCache {
        &self.validators
    }

    pub fn rate_limits(&self) -> &RateLimitLedger {
        &self.rate_limits
    }

    pub fn horizon(&self) -> StaleAfter {
        self.horizon
    }

    pub fn now(&self) -> Result<Timestamp> {
        self.clock.now()
    }
}

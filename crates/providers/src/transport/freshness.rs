use std::sync::Arc;

use shared_errors::Result;

use crate::{
    contract::time::{Clock, Timestamp},
    transport::{rate_limit::RateLimitLedger, validators::ValidatorCache},
};

pub const DEFAULT_STALE_AFTER_SECONDS: i64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshnessState {
    Fresh,
    Revalidated,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
    state: FreshnessState,
    fetched_at: Timestamp,
    checked_at: Timestamp,
}

impl Freshness {
    pub fn fetched(at: Timestamp) -> Self {
        Self { state: FreshnessState::Fresh, fetched_at: at.clone(), checked_at: at }
    }

    pub fn revalidated(&self, at: Timestamp) -> Self {
        Self {
            state: FreshnessState::Revalidated,
            fetched_at: self.fetched_at.clone(),
            checked_at: at,
        }
    }

    pub fn stale(&self) -> Self {
        Self {
            state: FreshnessState::Stale,
            fetched_at: self.fetched_at.clone(),
            checked_at: self.checked_at.clone(),
        }
    }

    pub fn aged(&self, now: &Timestamp, stale_after_seconds: i64) -> Self {
        if self.age_seconds(now) > stale_after_seconds {
            self.stale()
        } else {
            self.clone()
        }
    }

    pub fn state(&self) -> FreshnessState {
        self.state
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

    pub fn is_stale(&self) -> bool {
        self.state == FreshnessState::Stale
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

    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn freshness(&self) -> &Freshness {
        &self.freshness
    }

    pub fn apply(self, outcome: FetchOutcome<T>) -> Self {
        match outcome {
            FetchOutcome::Fetched { value, fetched_at } => Self::new(value, fetched_at),
            FetchOutcome::Unchanged { checked_at } => {
                Self { freshness: self.freshness.revalidated(checked_at), value: self.value }
            }
            FetchOutcome::RateLimited { .. } => {
                Self { freshness: self.freshness.stale(), value: self.value }
            }
        }
    }
}

pub struct FreshnessContext {
    validators: Arc<ValidatorCache>,
    rate_limits: Arc<RateLimitLedger>,
    clock: Arc<dyn Clock>,
}

impl FreshnessContext {
    pub fn new(clock: Arc<dyn Clock>) -> Result<Self> {
        Ok(Self {
            validators: Arc::new(ValidatorCache::new()?),
            rate_limits: Arc::new(RateLimitLedger::new()?),
            clock,
        })
    }

    pub fn shared(
        validators: Arc<ValidatorCache>,
        rate_limits: Arc<RateLimitLedger>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self { validators, rate_limits, clock }
    }

    pub fn validators(&self) -> &ValidatorCache {
        &self.validators
    }

    pub fn rate_limits(&self) -> &RateLimitLedger {
        &self.rate_limits
    }

    pub fn now(&self) -> Result<Timestamp> {
        self.clock.now()
    }
}

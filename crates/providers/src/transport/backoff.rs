use std::time::Duration;

use shared_errors::{Error, Result};

use crate::transport::{diagnostics::ConnectionFailure, rate_limit::RetryAdvice};

pub const MAX_RETRY_ATTEMPTS: u32 = 4;
pub const BASE_BACKOFF: Duration = Duration::from_millis(500);
pub const MAX_SINGLE_BACKOFF: Duration = Duration::from_secs(30);
pub const MAX_TOTAL_BACKOFF: Duration = Duration::from_secs(60);

const BACKOFF_MULTIPLIER: u32 = 2;
const MAX_BACKOFF_EXPONENT: u32 = 16;
const UNSUPPORTED_POLICY: &str = "provider backoff policy is outside its supported bounds";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestIntent {
    Idempotent,
    Mutating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryStop {
    NotRetryable,
    MutatingRequest,
    AttemptsExhausted,
    TotalWaitExhausted,
}

impl RetryStop {
    pub fn detail(self) -> &'static str {
        match self {
            Self::NotRetryable => "the provider failure is not retryable",
            Self::MutatingRequest => "a mutating provider request is never retried",
            Self::AttemptsExhausted => "the provider retry attempt ceiling was reached",
            Self::TotalWaitExhausted => "the provider retry wait ceiling was reached",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    Retry { after: Duration, attempt: u32 },
    GiveUp { reason: RetryStop },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackoffState {
    attempts: u32,
    waited: Duration,
}

impl BackoffState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn waited(&self) -> Duration {
        self.waited
    }

    pub fn record(&mut self, waited: Duration) {
        self.attempts = self.attempts.saturating_add(1);
        self.waited = self.waited.saturating_add(waited);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    max_attempts: u32,
    base: Duration,
    ceiling: Duration,
    total_ceiling: Duration,
}

impl BackoffPolicy {
    pub fn bounded() -> Self {
        Self {
            max_attempts: MAX_RETRY_ATTEMPTS,
            base: BASE_BACKOFF,
            ceiling: MAX_SINGLE_BACKOFF,
            total_ceiling: MAX_TOTAL_BACKOFF,
        }
    }

    pub fn new(
        max_attempts: u32,
        base: Duration,
        ceiling: Duration,
        total_ceiling: Duration,
    ) -> Result<Self> {
        let supported = (1..=MAX_RETRY_ATTEMPTS).contains(&max_attempts)
            && !base.is_zero()
            && base <= ceiling
            && ceiling <= MAX_SINGLE_BACKOFF
            && total_ceiling <= MAX_TOTAL_BACKOFF;
        if !supported {
            return Err(Error::Validation { reason: UNSUPPORTED_POLICY.to_owned() });
        }
        Ok(Self { max_attempts, base, ceiling, total_ceiling })
    }

    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    pub fn ceiling(&self) -> Duration {
        self.ceiling
    }

    pub fn total_ceiling(&self) -> Duration {
        self.total_ceiling
    }

    pub fn decide(
        &self,
        state: &BackoffState,
        intent: RequestIntent,
        failure: ConnectionFailure,
        advice: RetryAdvice,
    ) -> RetryDecision {
        if intent == RequestIntent::Mutating {
            return RetryDecision::GiveUp { reason: RetryStop::MutatingRequest };
        }
        if !failure.retryable() {
            return RetryDecision::GiveUp { reason: RetryStop::NotRetryable };
        }
        let attempt = state.attempts.saturating_add(1);
        if attempt >= self.max_attempts {
            return RetryDecision::GiveUp { reason: RetryStop::AttemptsExhausted };
        }
        let exponent = state.attempts.min(MAX_BACKOFF_EXPONENT);
        let scaled = self.base.saturating_mul(BACKOFF_MULTIPLIER.saturating_pow(exponent));
        let advised = match advice.seconds() {
            Some(seconds) => Duration::from_secs(seconds),
            None => Duration::ZERO,
        };
        let after = scaled.max(advised).min(self.ceiling);
        if state.waited.saturating_add(after) > self.total_ceiling {
            return RetryDecision::GiveUp { reason: RetryStop::TotalWaitExhausted };
        }
        RetryDecision::Retry { after, attempt }
    }
}

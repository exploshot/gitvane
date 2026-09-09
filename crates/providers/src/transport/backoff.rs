use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use shared_errors::{Error, Result};

use crate::{
    contract::time::Sleeper,
    transport::{
        diagnostics::ConnectionFailure,
        jitter::Jitter,
        rate_limit::{RetryAdvice, MAX_RETRY_AFTER_SECONDS},
    },
};

pub const MAX_RETRY_ATTEMPTS: u32 = 4;
pub const BASE_BACKOFF: Duration = Duration::from_millis(250);
pub const MAX_EXPONENTIAL_BACKOFF: Duration = Duration::from_secs(30);
pub const MAX_SINGLE_WAIT: Duration = Duration::from_secs(MAX_RETRY_AFTER_SECONDS);
pub const MAX_TOTAL_BACKOFF: Duration = Duration::from_secs(600);

const BACKOFF_MULTIPLIER: u32 = 2;
const MAX_BACKOFF_EXPONENT: u32 = 16;
const UNSUPPORTED_POLICY: &str = "provider backoff policy is outside its supported bounds";
const UNTRUSTED_JITTER: &str = "provider retry jitter exceeded its full-jitter ceiling";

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
    Retry { after: Duration, retry: u32 },
    GiveUp { reason: RetryStop },
}

impl RetryDecision {
    pub fn after(self) -> Option<Duration> {
        match self {
            Self::Retry { after, .. } => Some(after),
            Self::GiveUp { .. } => None,
        }
    }

    pub fn stop(self) -> Option<RetryStop> {
        match self {
            Self::GiveUp { reason } => Some(reason),
            Self::Retry { .. } => None,
        }
    }
}

pub fn retryable_method(method: &Method) -> bool {
    *method == Method::GET
        || *method == Method::HEAD
        || *method == Method::OPTIONS
        || *method == Method::TRACE
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackoffState {
    retries: u32,
    waited: Duration,
}

impl BackoffState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn retries(&self) -> u32 {
        self.retries
    }

    pub fn waited(&self) -> Duration {
        self.waited
    }

    pub fn record(&mut self, waited: Duration) {
        self.retries = self.retries.saturating_add(1);
        self.waited = self.waited.saturating_add(waited);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    max_attempts: u32,
    base: Duration,
    exponential_ceiling: Duration,
    total_ceiling: Duration,
}

impl BackoffPolicy {
    pub fn bounded() -> Self {
        Self {
            max_attempts: MAX_RETRY_ATTEMPTS,
            base: BASE_BACKOFF,
            exponential_ceiling: MAX_EXPONENTIAL_BACKOFF,
            total_ceiling: MAX_TOTAL_BACKOFF,
        }
    }

    pub fn new(
        max_attempts: u32,
        base: Duration,
        exponential_ceiling: Duration,
        total_ceiling: Duration,
    ) -> Result<Self> {
        let supported = (1..=MAX_RETRY_ATTEMPTS).contains(&max_attempts)
            && !base.is_zero()
            && base <= exponential_ceiling
            && exponential_ceiling <= MAX_EXPONENTIAL_BACKOFF
            && !total_ceiling.is_zero()
            && total_ceiling <= MAX_TOTAL_BACKOFF;
        if !supported {
            return Err(Error::Validation { reason: UNSUPPORTED_POLICY.to_owned() });
        }
        Ok(Self { max_attempts, base, exponential_ceiling, total_ceiling })
    }

    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    pub fn max_retries(&self) -> u32 {
        self.max_attempts.saturating_sub(1)
    }

    pub fn exponential_ceiling(&self) -> Duration {
        self.exponential_ceiling
    }

    pub fn total_ceiling(&self) -> Duration {
        self.total_ceiling
    }

    pub fn ceiling_for(&self, retries: u32) -> Duration {
        let exponent = retries.min(MAX_BACKOFF_EXPONENT);
        self.base
            .saturating_mul(BACKOFF_MULTIPLIER.saturating_pow(exponent))
            .min(self.exponential_ceiling)
    }

    pub fn decide(
        &self,
        state: &BackoffState,
        method: &Method,
        failure: ConnectionFailure,
        advice: RetryAdvice,
        jitter: &dyn Jitter,
    ) -> Result<RetryDecision> {
        if !retryable_method(method) {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::MutatingRequest });
        }
        if !failure.retryable() {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::NotRetryable });
        }
        if state.retries >= self.max_retries() {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::AttemptsExhausted });
        }
        let ceiling_millis = millis(self.ceiling_for(state.retries))?;
        let drawn_millis = jitter.millis_upto(ceiling_millis)?;
        if drawn_millis > ceiling_millis {
            return Err(Error::Validation { reason: UNTRUSTED_JITTER.to_owned() });
        }
        let after = Duration::from_millis(drawn_millis).max(advised(advice)).min(MAX_SINGLE_WAIT);
        if state.waited.saturating_add(after) > self.total_ceiling {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::TotalWaitExhausted });
        }
        Ok(RetryDecision::Retry { after, retry: state.retries.saturating_add(1) })
    }
}

pub struct RetrySchedule {
    policy: BackoffPolicy,
    state: BackoffState,
    sleeper: Arc<dyn Sleeper>,
    jitter: Arc<dyn Jitter>,
}

impl RetrySchedule {
    pub fn new(policy: BackoffPolicy, sleeper: Arc<dyn Sleeper>, jitter: Arc<dyn Jitter>) -> Self {
        Self { policy, state: BackoffState::new(), sleeper, jitter }
    }

    pub fn policy(&self) -> &BackoffPolicy {
        &self.policy
    }

    pub fn retries(&self) -> u32 {
        self.state.retries()
    }

    pub fn waited(&self) -> Duration {
        self.state.waited()
    }

    pub async fn wait_for_retry(
        &mut self,
        method: &Method,
        failure: ConnectionFailure,
        advice: RetryAdvice,
    ) -> Result<RetryDecision> {
        let decision =
            self.policy.decide(&self.state, method, failure, advice, self.jitter.as_ref())?;
        if let RetryDecision::Retry { after, .. } = decision {
            self.sleeper.sleep(after).await;
            self.state.record(after);
        }
        Ok(decision)
    }
}

fn advised(advice: RetryAdvice) -> Duration {
    match advice.seconds() {
        Some(seconds) => Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECONDS)),
        None => Duration::ZERO,
    }
}

fn millis(duration: Duration) -> Result<u64> {
    u64::try_from(duration.as_millis())
        .map_err(|_| Error::Validation { reason: UNSUPPORTED_POLICY.to_owned() })
}

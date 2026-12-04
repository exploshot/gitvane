use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use shared_errors::{Error, Result};

use crate::{
    contract::time::Sleeper,
    transport::{
        diagnostics::{ConnectionFailure, WriteDelivery},
        jitter::Jitter,
        rate_limit::{MAX_RETRY_AFTER_SECONDS, RetryAdvice},
    },
};

pub const MAX_RETRY_ATTEMPTS: u32 = 4;
pub const BASE_BACKOFF: Duration = Duration::from_millis(250);
pub const MAX_EXPONENTIAL_BACKOFF: Duration = Duration::from_secs(30);
pub const MAX_SINGLE_WAIT: Duration = Duration::from_secs(MAX_RETRY_AFTER_SECONDS);
pub const MAX_TOTAL_BACKOFF: Duration = Duration::from_secs(600);
pub const MAX_CALL_DEADLINE_SECONDS: u64 = 180;
pub const MAX_CALL_DEADLINE: Duration = Duration::from_secs(MAX_CALL_DEADLINE_SECONDS);

const BACKOFF_MULTIPLIER: u32 = 2;
const MAX_BACKOFF_EXPONENT: u32 = 16;
const UNSUPPORTED_POLICY: &str = "provider backoff policy is outside its supported bounds";
const UNTRUSTED_JITTER: &str = "provider retry jitter exceeded its full-jitter ceiling";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryStop {
    NotRetryable,
    MinimumPageUnavailable,
    UnsafeToRepeat,
    AttemptsExhausted,
    TotalWaitExhausted,
    DeadlineExhausted,
}

impl RetryStop {
    pub fn detail(self) -> &'static str {
        match self {
            Self::NotRetryable => "the provider failure is not retryable",
            Self::MinimumPageUnavailable => {
                "the provider failed at the minimum sync page size; no smaller page remains"
            }
            Self::UnsafeToRepeat => {
                "a provider write that may have been processed is never retried"
            }
            Self::AttemptsExhausted => "the provider retry attempt ceiling was reached",
            Self::TotalWaitExhausted => "the provider retry wait ceiling was reached",
            Self::DeadlineExhausted => "the provider call exceeded its total deadline",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    Retry { after: Duration, retry: u32 },
    GiveUp { reason: RetryStop },
}

pub fn read_only_method(method: &Method) -> bool {
    *method == Method::GET
        || *method == Method::HEAD
        || *method == Method::OPTIONS
        || *method == Method::TRACE
}

pub fn idempotent_method(method: &Method) -> bool {
    read_only_method(method) || *method == Method::PUT || *method == Method::DELETE
}

pub fn safe_to_repeat(method: &Method, delivery: WriteDelivery) -> bool {
    idempotent_method(method)
        || matches!(delivery, WriteDelivery::NeverSent | WriteDelivery::Rejected)
}

#[derive(Debug, Clone, Copy)]
pub struct RetryContext<'a> {
    pub method: &'a Method,
    pub failure: ConnectionFailure,
    pub delivery: WriteDelivery,
    pub advice: RetryAdvice,
    pub budget: Duration,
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

    pub fn record(&mut self, waited: Duration) {
        self.retries = self.retries.saturating_add(1);
        self.waited = self.waited.saturating_add(waited);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailFast {
    Never,
    OnTransient,
    OnServerError,
}

impl FailFast {
    fn applies(self, failure: ConnectionFailure) -> bool {
        match self {
            Self::Never => false,
            Self::OnTransient => failure.halves_page(),
            Self::OnServerError => failure == ConnectionFailure::ServerUnavailable,
        }
    }

    fn stop(self) -> RetryStop {
        match self {
            Self::OnServerError => RetryStop::MinimumPageUnavailable,
            Self::Never | Self::OnTransient => RetryStop::NotRetryable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    max_attempts: u32,
    base: Duration,
    exponential_ceiling: Duration,
    total_ceiling: Duration,
    fail_fast: FailFast,
}

impl BackoffPolicy {
    pub fn bounded() -> Self {
        Self {
            max_attempts: MAX_RETRY_ATTEMPTS,
            base: BASE_BACKOFF,
            exponential_ceiling: MAX_EXPONENTIAL_BACKOFF,
            total_ceiling: MAX_TOTAL_BACKOFF,
            fail_fast: FailFast::Never,
        }
    }

    pub fn degrading() -> Self {
        Self { fail_fast: FailFast::OnTransient, ..Self::bounded() }
    }

    pub fn minimum_page() -> Self {
        Self { fail_fast: FailFast::OnServerError, ..Self::bounded() }
    }

    pub fn max_retries(&self) -> u32 {
        self.max_attempts.saturating_sub(1)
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
        context: RetryContext<'_>,
        jitter: &dyn Jitter,
    ) -> Result<RetryDecision> {
        if !safe_to_repeat(context.method, context.delivery) {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat });
        }
        if context.failure == ConnectionFailure::ServerUnavailable
            && !read_only_method(context.method)
        {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat });
        }
        if context.failure == ConnectionFailure::Timeout
            && context.delivery == WriteDelivery::Unconfirmed
            && !read_only_method(context.method)
        {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat });
        }
        if !context.failure.retryable() {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::NotRetryable });
        }
        if self.fail_fast.applies(context.failure) {
            return Ok(RetryDecision::GiveUp { reason: self.fail_fast.stop() });
        }
        if state.retries >= self.max_retries() {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::AttemptsExhausted });
        }
        if context.budget.is_zero() {
            return Ok(RetryDecision::GiveUp { reason: RetryStop::DeadlineExhausted });
        }
        let ceiling_millis = millis(self.ceiling_for(state.retries))?;
        let drawn_millis = jitter.millis_upto(ceiling_millis)?;
        if drawn_millis > ceiling_millis {
            return Err(Error::Validation { reason: UNTRUSTED_JITTER.to_owned() });
        }
        let after = Duration::from_millis(drawn_millis)
            .max(advised(context.advice))
            .min(MAX_SINGLE_WAIT)
            .min(context.budget);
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

    pub async fn wait_for_retry(&mut self, context: RetryContext<'_>) -> Result<RetryDecision> {
        let decision = self.policy.decide(&self.state, context, self.jitter.as_ref())?;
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

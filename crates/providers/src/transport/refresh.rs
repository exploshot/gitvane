use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use shared_errors::{Error, Result};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError};

use crate::{
    contract::{
        identity::AccountScope,
        time::{Clock, Timestamp},
    },
    transport::bounded::BoundedFifoMap,
};

pub const MAX_REFRESH_CONCURRENCY: usize = 4;
pub const MIN_REFRESH_INTERVAL_SECONDS: u64 = 15;
pub const MAX_REFRESH_INTERVAL_SECONDS: u64 = 3_600;
pub const MAX_TRACKED_REFRESH_KEYS: usize = 256;
pub const MAX_REFRESH_TOPIC_BYTES: usize = 128;

const KEY_SEPARATOR: char = '\u{1f}';
const UNSUPPORTED_LIMITER: &str = "provider refresh limiter is outside its supported bounds";
const UNSUPPORTED_TOPIC: &str = "provider refresh topic is invalid";
const CLOSED_LIMITER: &str = "provider refresh limiter was closed";
const POISONED_LIMITER: &str = "provider refresh limiter is unavailable";

pub type DelayFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

pub trait Delay: Send + Sync {
    fn sleep(&self, duration: Duration) -> DelayFuture<'_>;
}

pub struct TokioDelay;

impl Delay for TokioDelay {
    fn sleep(&self, duration: Duration) -> DelayFuture<'_> {
        Box::pin(tokio::time::sleep(duration))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RefreshKey(String);

impl RefreshKey {
    pub fn new(scope: &AccountScope, topic: &str) -> Result<Self> {
        let acceptable = !topic.is_empty()
            && topic.len() <= MAX_REFRESH_TOPIC_BYTES
            && topic.is_ascii()
            && !topic.chars().any(|character| character.is_control() || character.is_whitespace());
        if !acceptable {
            return Err(Error::Validation { reason: UNSUPPORTED_TOPIC.to_owned() });
        }
        Ok(Self(format!("{}{KEY_SEPARATOR}{topic}", scope.id())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct RefreshLease {
    permit: OwnedSemaphorePermit,
    key: RefreshKey,
}

impl RefreshLease {
    pub fn key(&self) -> &RefreshKey {
        &self.key
    }

    pub fn release(self) {
        drop(self.permit);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshRefusal {
    TooSoon { retry_in_seconds: u64 },
    Saturated { in_flight: usize },
}

pub enum RefreshAdmission {
    Granted(RefreshLease),
    Refused(RefreshRefusal),
}

impl RefreshAdmission {
    pub fn granted(&self) -> Option<&RefreshLease> {
        match self {
            Self::Granted(lease) => Some(lease),
            Self::Refused(_) => None,
        }
    }

    pub fn refusal(&self) -> Option<RefreshRefusal> {
        match self {
            Self::Granted(_) => None,
            Self::Refused(refusal) => Some(*refusal),
        }
    }
}

pub struct RefreshLimiter {
    permits: Arc<Semaphore>,
    concurrency: usize,
    interval_seconds: i64,
    clock: Arc<dyn Clock>,
    started: Mutex<BoundedFifoMap<Timestamp>>,
}

impl RefreshLimiter {
    pub fn new(concurrency: usize, interval: Duration, clock: Arc<dyn Clock>) -> Result<Self> {
        let seconds = interval.as_secs();
        let supported = (1..=MAX_REFRESH_CONCURRENCY).contains(&concurrency)
            && interval.subsec_nanos() == 0
            && (MIN_REFRESH_INTERVAL_SECONDS..=MAX_REFRESH_INTERVAL_SECONDS).contains(&seconds);
        if !supported {
            return Err(Error::Validation { reason: UNSUPPORTED_LIMITER.to_owned() });
        }
        let interval_seconds =
            i64::try_from(seconds).map_err(|_| Error::Validation {
                reason: UNSUPPORTED_LIMITER.to_owned(),
            })?;
        Ok(Self {
            permits: Arc::new(Semaphore::new(concurrency)),
            concurrency,
            interval_seconds,
            clock,
            started: Mutex::new(BoundedFifoMap::new(MAX_TRACKED_REFRESH_KEYS)?),
        })
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency
    }

    pub fn interval_seconds(&self) -> i64 {
        self.interval_seconds
    }

    pub fn in_flight(&self) -> usize {
        self.concurrency.saturating_sub(self.permits.available_permits())
    }

    fn locked(&self) -> Result<MutexGuard<'_, BoundedFifoMap<Timestamp>>> {
        self.started.lock().map_err(|_| Error::Validation { reason: POISONED_LIMITER.to_owned() })
    }

    fn too_soon(&self, key: &RefreshKey, now: &Timestamp) -> Result<Option<RefreshRefusal>> {
        let started = self.locked()?;
        let Some(previous) = started.get(key.as_str()) else {
            return Ok(None);
        };
        let elapsed = now.seconds_since(previous);
        if elapsed >= self.interval_seconds {
            return Ok(None);
        }
        let remaining = self.interval_seconds.saturating_sub(elapsed).max(0).unsigned_abs();
        Ok(Some(RefreshRefusal::TooSoon { retry_in_seconds: remaining }))
    }

    fn record(&self, key: &RefreshKey, now: Timestamp) -> Result<()> {
        self.locked()?.insert(key.as_str(), now);
        Ok(())
    }

    pub fn try_admit(&self, key: &RefreshKey) -> Result<RefreshAdmission> {
        let now = self.clock.now()?;
        if let Some(refusal) = self.too_soon(key, &now)? {
            return Ok(RefreshAdmission::Refused(refusal));
        }
        let permit = match Arc::clone(&self.permits).try_acquire_owned() {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => {
                return Ok(RefreshAdmission::Refused(RefreshRefusal::Saturated {
                    in_flight: self.in_flight(),
                }))
            }
            Err(TryAcquireError::Closed) => {
                return Err(Error::Validation { reason: CLOSED_LIMITER.to_owned() })
            }
        };
        self.record(key, now)?;
        Ok(RefreshAdmission::Granted(RefreshLease { permit, key: key.clone() }))
    }

    pub async fn admit(&self, key: &RefreshKey) -> Result<RefreshAdmission> {
        let now = self.clock.now()?;
        if let Some(refusal) = self.too_soon(key, &now)? {
            return Ok(RefreshAdmission::Refused(refusal));
        }
        let permit = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| Error::Validation { reason: CLOSED_LIMITER.to_owned() })?;
        let now = self.clock.now()?;
        self.record(key, now)?;
        Ok(RefreshAdmission::Granted(RefreshLease { permit, key: key.clone() }))
    }
}

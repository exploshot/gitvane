use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use shared_errors::{Error, Result};
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollment, GitVaneEnrollmentPoll,
    SLOW_DOWN_INCREMENT_SECONDS,
};
use tokio::sync::{Mutex, Notify};
use tokio::time::Instant;

const REDACTED_CREDENTIAL: &str = "<redacted>";
const ERASED_BYTE: u8 = 0;
const MAX_CONSECUTIVE_POLL_FAILURES: u32 = 3;
const UNKNOWN_ATTEMPT: &str = "GitVane account connection attempt is not active";

pub type RelayFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub struct AttemptCredential(String);

impl AttemptCredential {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for AttemptCredential {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(ERASED_BYTE);
        std::hint::black_box(&mut bytes);
    }
}

impl fmt::Debug for AttemptCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REDACTED_CREDENTIAL)
    }
}

#[derive(Debug)]
pub struct EnrolledAttempt {
    pub credential: AttemptCredential,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_seconds: u32,
    pub poll_interval_seconds: u32,
}

pub trait AccountRelay: Send + Sync + 'static {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt>;
    fn poll<'a>(
        &'a self,
        credential: &'a AttemptCredential,
    ) -> RelayFuture<'a, GitVaneEnrollmentPoll>;
    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus>;
    fn disconnect(&self) -> RelayFuture<'_, ()>;
}

enum AttemptPhase {
    Pending,
    Finished(GitVaneConnectionState),
}

enum Decision {
    Approved,
    Denied,
    Expired,
}

struct Attempt {
    enrollment: GitVaneEnrollment,
    phase: AttemptPhase,
    failure: Option<Error>,
    cancel: Arc<Notify>,
}

type AttemptSlot = Arc<Mutex<Option<Attempt>>>;

struct EnrollingGuard<'a>(&'a AtomicBool);

impl<'a> EnrollingGuard<'a> {
    fn acquire(flag: &'a AtomicBool) -> Result<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::GitVaneAccountBusy)?;
        Ok(Self(flag))
    }
}

impl Drop for EnrollingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct GitVaneAccountService {
    relay: Arc<dyn AccountRelay>,
    slot: AttemptSlot,
    next_attempt: AtomicU64,
    enrolling: AtomicBool,
}

impl GitVaneAccountService {
    pub fn new(relay: Arc<dyn AccountRelay>) -> Self {
        Self {
            relay,
            slot: Arc::new(Mutex::new(None)),
            next_attempt: AtomicU64::new(1),
            enrolling: AtomicBool::new(false),
        }
    }

    pub async fn begin(&self) -> Result<GitVaneEnrollment> {
        let _enrolling = EnrollingGuard::acquire(&self.enrolling)?;
        let pending = matches!(
            self.slot.lock().await.as_ref().map(|attempt| &attempt.phase),
            Some(AttemptPhase::Pending)
        );
        if pending {
            return Err(Error::GitVaneAccountBusy);
        }
        let enrolled = self.relay.enroll().await?;
        let enrollment = GitVaneEnrollment {
            attempt_id: self.next_attempt.fetch_add(1, Ordering::Relaxed).to_string(),
            user_code: enrolled.user_code,
            verification_url: enrolled.verification_url,
            expires_in_seconds: enrolled.expires_in_seconds,
            poll_interval_seconds: enrolled.poll_interval_seconds,
        };
        let cancel = Arc::new(Notify::new());
        let mut slot = self.slot.lock().await;
        *slot = Some(Attempt {
            enrollment: enrollment.clone(),
            phase: AttemptPhase::Pending,
            failure: None,
            cancel: cancel.clone(),
        });
        tokio::spawn(run_attempt(
            self.relay.clone(),
            self.slot.clone(),
            enrollment.clone(),
            enrolled.credential,
            cancel,
        ));
        drop(slot);
        Ok(enrollment)
    }

    pub async fn status(&self) -> Result<GitVaneAccountStatus> {
        let mut slot = self.slot.lock().await;
        let Some(attempt) = slot.as_mut() else {
            drop(slot);
            return self.relay.status().await;
        };
        if let Some(error) = attempt.failure.take() {
            return Err(error);
        }
        match attempt.phase {
            AttemptPhase::Pending => Ok(pending_status(&attempt.enrollment)),
            AttemptPhase::Finished(
                GitVaneConnectionState::Connected | GitVaneConnectionState::Disconnected,
            ) => {
                drop(slot);
                self.relay.status().await
            }
            AttemptPhase::Finished(state) => {
                drop(slot);
                let existing = self.relay.status().await?;
                if matches!(
                    existing.state,
                    GitVaneConnectionState::Connected | GitVaneConnectionState::Revoked
                ) {
                    return Ok(existing);
                }
                Ok(GitVaneAccountStatus {
                    state,
                    device_id: None,
                    enrollment: None,
                    endpoint: None,
                })
            }
        }
    }

    pub async fn cancel(&self, attempt_id: &str) -> Result<GitVaneAccountStatus> {
        let mut slot = self.slot.lock().await;
        let attempt = slot
            .as_mut()
            .filter(|attempt| {
                attempt.enrollment.attempt_id == attempt_id
                    && matches!(attempt.phase, AttemptPhase::Pending)
            })
            .ok_or_else(|| Error::Validation { reason: UNKNOWN_ATTEMPT.to_owned() })?;
        attempt.cancel.notify_one();
        attempt.phase = AttemptPhase::Finished(GitVaneConnectionState::Cancelled);
        Ok(GitVaneAccountStatus {
            state: GitVaneConnectionState::Cancelled,
            device_id: None,
            enrollment: None,
            endpoint: None,
        })
    }

    pub async fn disconnect(&self) -> Result<()> {
        if let Some(attempt) = self.slot.lock().await.take() {
            attempt.cancel.notify_one();
        }
        self.relay.disconnect().await
    }
}

fn pending_status(enrollment: &GitVaneEnrollment) -> GitVaneAccountStatus {
    GitVaneAccountStatus {
        state: GitVaneConnectionState::Pending,
        device_id: None,
        enrollment: Some(enrollment.clone()),
        endpoint: None,
    }
}

async fn poll_until_decided(
    relay: &dyn AccountRelay,
    credential: &AttemptCredential,
    enrollment: &GitVaneEnrollment,
) -> Result<Decision> {
    let deadline = Instant::now() + Duration::from_secs(u64::from(enrollment.expires_in_seconds));
    let mut interval = Duration::from_secs(u64::from(enrollment.poll_interval_seconds));
    let mut failures = 0;
    loop {
        tokio::time::sleep(interval).await;
        if Instant::now() >= deadline {
            return Ok(Decision::Expired);
        }
        let polled = match relay.poll(credential).await {
            Ok(polled) => {
                failures = 0;
                polled
            }
            Err(error) => {
                failures += 1;
                if failures >= MAX_CONSECUTIVE_POLL_FAILURES {
                    return Err(error);
                }
                continue;
            }
        };
        match polled {
            GitVaneEnrollmentPoll::Pending => {}
            GitVaneEnrollmentPoll::SlowDown => {
                interval += Duration::from_secs(SLOW_DOWN_INCREMENT_SECONDS);
            }
            GitVaneEnrollmentPoll::Denied => return Ok(Decision::Denied),
            GitVaneEnrollmentPoll::Expired => return Ok(Decision::Expired),
            GitVaneEnrollmentPoll::Approved { .. } => return Ok(Decision::Approved),
        }
    }
}

async fn run_attempt(
    relay: Arc<dyn AccountRelay>,
    slot: AttemptSlot,
    enrollment: GitVaneEnrollment,
    credential: AttemptCredential,
    cancel: Arc<Notify>,
) {
    let outcome = tokio::select! {
        () = cancel.notified() => return,
        outcome = poll_until_decided(relay.as_ref(), &credential, &enrollment) => outcome,
    };
    let (state, failure) = match outcome {
        Ok(Decision::Approved) => (GitVaneConnectionState::Connected, None),
        Ok(Decision::Denied) => (GitVaneConnectionState::Denied, None),
        Ok(Decision::Expired) => (GitVaneConnectionState::Expired, None),
        Err(error) => (GitVaneConnectionState::Disconnected, Some(error)),
    };
    let mut slot = slot.lock().await;
    if let Some(attempt) = slot.as_mut().filter(|attempt| {
        attempt.enrollment.attempt_id == enrollment.attempt_id
            && matches!(attempt.phase, AttemptPhase::Pending)
    }) {
        attempt.phase = AttemptPhase::Finished(state);
        attempt.failure = failure;
    }
}

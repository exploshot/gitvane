use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use shared_errors::{Error, RemoteConnectError};

use crate::dashboard::{
    DashboardFailure, DashboardFuture, RetryPolicy, is_transient, retry_transient,
};

pub type ConnectFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<String, RemoteConnectError>> + Send + 'a>>;

pub trait RemoteReopener: Send + Sync + 'static {
    fn connect(&self, path: String) -> ConnectFuture<'_>;
    fn open(&self, endpoint: String) -> DashboardFuture<'_, ()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentRequirement {
    Missing,
    ArtifactUnapproved,
}

pub fn consent_requirement(error: &RemoteConnectError) -> Option<ConsentRequirement> {
    match error.without_diagnostics() {
        RemoteConnectError::ConsentMissing => Some(ConsentRequirement::Missing),
        RemoteConnectError::ConsentArtifactUnapproved => {
            Some(ConsentRequirement::ArtifactUnapproved)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReopenOutcome {
    Reopened { endpoint: String },
    AlreadyReopening,
    ConsentRequired(ConsentRequirement),
    Abandoned(DashboardFailure),
    Failed(DashboardFailure),
}

fn connect_failure(error: &RemoteConnectError) -> DashboardFailure {
    DashboardFailure { code: error.typed_code_class().0, detail: error.to_string() }
}

fn open_outcome(error: &Error) -> ReopenOutcome {
    if is_transient(error) || matches!(error, Error::JobCancelled { .. }) {
        ReopenOutcome::Abandoned(error.into())
    } else {
        ReopenOutcome::Failed(error.into())
    }
}

#[derive(Default)]
pub struct ReopenGuard {
    in_flight: Mutex<HashSet<String>>,
}

pub struct ReopenClaim<'a> {
    guard: &'a ReopenGuard,
    path: String,
}

impl ReopenGuard {
    fn paths(&self) -> MutexGuard<'_, HashSet<String>> {
        match self.in_flight.lock() {
            Ok(paths) => paths,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn claim(&self, path: &str) -> Option<ReopenClaim<'_>> {
        self.paths()
            .insert(path.to_owned())
            .then(|| ReopenClaim { guard: self, path: path.to_owned() })
    }

    pub fn is_reopening(&self, path: &str) -> bool {
        self.paths().contains(path)
    }
}

impl Drop for ReopenClaim<'_> {
    fn drop(&mut self) {
        self.guard.paths().remove(&self.path);
    }
}

pub struct RemoteReopen {
    reopener: Arc<dyn RemoteReopener>,
    policy: RetryPolicy,
    guard: ReopenGuard,
}

impl RemoteReopen {
    pub fn new(reopener: Arc<dyn RemoteReopener>, policy: RetryPolicy) -> Self {
        Self { reopener, policy, guard: ReopenGuard::default() }
    }

    pub fn is_reopening(&self, path: &str) -> bool {
        self.guard.is_reopening(path)
    }

    async fn connect(&self, path: &str) -> std::result::Result<String, RemoteConnectError> {
        let mut retry = 0;
        loop {
            match self.reopener.connect(path.to_owned()).await {
                Err(error)
                    if error.is_timeout() && retry.saturating_add(1) < self.policy.attempts =>
                {
                    tokio::time::sleep(self.policy.delay(retry)).await;
                    retry += 1;
                }
                result => return result,
            }
        }
    }

    pub async fn reopen(&self, path: &str) -> ReopenOutcome {
        let Some(_claim) = self.guard.claim(path) else {
            return ReopenOutcome::AlreadyReopening;
        };
        let endpoint = match self.connect(path).await {
            Ok(endpoint) => endpoint,
            Err(error) if error.is_cancelled() => {
                return ReopenOutcome::Abandoned(connect_failure(&error));
            }
            Err(error) => {
                return match consent_requirement(&error) {
                    Some(requirement) => ReopenOutcome::ConsentRequired(requirement),
                    None => ReopenOutcome::Failed(connect_failure(&error)),
                };
            }
        };
        let reopener = self.reopener.as_ref();
        let target = endpoint.as_str();
        match retry_transient(self.policy, move || reopener.open(target.to_owned())).await {
            Ok(()) => ReopenOutcome::Reopened { endpoint },
            Err(error) => open_outcome(&error),
        }
    }
}

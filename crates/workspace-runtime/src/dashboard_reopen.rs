use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::JobId;
use shared_types::endpoint::REMOTE_SCHEME;

use crate::dashboard::{
    DashboardFailure, DashboardFuture, RetryPolicy, is_transient, retry_transient,
};
use crate::jobs::JobLane;
use crate::mutations::{MutationOperation, MutationResult};
use crate::reads::{ReadOperation, ReadResult};
use crate::transport::{TransportOperation, TransportResult};

pub type ConnectFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<String, RemoteConnectError>> + Send + 'a>>;

pub trait RemoteReopener: Send + Sync + 'static {
    fn connect(&self, path: String) -> ConnectFuture<'_>;
    fn open(&self, endpoint: String) -> DashboardFuture<'_, ()>;
    fn read(
        &self,
        _endpoint: String,
        _operation: ReadOperation,
        _lane: JobLane,
    ) -> DashboardFuture<'_, ReadResult> {
        Box::pin(async { Err(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }) })
    }
    fn index_progress(
        &self,
        _endpoint: String,
        _seen: Option<u64>,
    ) -> DashboardFuture<'_, Option<u64>> {
        Box::pin(async { Err(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }) })
    }
    fn mutate(
        &self,
        _endpoint: String,
        _operation: MutationOperation,
    ) -> DashboardFuture<'_, MutationResult> {
        Box::pin(async { Err(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }) })
    }
    fn transport(
        &self,
        _endpoint: String,
        _operation: TransportOperation,
        _job: Option<JobId>,
    ) -> DashboardFuture<'_, TransportResult> {
        Box::pin(async { Err(Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }) })
    }
    fn cancel_transport(&self, _job: &JobId) -> Result<bool> {
        Ok(false)
    }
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
    ArtifactMismatch(DashboardFailure),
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

#[must_use]
pub struct ReopenClaim<'a> {
    guard: &'a ReopenGuard,
    path: String,
    released: bool,
}

impl ReopenGuard {
    fn paths(&self) -> Result<MutexGuard<'_, HashSet<String>>> {
        self.in_flight.lock().map_err(|_| Error::RemoteReopenGuardPoisoned)
    }

    pub fn claim(&self, path: &str) -> Result<Option<ReopenClaim<'_>>> {
        let inserted = self.paths()?.insert(path.to_owned());
        Ok(inserted.then(|| ReopenClaim { guard: self, path: path.to_owned(), released: false }))
    }
}

impl ReopenClaim<'_> {
    pub fn release(mut self) -> Result<()> {
        self.guard.paths()?.remove(&self.path);
        self.released = true;
        Ok(())
    }
}

impl Drop for ReopenClaim<'_> {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        match self.guard.paths() {
            Ok(mut paths) => {
                paths.remove(&self.path);
            }
            Err(error) => eprintln!("remote reopen claim release failed: {error}"),
        }
    }
}

pub struct RemoteReopen {
    reopener: Arc<dyn RemoteReopener>,
    policy: RetryPolicy,
    guard: ReopenGuard,
}

impl RemoteReopen {
    pub fn read(
        &self,
        endpoint: String,
        operation: ReadOperation,
        lane: JobLane,
    ) -> DashboardFuture<'_, ReadResult> {
        self.reopener.read(endpoint, operation, lane)
    }

    pub fn index_progress(
        &self,
        endpoint: String,
        seen: Option<u64>,
    ) -> DashboardFuture<'_, Option<u64>> {
        self.reopener.index_progress(endpoint, seen)
    }

    pub fn mutate(
        &self,
        endpoint: String,
        operation: MutationOperation,
    ) -> DashboardFuture<'_, MutationResult> {
        self.reopener.mutate(endpoint, operation)
    }

    pub fn transport(
        &self,
        endpoint: String,
        operation: TransportOperation,
        job: Option<JobId>,
    ) -> DashboardFuture<'_, TransportResult> {
        self.reopener.transport(endpoint, operation, job)
    }

    pub fn cancel_transport(&self, job: &JobId) -> Result<bool> {
        self.reopener.cancel_transport(job)
    }

    pub fn new(reopener: Arc<dyn RemoteReopener>, policy: RetryPolicy) -> Self {
        Self { reopener, policy, guard: ReopenGuard::default() }
    }

    async fn connect(&self, path: &str) -> std::result::Result<String, RemoteConnectError> {
        let mut retry: u32 = 0;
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
        let claim = match self.guard.claim(path) {
            Ok(Some(claim)) => claim,
            Ok(None) => return ReopenOutcome::AlreadyReopening,
            Err(error) => return ReopenOutcome::Failed((&error).into()),
        };
        let outcome = self.reopen_claimed(path).await;
        match claim.release() {
            Ok(()) => outcome,
            Err(error) => ReopenOutcome::Failed((&error).into()),
        }
    }

    async fn reopen_claimed(&self, path: &str) -> ReopenOutcome {
        let endpoint = match self.connect(path).await {
            Ok(endpoint) => endpoint,
            Err(error) if error.is_cancelled() => {
                return ReopenOutcome::Abandoned(connect_failure(&error));
            }
            Err(error) if error.is_artifact_mismatch() => {
                return ReopenOutcome::ArtifactMismatch(connect_failure(&error));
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

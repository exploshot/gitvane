use std::path::PathBuf;

use serde::Serialize;
use shared_errors::Error;
use shared_types::{JobCancelRequest, JobId, JobProgress};

use super::GitOperationKind;
use crate::error::IpcError;

pub use workspace_runtime::jobs::{JobContext, SchedulerLimits};

#[derive(Clone, Default)]
pub struct GitScheduler(workspace_runtime::jobs::GitScheduler);

impl GitScheduler {
    pub fn new(limits: SchedulerLimits) -> Result<Self, Error> {
        workspace_runtime::jobs::GitScheduler::new(limits).map(Self)
    }

    pub fn poll(&self, job: &JobId) -> Result<JobProgress, Error> {
        self.0.poll(job)
    }

    pub fn cancel(&self, request: &JobCancelRequest) -> Result<JobProgress, Error> {
        self.0.cancel(request)
    }

    pub fn shutdown(&self) -> Result<(), Error> {
        self.0.shutdown()
    }

    pub async fn shutdown_and_drain(&self) -> Result<(), Error> {
        self.0.shutdown_and_drain().await
    }

    pub async fn run<T, F>(
        &self,
        kind: GitOperationKind,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        operation: F,
    ) -> Result<T, IpcError>
    where
        T: Serialize + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.0.run(kind, repository, job, operation).await.map_err(IpcError::from)
    }
}

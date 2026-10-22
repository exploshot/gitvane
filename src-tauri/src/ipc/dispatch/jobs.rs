use std::path::PathBuf;

use serde::Serialize;
use shared_errors::Error;
use shared_types::{JobCancelRequest, JobId, JobProgress};

use super::GitOperationKind;
use crate::error::IpcError;
use workspace_runtime::jobs::JobLane;

pub use workspace_runtime::jobs::{JobContext, MutationInterruption, SchedulerLimits};

#[derive(Clone)]
pub struct GitScheduler(workspace_runtime::jobs::GitScheduler);

impl GitScheduler {
    pub(crate) fn runtime_clone(&self) -> workspace_runtime::jobs::GitScheduler {
        self.0.clone()
    }
    pub fn new(limits: SchedulerLimits) -> Result<Self, Error> {
        workspace_runtime::jobs::GitScheduler::new(limits).map(Self)
    }

    pub fn new_persistent(
        limits: SchedulerLimits,
        app_data_dir: &std::path::Path,
    ) -> Result<Self, Error> {
        workspace_runtime::jobs::GitScheduler::new_persistent(limits, app_data_dir).map(Self)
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

    pub async fn run_read_async<T, F, Fut>(&self, job: JobId, operation: F) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.0.run_read_async(job, operation).await
    }

    pub async fn run_background_async<T, F, Fut>(
        &self,
        job: JobId,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.0.run_background_async(job, operation).await
    }

    pub async fn run_read_async_scoped<T, F, Fut>(
        &self,
        job: JobId,
        repository: PathBuf,
        operation: F,
    ) -> Result<T, Error>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.0.run_read_async_scoped(job, repository, operation).await
    }

    pub async fn run_read_in_lane(
        &self,
        scope: std::sync::Arc<workspace_runtime::repository_scope::RepositoryScope>,
        path: PathBuf,
        operation: workspace_runtime::reads::ReadOperation,
        services: workspace_runtime::reads::ReadServices,
        job: Option<JobId>,
        lane: JobLane,
    ) -> Result<workspace_runtime::reads::ReadResult, IpcError> {
        workspace_runtime::reads::execute_read_in_lane(
            scope,
            &self.0,
            services,
            path,
            workspace_runtime::reads::LaneReadRequest {
                operation,
                job,
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                lane,
            },
        )
        .await
        .map_err(IpcError::from)
    }

    pub async fn run_mutation(
        &self,
        scope: std::sync::Arc<workspace_runtime::repository_scope::RepositoryScope>,
        path: PathBuf,
        operation: workspace_runtime::mutations::MutationOperation,
        job: Option<JobId>,
        gate: std::sync::Arc<dyn workspace_runtime::mutations::MutationAdmission>,
    ) -> Result<workspace_runtime::mutations::MutationResult, IpcError> {
        workspace_runtime::mutations::execute_guarded_mutation(
            scope,
            &self.0,
            path,
            operation,
            job,
            gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .map_err(IpcError::from)
    }

    pub async fn run_transport(
        &self,
        scope: std::sync::Arc<workspace_runtime::repository_scope::RepositoryScope>,
        path: PathBuf,
        operation: workspace_runtime::transport::TransportOperation,
        credentials: std::sync::Arc<dyn git_engine::CredentialSource>,
        job: Option<JobId>,
        gate: std::sync::Arc<dyn workspace_runtime::mutations::MutationAdmission>,
    ) -> shared_errors::Result<workspace_runtime::transport::TransportResult> {
        workspace_runtime::transport::execute_guarded_transport(
            scope,
            &self.0,
            credentials,
            gate,
            workspace_runtime::transport::TransportRequest {
                path,
                operation,
                job,
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            },
        )
        .await
    }

    pub async fn run<T, F>(
        &self,
        kind: GitOperationKind,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        operation: F,
    ) -> Result<T, IpcError>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.0.run(kind, repository, job, operation).await.map_err(IpcError::from)
    }

    pub async fn run_mutation_job<T, F>(
        &self,
        interruption: MutationInterruption,
        repository: Option<PathBuf>,
        job: Option<JobId>,
        operation: F,
    ) -> Result<T, IpcError>
    where
        T: Serialize + Clone + Send + 'static,
        F: FnOnce(JobContext) -> Result<T, Error> + Send + 'static,
    {
        self.0.run_mutation(interruption, repository, job, operation).await.map_err(IpcError::from)
    }
}

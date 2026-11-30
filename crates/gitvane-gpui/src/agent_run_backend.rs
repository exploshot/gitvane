use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::agent_run_setup::submit_agent_run;
use shared_errors::{Error, Result, RunHostUnavailableReason};
use shared_types::account_registry::AccountRegistry;
use shared_types::agent_history::{AgentArtifactChunk, AgentRunDetail};
use shared_types::agent_runtime::AgentRunReplay;
use shared_types::flow::FlowExecution;
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use shared_types::{AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentWorktreeLease};
use tokio::runtime::Handle;
use workspace_runtime::agent_author::author_run_request;
use workspace_runtime::agent_environment::{
    AgentEnvironmentStatus, AgentHostApprovalStatus, EnvironmentTarget, approve_environment_hosts,
    enabled_pool_concurrency, environment_host_approval, environment_status, environment_target,
    prune_environment, rebuild_environment,
};
use workspace_runtime::agent_runs::{AGENT_ARTIFACT_CHUNK_BYTES, RunServices};
use workspace_runtime::agent_stats::repository_agent_run_stats;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::flow_service;
use workspace_runtime::jobs::JobLane;

use crate::runtime::{RepositoryRuntime, RuntimeFuture, run_on};

#[derive(Clone)]
pub struct AgentRunBackend {
    handle: Handle,
    store: Arc<store::SqlStore>,
    engine: Option<RepositoryRuntime>,
}

const ENVIRONMENT_OPERATION: &str = "agent environment";

fn host_unavailable() -> Error {
    Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::InitializationFailed }
}

impl AgentRunBackend {
    pub fn new(
        handle: Handle,
        store: Arc<store::SqlStore>,
        engine: Option<RepositoryRuntime>,
    ) -> Self {
        Self { handle, store, engine }
    }

    pub fn flow_of(&self, run_id: AgentRunId) -> RuntimeFuture<Option<FlowExecution>> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            flow_service::get_flow_execution_for_run(&store, run_id.to_hex()).await
        })
    }

    fn with_services<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation: FnOnce(Arc<RunServices>) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let engine = engine.ok_or_else(host_unavailable)?;
            operation(engine.agent_run_services()?).await
        })
    }

    pub fn list(&self, repository: String) -> RuntimeFuture<AgentRunPage> {
        self.with_services(move |services| async move {
            services.list(repository, None, store::AGENT_RUN_PAGE_LIMIT).await
        })
    }

    pub fn submit(
        &self,
        path: PathBuf,
        title: String,
        instructions: String,
    ) -> RuntimeFuture<AgentRun> {
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let engine = engine.ok_or_else(host_unavailable)?;
            let head = engine.head_oid(path.clone()).await?;
            let services = engine.agent_run_services()?;
            let repository = path
                .to_str()
                .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.clone() })?;
            let request = author_run_request(&services, repository, &head, &title, &instructions)?;
            submit_agent_run(&services, request).await
        })
    }

    pub fn detail(&self, run_id: AgentRunId) -> RuntimeFuture<AgentRunDetail> {
        self.with_services(move |services| async move {
            services.detail(run_id, None, None, store::AGENT_RUN_PAGE_LIMIT).await
        })
    }

    pub fn replay(&self, repository: String, sequence: u64) -> RuntimeFuture<AgentRunReplay> {
        self.with_services(move |services| async move {
            services.replay_events_since(repository, sequence).await
        })
    }

    pub fn pause(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move { services.pause(run_id, revision).await })
    }

    pub fn resume(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move { services.resume(run_id, revision).await })
    }

    pub fn cancel(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move { services.cancel(run_id, revision).await })
    }

    pub fn output(&self, run_id: AgentRunId) -> RuntimeFuture<AgentRunOutput> {
        self.with_services(
            move |services| async move { services.read_validated_output(run_id).await },
        )
    }

    pub fn artifact_chunk(
        &self,
        run_id: AgentRunId,
        artifact_id: String,
        offset: u64,
    ) -> RuntimeFuture<AgentArtifactChunk> {
        self.with_services(move |services| async move {
            services
                .read_artifact_chunk(run_id, artifact_id, offset, AGENT_ARTIFACT_CHUNK_BYTES)
                .await
        })
    }

    pub fn stats(&self, repository: String) -> RuntimeFuture<RepositoryAgentRunStatsOutcome> {
        self.with_services(move |services| async move {
            repository_agent_run_stats(&services, repository).await
        })
    }

    pub fn leases(&self, path: PathBuf) -> RuntimeFuture<Vec<AgentWorktreeLease>> {
        match &self.engine {
            Some(engine) => engine.agent_leases(path),
            None => run_on(&self.handle, async { Err(host_unavailable()) }),
        }
    }

    fn with_blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&store::SqlStore, &Path) -> Result<T> + Send + 'static,
    ) -> RuntimeFuture<T> {
        let store = Arc::clone(&self.store);
        run_on(&self.handle, async move {
            run_blocking(ENVIRONMENT_OPERATION, move || operation(&store, &app_data_dir()?)).await
        })
    }

    fn with_target<T: Send + 'static>(
        &self,
        path: PathBuf,
        operation: impl FnOnce(&store::SqlStore, &Path, &EnvironmentTarget) -> Result<T>
        + Send
        + 'static,
    ) -> RuntimeFuture<T> {
        let status = match &self.engine {
            Some(engine) => engine.status(path.clone(), JobLane::Interactive),
            None => return run_on(&self.handle, async { Err(host_unavailable()) }),
        };
        let backend = self.clone();
        Box::pin(async move {
            let head = status.await?.head_sha;
            backend
                .with_blocking(move |store, data_dir| {
                    operation(store, data_dir, &environment_target(&path, head)?)
                })
                .await
        })
    }

    pub fn environment(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<(AgentEnvironmentStatus, AgentHostApprovalStatus)> {
        self.with_target(path, |store, data_dir, target| {
            Ok((
                environment_status(target, data_dir)?,
                environment_host_approval(target, data_dir, store)?,
            ))
        })
    }

    pub fn rebuild_environment(&self, path: PathBuf) -> RuntimeFuture<String> {
        self.with_target(path, |_, data_dir, target| rebuild_environment(target, data_dir))
    }

    pub fn prune_environment(&self) -> RuntimeFuture<usize> {
        self.with_blocking(|_, data_dir| prune_environment(data_dir))
    }

    pub fn approve_hosts(
        &self,
        path: PathBuf,
        digest: String,
    ) -> RuntimeFuture<AgentHostApprovalStatus> {
        self.with_target(path, move |store, data_dir, target| {
            approve_environment_hosts(target, data_dir, store, &digest)
        })
    }

    pub fn pool(&self) -> RuntimeFuture<(AccountRegistry, usize)> {
        self.with_blocking(|store, _| {
            let registry = store.load_configured_account_registry_revision()?.0;
            let concurrency = enabled_pool_concurrency(&registry)?;
            Ok((registry, concurrency))
        })
    }
}

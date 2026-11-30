use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::agent_run_setup::submit_agent_run;
use shared_errors::{Error, Result, RunHostUnavailableReason};
use shared_types::account_registry::AccountRegistry;
use shared_types::agent_bus::{
    BusDeliveryId, BusMessageKind, BusPageRequest, BusPrincipalId, BusThreadId, MailboxMode,
    SendBusMessageRequest,
};
use shared_types::agent_history::{AgentArtifactChunk, AgentRunDetail};
use shared_types::agent_run_metrics::AgentRunMetrics;
use shared_types::agent_runtime::{AgentRunReplay, AgentWorktreeOwnershipSnapshot};
use shared_types::agent_tooling::{GitVaneTool, RunToolGrantPreview, ToolApprovalScope};
use shared_types::flow::FlowExecution;
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use shared_types::{AgentRun, AgentRunId, AgentRunOutput, AgentRunPage, AgentWorktreeLease};
use tokio::runtime::Handle;
use workspace_runtime::agent_author::{author_run_request, review_run_request};
use workspace_runtime::agent_bus::{BUS_MAX_PAGE, BUS_RECENT_PAGE_CURSOR, BusService};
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

use crate::model::{RunBusSnapshot, RunToolingSnapshot, TaskSubmission};
use crate::runtime::{RepositoryRuntime, RuntimeFuture, run_on};

#[derive(Clone)]
pub struct AgentRunBackend {
    handle: Handle,
    store: Arc<store::SqlStore>,
    engine: Option<RepositoryRuntime>,
}

fn steer_thread(run_id: AgentRunId) -> BusThreadId {
    BusThreadId(format!("{STEER_THREAD_PREFIX}{}", run_id.to_hex()))
}

const STEER_THREAD_PREFIX: &str = "steer-";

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

    pub fn metrics(
        &self,
        repository: String,
        run_ids: Vec<AgentRunId>,
    ) -> RuntimeFuture<Vec<(AgentRunId, AgentRunMetrics)>> {
        self.with_services(
            move |services| async move { services.metrics(repository, run_ids).await },
        )
    }

    pub fn submit(&self, path: PathBuf, submission: TaskSubmission) -> RuntimeFuture<AgentRun> {
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let engine = engine.ok_or_else(host_unavailable)?;
            let head = engine.head_oid(path.clone()).await?;
            let services = engine.agent_run_services()?;
            let repository = path
                .to_str()
                .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.clone() })?;
            let TaskSubmission { title, instructions, review } = submission;
            let request = match review {
                Some(target) => {
                    review_run_request(
                        &engine.session(),
                        &services,
                        repository,
                        &head,
                        &target,
                        &title,
                        &instructions,
                    )
                    .await?
                }
                None => author_run_request(&services, repository, &head, &title, &instructions)?,
            };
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

    fn with_bus<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation: FnOnce(Arc<RunServices>, BusService) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        self.with_services(move |services| async move {
            let bus = services.bus().cloned().ok_or_else(host_unavailable)?;
            operation(services, bus).await
        })
    }

    pub fn bus_snapshot(&self, run_id: AgentRunId) -> RuntimeFuture<Option<RunBusSnapshot>> {
        self.with_services(move |services| async move {
            let Some(bus) = services.bus().cloned() else {
                return Ok(None);
            };
            let mailboxes = services.get_run_bus_mailboxes(bus.clone(), run_id).await?;
            let recent = BusPageRequest {
                recipient: bus.gui_human()?,
                after_seq: BUS_RECENT_PAGE_CURSOR,
                limit: BUS_MAX_PAGE,
            };
            let thread = steer_thread(run_id);
            let principals: Vec<_> =
                mailboxes.iter().map(|mailbox| mailbox.principal_id.clone()).collect();
            let conversation = bus
                .gui_conversation_page(recent)
                .await?
                .rows
                .into_iter()
                .filter(|entry| {
                    entry.message.thread_id == thread || principals.contains(&entry.message.sender)
                })
                .collect();
            let mut held = Vec::new();
            for mailbox in mailboxes.iter().filter(|mailbox| mailbox.mode == MailboxMode::Hold) {
                let request = BusPageRequest {
                    recipient: mailbox.principal_id.clone(),
                    after_seq: 0,
                    limit: BUS_MAX_PAGE,
                };
                let page = services.held_run_bus_page(&bus, run_id, request).await?;
                held.push((mailbox.principal_id.clone(), page.rows));
            }
            Ok(Some(RunBusSnapshot { mailboxes, conversation, held }))
        })
    }

    pub fn steer(
        &self,
        run_id: AgentRunId,
        recipients: Vec<BusPrincipalId>,
        body: String,
        idempotency_key: String,
    ) -> RuntimeFuture<()> {
        self.with_bus(move |_, bus| async move {
            bus.send_gui(SendBusMessageRequest {
                thread_id: steer_thread(run_id),
                recipients,
                kind: BusMessageKind::Note,
                body,
                idempotency_key,
                parent_message_id: None,
            })
            .await?;
            Ok(())
        })
    }

    pub fn set_mailbox_mode(
        &self,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        mode: MailboxMode,
    ) -> RuntimeFuture<()> {
        self.with_bus(move |services, bus| async move {
            services.set_run_bus_mailbox_mode(bus, run_id, principal, mode).await
        })
    }

    pub fn release_held(
        &self,
        run_id: AgentRunId,
        principal: BusPrincipalId,
        delivery_id: BusDeliveryId,
    ) -> RuntimeFuture<()> {
        self.with_bus(move |services, bus| async move {
            services.release_held_run_bus_delivery(bus, run_id, principal, delivery_id).await?;
            Ok(())
        })
    }

    fn with_tooling<T, Operation, Pending>(&self, operation: Operation) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Operation:
            FnOnce(gitvane_core::agent_tooling::SharedToolingService) -> Pending + Send + 'static,
        Pending: Future<Output = Result<T>> + Send + 'static,
    {
        let engine = self.engine.clone();
        run_on(&self.handle, async move {
            let engine = engine.ok_or_else(host_unavailable)?;
            operation(engine.agent_tooling()).await
        })
    }

    pub fn tooling_snapshot(
        &self,
        path: String,
        run_id: AgentRunId,
        live: bool,
    ) -> RuntimeFuture<RunToolingSnapshot> {
        self.with_tooling(move |tooling| async move {
            let status =
                tooling.get_tooling_configuration_status(&path, live.then_some(run_id)).await?;
            let calls = tooling.list_run_tool_calls(&path, run_id).await?;
            Ok(RunToolingSnapshot { status, calls })
        })
    }

    pub fn tool_preview(
        &self,
        path: String,
        run_id: AgentRunId,
    ) -> RuntimeFuture<RunToolGrantPreview> {
        self.with_tooling(move |tooling| async move {
            tooling.preview_run_tool_grant(&path, run_id).await
        })
    }

    pub fn tool_approve(
        &self,
        path: String,
        run_id: AgentRunId,
        tools: Vec<GitVaneTool>,
    ) -> RuntimeFuture<()> {
        self.with_tooling(move |tooling| async move {
            tooling.approve_run_tool_grant(&path, run_id, &tools).await?;
            Ok(())
        })
    }

    pub fn tool_scope(&self, scope: ToolApprovalScope) -> RuntimeFuture<()> {
        self.with_tooling(move |tooling| async move {
            tooling.set_tool_approval_scope(scope).await?;
            Ok(())
        })
    }

    pub fn tool_activation(
        &self,
        path: String,
        server_id: String,
        definition_digest: String,
        active: bool,
    ) -> RuntimeFuture<()> {
        self.with_tooling(move |tooling| async move {
            tooling.set_mcp_server_activation(&path, server_id, definition_digest, active).await?;
            Ok(())
        })
    }

    pub fn pause(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move { services.pause(run_id, revision).await })
    }

    pub fn resume(&self, run_id: AgentRunId, revision: u64) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move { services.resume(run_id, revision).await })
    }

    pub fn rerun(&self, run_id: AgentRunId) -> RuntimeFuture<AgentRun> {
        self.with_services(move |services| async move {
            let request = services.rerun_request(run_id).await?;
            submit_agent_run(&services, request).await
        })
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

    pub fn ownership(&self, repository: String) -> RuntimeFuture<AgentWorktreeOwnershipSnapshot> {
        self.with_services(move |services| async move {
            services.list_worktree_ownership(repository).await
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

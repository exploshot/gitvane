use crate::broker::{MAX_TOOL_DEADLINE, NoteKeyVault};
use crate::{
    GitVaneToolServer, GrantedToolExecutor, RunToolAuthorization, ToolBroker,
    WorkspaceToolReadSource,
};
use agents::microvm::session::McpHostChannel;
use shared_errors::Result;
use shared_types::agent_tooling::{AgentRole, RunToolGrant};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_runs::RunMcpHost;
use workspace_runtime::agent_tooling::{RunTooling, WorkspaceToolingSource};
use workspace_runtime::automatic_review::is_automatic_review;
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::waiting_tool_calls::WaitingToolCalls;

pub struct SharedMcpHost {
    tooling: Arc<RunTooling<WorkspaceToolingSource>>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
    store: Arc<store::SqlStore>,
    bus: Option<BusService>,
    code_index: Arc<CodeIndexService>,
    vault: NoteKeyVault,
}

impl SharedMcpHost {
    pub fn new(
        tooling: Arc<RunTooling<WorkspaceToolingSource>>,
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        store: Arc<store::SqlStore>,
        bus: Option<BusService>,
        code_index: Arc<CodeIndexService>,
        vault: NoteKeyVault,
    ) -> Self {
        let scheduler = Arc::new(scheduler);
        Self { tooling, scope, scheduler, store, bus, code_index, vault }
    }
}

impl RunMcpHost for SharedMcpHost {
    fn register<'a>(
        &'a self,
        grant: RunToolGrant,
        role: AgentRole,
        repository_identity: String,
        effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            self.tooling.register_launch_grant(grant, role, repository_identity, effective).await
        })
    }

    fn serve<'a>(
        &'a self,
        channel: McpHostChannel,
        grant: RunToolGrant,
        effective: EffectiveConfiguration,
        relay_exited: Arc<crate::relay::RelayExitSignal>,
        waiting: Arc<WaitingToolCalls>,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let source = WorkspaceToolReadSource::new(
                Arc::clone(&self.tooling),
                Arc::clone(&self.scope),
                Arc::clone(&self.scheduler),
                Arc::clone(&self.code_index),
            )
            .with_code_notes(Arc::clone(&self.store), Arc::clone(&self.vault));
            let broker = Arc::new(ToolBroker::new(source, MAX_TOOL_DEADLINE)?);
            let run = self.store.get_agent_run(grant.run_id()).await?;
            let bus = if is_automatic_review(&run.task_ref)? { None } else { self.bus.as_ref() };
            let executor = match bus {
                Some(bus) => {
                    let binding = bus.bind_run(grant.run_id(), grant.fence()).await?;
                    GrantedToolExecutor::with_bus(broker, bus.clone(), binding)
                }
                None => GrantedToolExecutor::new(broker),
            };
            let server = GitVaneToolServer::new(
                RunToolAuthorization::new(Arc::clone(&self.tooling), effective),
                executor,
                Arc::clone(&self.store),
                waiting,
            );
            server.serve_with_relay_exit(channel, grant, relay_exited).await
        })
    }
}

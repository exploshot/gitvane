use agent_mcp::broker::MAX_TOOL_DEADLINE;
use agent_mcp::{
    GitVaneToolServer, GrantedToolExecutor, RunToolAuthorization, ToolBroker,
    WorkspaceToolReadSource,
};
use agents::microvm::session::McpHostChannel;
use shared_errors::{Error, Result};
use shared_types::agent_tooling::{AgentRole, RunToolGrant};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_runs::RunMcpHost;
use workspace_runtime::agent_tooling::{
    AgentToolingService, RunTooling, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

pub type SharedToolingService = AgentToolingService<WorkspaceToolingSource>;

pub fn redact_agent_tooling_error(error: Error) -> Error {
    match error {
        Error::AgentTooling { .. }
        | Error::RepositoryNotInSession { .. }
        | Error::RepositoryPathUnavailable { .. }
        | Error::RepositoryNotFound { .. } => error,
        _ => Error::AgentTooling { reason: shared_errors::AgentToolingRejection::Denied },
    }
}

pub fn tooling_service(scope: Arc<RepositoryScope>, store: Arc<SqlStore>) -> SharedToolingService {
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    AgentToolingService::new(scope, store, source)
}

pub struct SharedMcpHost {
    tooling: Arc<RunTooling<WorkspaceToolingSource>>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
    store: Arc<SqlStore>,
    bus: BusService,
}

impl SharedMcpHost {
    pub fn new(
        service: &SharedToolingService,
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        store: Arc<SqlStore>,
        bus: BusService,
    ) -> Self {
        Self { tooling: service.tooling(), scope, scheduler: Arc::new(scheduler), store, bus }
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
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let source = WorkspaceToolReadSource::new(
                Arc::clone(&self.tooling),
                Arc::clone(&self.scope),
                Arc::clone(&self.scheduler),
            );
            let broker = Arc::new(ToolBroker::new(source, MAX_TOOL_DEADLINE)?);
            let binding = self.bus.bind_run(grant.run_id(), grant.fence()).await?;
            let server = GitVaneToolServer::new(
                RunToolAuthorization::new(Arc::clone(&self.tooling), effective),
                GrantedToolExecutor::with_bus(broker, self.bus.clone(), binding),
                Arc::clone(&self.store),
            );
            server.serve(channel, grant).await
        })
    }
}

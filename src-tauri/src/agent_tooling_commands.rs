use crate::error::IpcError;
use crate::ipc::dispatch;
use agent_mcp::broker::MAX_TOOL_DEADLINE;
use agent_mcp::{
    GitVaneToolServer, GrantedToolExecutor, RunToolAuthorization, ToolBroker,
    WorkspaceToolReadSource,
};
use agents::microvm::session::McpHostChannel;
use shared_errors::Result as CoreResult;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::AgentRole;
use shared_types::agent_tooling::{
    GitVaneTool, McpServerActivation, RunToolGrant, RunToolGrantPreview, ToolApprovalScope,
    ToolCallRecord, ToolingConfigurationStatus,
};
use shared_types::repository_configuration::EffectiveConfiguration;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tauri::State;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_runs::RunMcpHost;
use workspace_runtime::agent_tooling::{
    AgentToolingService, RunTooling, StoreToolConfiguration, WorkspaceToolingSource,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::RepositoryScope;

pub type DesktopToolingService = AgentToolingService<WorkspaceToolingSource>;

pub struct DesktopMcpHost {
    tooling: Arc<RunTooling<WorkspaceToolingSource>>,
    scope: Arc<RepositoryScope>,
    scheduler: Arc<GitScheduler>,
    store: Arc<store::SqlStore>,
    bus: BusService,
}

impl DesktopMcpHost {
    pub fn new(
        service: &DesktopToolingService,
        store: Arc<store::SqlStore>,
        bus: BusService,
    ) -> Self {
        Self {
            tooling: service.tooling(),
            scope: dispatch::repository_scope_handle(),
            scheduler: Arc::new(dispatch::scheduler().runtime_clone()),
            store,
            bus,
        }
    }
}

impl RunMcpHost for DesktopMcpHost {
    fn register<'a>(
        &'a self,
        grant: RunToolGrant,
        role: AgentRole,
        repository_identity: String,
        effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = CoreResult<()>> + Send + 'a>> {
        Box::pin(async move {
            self.tooling.register_launch_grant(grant, role, repository_identity, effective).await
        })
    }

    fn serve<'a>(
        &'a self,
        channel: McpHostChannel,
        grant: RunToolGrant,
        effective: EffectiveConfiguration,
    ) -> Pin<Box<dyn Future<Output = CoreResult<()>> + Send + 'a>> {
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

pub fn require_tooling_ipc() -> Result<(), IpcError> {
    if cfg!(feature = "mcp-bridge") {
        return Err(IpcError::from(Error::AgentTooling { reason: AgentToolingRejection::Denied }));
    }
    Ok(())
}

pub fn initialize(store: Arc<store::SqlStore>) -> Arc<DesktopToolingService> {
    let scope = dispatch::repository_scope_handle();
    let configuration = Arc::new(StoreToolConfiguration::new(Arc::clone(&store)));
    let source = WorkspaceToolingSource::new(Arc::clone(&scope), Arc::clone(&store), configuration);
    Arc::new(AgentToolingService::new(scope, store, source))
}

fn safe_error(error: Error) -> IpcError {
    match error {
        Error::AgentTooling { .. } => IpcError::from(error),
        _ => IpcError::from(Error::AgentTooling { reason: AgentToolingRejection::Denied }),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn preview_run_tool_grant(
    repository_path: String,
    run_id: AgentRunId,
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<RunToolGrantPreview, IpcError> {
    require_tooling_ipc()?;
    service.preview_run_tool_grant(&repository_path, run_id).await.map_err(safe_error)
}

#[tauri::command]
#[specta::specta]
pub async fn approve_run_tool_grant(
    repository_path: String,
    run_id: AgentRunId,
    tools: Vec<GitVaneTool>,
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<RunToolGrant, IpcError> {
    require_tooling_ipc()?;
    service.approve_run_tool_grant(&repository_path, run_id, &tools).await.map_err(safe_error)
}

#[tauri::command]
#[specta::specta]
pub async fn list_run_tool_calls(
    repository_path: String,
    run_id: AgentRunId,
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<Vec<ToolCallRecord>, IpcError> {
    require_tooling_ipc()?;
    service.list_run_tool_calls(&repository_path, run_id).await.map_err(safe_error)
}

#[tauri::command]
#[specta::specta]
pub async fn set_mcp_server_activation(
    repository_path: String,
    server_id: String,
    definition_digest: String,
    active: bool,
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<McpServerActivation, IpcError> {
    require_tooling_ipc()?;
    service
        .set_mcp_server_activation(&repository_path, server_id, definition_digest, active)
        .await
        .map_err(safe_error)
}

#[tauri::command]
#[specta::specta]
pub async fn get_tooling_configuration_status(
    repository_path: String,
    run_id: Option<AgentRunId>,
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<ToolingConfigurationStatus, IpcError> {
    require_tooling_ipc()?;
    service.get_tooling_configuration_status(&repository_path, run_id).await.map_err(safe_error)
}

#[tauri::command]
#[specta::specta]
pub async fn get_tool_approval_scope(
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<ToolApprovalScope, IpcError> {
    require_tooling_ipc()?;
    service.get_tool_approval_scope().await.map_err(safe_error)
}

#[tauri::command]
#[specta::specta]
pub async fn set_tool_approval_scope(
    scope: ToolApprovalScope,
    service: State<'_, Arc<DesktopToolingService>>,
) -> Result<ToolApprovalScope, IpcError> {
    require_tooling_ipc()?;
    service.set_tool_approval_scope(scope).await.map_err(safe_error)
}

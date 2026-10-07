use crate::error::IpcError;
use crate::ipc::dispatch;
use gitvane_core::agent_mcp_host::WorkspaceMcpHost;
use shared_errors::{AgentToolingRejection, Error};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    GitVaneTool, McpServerActivation, RunToolGrant, RunToolGrantPreview, ToolApprovalScope,
    ToolCallRecord, ToolingConfigurationStatus,
};
use std::sync::Arc;
use tauri::State;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::agent_tooling::{
    AgentToolingService, StoreToolConfiguration, WorkspaceToolingSource,
};

pub type DesktopToolingService = AgentToolingService<WorkspaceToolingSource>;

pub fn desktop_mcp_host(
    service: &DesktopToolingService,
    store: Arc<store::SqlStore>,
    bus: BusService,
) -> WorkspaceMcpHost {
    WorkspaceMcpHost::new(
        service.tooling(),
        dispatch::repository_scope_handle(),
        dispatch::scheduler().runtime_clone(),
        store,
        Some(bus),
    )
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

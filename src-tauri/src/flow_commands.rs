use std::collections::BTreeMap;
use std::sync::Arc;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowPackage, FlowRecord, FlowSimulation, FlowSummary,
    FlowVersion,
};
use tauri::{AppHandle, State};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_service::{FlowService, reconcile_execution, reconcile_running};
use workspace_runtime::flows;
use workspace_runtime::local_checks::LocalCheckGuest;

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{
    GitOperationKind, require_repository_available, run_repository_operation,
};
use crate::local_check_commands::{LocalCheckVmCapability, local_check_backend};

fn flow_service(
    store: &State<'_, Arc<store::SqlStore>>,
    services: &State<'_, Arc<RunServices>>,
    vm: &State<'_, LocalCheckVmCapability>,
    app: &AppHandle,
) -> FlowService {
    let guest = if vm.0.is_some() {
        local_check_backend(app).map(|backend| Arc::new(backend) as Arc<dyn LocalCheckGuest>)
    } else {
        None
    };
    let runner = Arc::new(
        LiveFlowRunner::new(Arc::clone(services.inner()), Arc::clone(store.inner()), guest)
            .with_repository_scope(crate::ipc::dispatch::repository_scope_handle()),
    );
    FlowService::new(Arc::clone(store.inner()), runner)
}

#[tauri::command]
#[specta::specta]
pub async fn start_flow_execution(
    flow_id: String,
    version: u32,
    package: FlowPackage,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    vm: State<'_, LocalCheckVmCapability>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    let service = flow_service(&store, &services, &vm, &app);
    if let Err(error) = require_repository_available(&package.repository_path) {
        let error = IpcError::from(error);
        if error.code == IpcErrorCode::RepositoryPathUnavailable {
            return service.start(flow_id, version, package).await.map_err(IpcError::from);
        }
        return Err(error);
    }
    let repository_path = package.repository_path.clone();
    if let Err(error) =
        run_repository_operation(repository_path.clone(), GitOperationKind::Read, move || {
            require_repository_available(&repository_path)
        })
        .await
    {
        if error.code != IpcErrorCode::RepositoryPathUnavailable {
            return Err(error);
        }
    }
    service.start(flow_id, version, package).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn approve_flow_execution(
    id: String,
    expected_revision: u64,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    vm: State<'_, LocalCheckVmCapability>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    flow_service(&store, &services, &vm, &app)
        .approve(id, expected_revision)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn reject_flow_execution(
    id: String,
    expected_revision: u64,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    vm: State<'_, LocalCheckVmCapability>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    flow_service(&store, &services, &vm, &app)
        .reject(id, expected_revision)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_flow_execution(
    id: String,
    expected_revision: u64,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    vm: State<'_, LocalCheckVmCapability>,
    app: AppHandle,
) -> Result<FlowExecution, IpcError> {
    flow_service(&store, &services, &vm, &app)
        .stop(id, expected_revision)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_flow_executions(
    store: State<'_, Arc<store::SqlStore>>,
    flow_id: String,
) -> Result<Vec<FlowExecution>, IpcError> {
    reconcile_running(store.as_ref()).await?;
    store.list_flow_executions(flow_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_flow_execution(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
) -> Result<FlowExecution, IpcError> {
    reconcile_execution(store.as_ref(), id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_flow_execution_for_run(
    store: State<'_, Arc<store::SqlStore>>,
    run_id: String,
) -> Result<Option<FlowExecution>, IpcError> {
    match store.get_flow_execution_for_run(run_id).await? {
        Some(execution) => reconcile_execution(store.as_ref(), execution.id)
            .await
            .map(Some)
            .map_err(IpcError::from),
        None => Ok(None),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn list_flows(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Vec<FlowSummary>, IpcError> {
    flows::ensure_builtin(&store).await?;
    store.list_flows().await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_flow(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
) -> Result<FlowRecord, IpcError> {
    flows::ensure_builtin(&store).await?;
    store.get_flow(id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn create_flow(
    store: State<'_, Arc<store::SqlStore>>,
    definition: FlowDefinition,
) -> Result<FlowRecord, IpcError> {
    flows::validate(&definition)?;
    flows::ensure_builtin(&store).await?;
    store.create_flow(definition).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn duplicate_flow(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
    new_id: String,
    name: String,
) -> Result<FlowRecord, IpcError> {
    flows::ensure_builtin(&store).await?;
    let source = store.get_flow(id).await?;
    let mut definition = source.draft;
    definition.id = new_id;
    definition.name = name;
    flows::validate(&definition)?;
    store.create_flow(definition).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn archive_flow(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
) -> Result<FlowSummary, IpcError> {
    flows::ensure_builtin(&store).await?;
    store.set_flow_archived(id, true).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn restore_flow(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
) -> Result<FlowSummary, IpcError> {
    flows::ensure_builtin(&store).await?;
    store.set_flow_archived(id, false).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn save_flow_draft(
    store: State<'_, Arc<store::SqlStore>>,
    definition: FlowDefinition,
) -> Result<FlowRecord, IpcError> {
    flows::validate_draft(&definition)?;
    flows::ensure_builtin(&store).await?;
    store.save_flow_draft(definition).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn save_flow_version(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
) -> Result<FlowVersion, IpcError> {
    flows::ensure_builtin(&store).await?;
    let record = store.get_flow(id.clone()).await?;
    flows::validate(&record.draft)?;
    store.save_flow_version(id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn import_flow_yaml(
    store: State<'_, Arc<store::SqlStore>>,
    yaml: String,
) -> Result<FlowRecord, IpcError> {
    let definition = flows::import_yaml(&yaml)?;
    flows::ensure_builtin(&store).await?;
    store.create_flow(definition).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn export_flow_yaml(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
    version: Option<u32>,
) -> Result<String, IpcError> {
    flows::ensure_builtin(&store).await?;
    let record = store.get_flow(id).await?;
    let definition = match version {
        Some(number) => {
            &record
                .versions
                .iter()
                .find(|entry| entry.number == number)
                .ok_or(Error::Flow { reason: FlowRejection::VersionNotFound })?
                .definition
        }
        None => &record.draft,
    };
    flows::export_yaml(definition).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn validate_flow(definition: FlowDefinition) -> Result<(), IpcError> {
    flows::validate(&definition).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn parse_flow_yaml(yaml: String) -> Result<FlowDefinition, IpcError> {
    flows::import_yaml(&yaml).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn render_flow_yaml(definition: FlowDefinition) -> Result<String, IpcError> {
    flows::render_draft_yaml(&definition).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn simulate_flow(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
    choices: BTreeMap<String, String>,
) -> Result<FlowSimulation, IpcError> {
    flows::ensure_builtin(&store).await?;
    let record = store.get_flow(id.clone()).await?;
    let simulation = flows::simulate(&record.draft, choices)?;
    store.record_flow_simulation(id, simulation).await.map_err(IpcError::from)
}

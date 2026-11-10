use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowPackage, FlowRecord, FlowSimulation, FlowSummary,
    FlowVersion,
};
use tauri::{AppHandle, Manager, Runtime, State, Window};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::flow_execution::FlowNodeRunner;
use workspace_runtime::flow_live::LiveFlowRunner;
use workspace_runtime::flow_remote::{FlowOperation, FlowResult};
use workspace_runtime::flow_service::{
    FlowService, get_flow_execution_for_run as lookup_flow_execution_for_run,
    list_flow_executions as list_flow_executions_shared, reconcile_execution,
};
use workspace_runtime::flows;
use workspace_runtime::local_checks::LocalCheckGuest;

use crate::error::IpcError;
use crate::ipc::dispatch::repository_scope;
use crate::local_check_commands::local_check_backend;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::routing::{self as remote_routing, RemoteRoute};
use crate::remote_connections::service::RemoteConnectionService;

const REMOTE_FLOW_RESULT: &str = "remote flow result mismatch";

async fn remote_flow<R: Runtime>(
    repo_path: Option<&str>,
    operation: FlowOperation,
    window: &Window<R>,
) -> Result<Option<FlowResult>, IpcError> {
    match repo_path {
        Some(path) if remote_routing::is_remote(path)? => {
            let remote = window.app_handle().state::<RemoteConnectionService>();
            let windows = window.app_handle().state::<RemoteWindowRegistry>();
            let route = RemoteRoute::new(window, remote.inner(), windows.inner());
            remote_routing::flow(Some(route), path, operation).await.map(Some)
        }
        _ => Ok(None),
    }
}

fn remote_execution(result: FlowResult) -> Result<FlowExecution, IpcError> {
    match result {
        FlowResult::Execution(execution) => Ok(execution),
        _ => Err(Error::RemoteTransport { reason: REMOTE_FLOW_RESULT }.into()),
    }
}

pub fn require_execution_granted(execution: &FlowExecution) -> Result<(), Error> {
    repository_scope()
        .require_granted_repository_path(Path::new(&execution.package.repository_path))
}

async fn require_execution_id_granted(store: &store::SqlStore, id: String) -> Result<(), Error> {
    require_execution_granted(&store.get_flow_execution(id).await?)
}

pub fn retain_granted_executions(
    executions: Vec<FlowExecution>,
) -> Result<Vec<FlowExecution>, Error> {
    let mut granted = Vec::with_capacity(executions.len());
    for execution in executions {
        match require_execution_granted(&execution) {
            Ok(()) => granted.push(execution),
            Err(Error::RepositoryNotInSession { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(granted)
}

pub(crate) fn live_flow_runner<R: Runtime>(
    store: &State<'_, Arc<store::SqlStore>>,
    services: &State<'_, Arc<RunServices>>,
    app: &AppHandle<R>,
) -> Arc<dyn FlowNodeRunner> {
    let guest =
        local_check_backend(app).map(|backend| Arc::new(backend) as Arc<dyn LocalCheckGuest>);
    Arc::new(
        LiveFlowRunner::new(Arc::clone(services.inner()), Arc::clone(store.inner()), guest)
            .with_repository_scope(crate::ipc::dispatch::repository_scope_handle()),
    )
}

fn flow_service<R: Runtime>(
    store: &State<'_, Arc<store::SqlStore>>,
    services: &State<'_, Arc<RunServices>>,
    app: &AppHandle<R>,
) -> FlowService {
    FlowService::new(Arc::clone(store.inner()), live_flow_runner(store, services, app))
}

pub(crate) async fn remote_flow_definition(
    store: &store::SqlStore,
    flow_id: &str,
    version: u32,
) -> Result<Box<FlowDefinition>, Error> {
    if flow_id == flows::BUILTIN_FLOW_ID {
        flows::ensure_builtin(store).await?;
    }
    let record = store.get_flow(flow_id.to_owned()).await?;
    if record.summary.archived {
        return Err(Error::Flow { reason: FlowRejection::Checkpoint });
    }
    let selected = record
        .versions
        .into_iter()
        .find(|entry| entry.number == version)
        .ok_or(Error::Flow { reason: FlowRejection::VersionNotFound })?;
    Ok(Box::new(selected.definition))
}

#[tauri::command]
#[specta::specta]
pub async fn start_flow_execution(
    flow_id: String,
    version: u32,
    flow_package: FlowPackage,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    window: Window,
) -> Result<FlowExecution, IpcError> {
    start_flow_execution_with_window(flow_id, version, flow_package, store, services, window).await
}

pub(crate) async fn start_flow_execution_with_window<R: Runtime>(
    flow_id: String,
    version: u32,
    flow_package: FlowPackage,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    window: Window<R>,
) -> Result<FlowExecution, IpcError> {
    let definition = if remote_routing::is_remote(&flow_package.repository_path)? {
        Some(remote_flow_definition(&store, &flow_id, version).await?)
    } else {
        None
    };
    if let Some(result) = remote_flow(
        Some(&flow_package.repository_path),
        FlowOperation::Start {
            flow_id: flow_id.clone(),
            version,
            package: flow_package.clone(),
            definition,
        },
        &window,
    )
    .await?
    {
        return remote_execution(result);
    }
    start_flow_execution_with_runtime(
        flow_id,
        version,
        flow_package,
        store,
        services,
        window.app_handle().clone(),
    )
    .await
}

pub async fn start_flow_execution_with_runtime<R: Runtime>(
    flow_id: String,
    version: u32,
    package: FlowPackage,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    app: AppHandle<R>,
) -> Result<FlowExecution, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&package.repository_path))?;
    flow_service(&store, &services, &app)
        .start(flow_id, version, package)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn approve_flow_execution(
    id: String,
    expected_revision: u64,
    repo_path: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    window: Window,
) -> Result<FlowExecution, IpcError> {
    if let Some(result) = remote_flow(
        repo_path.as_deref(),
        FlowOperation::Approve { id: id.clone(), expected_revision },
        &window,
    )
    .await?
    {
        return remote_execution(result);
    }
    require_execution_id_granted(&store, id.clone()).await?;
    flow_service(&store, &services, window.app_handle())
        .approve(id, expected_revision)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn reject_flow_execution(
    id: String,
    expected_revision: u64,
    repo_path: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    window: Window,
) -> Result<FlowExecution, IpcError> {
    if let Some(result) = remote_flow(
        repo_path.as_deref(),
        FlowOperation::Reject { id: id.clone(), expected_revision },
        &window,
    )
    .await?
    {
        return remote_execution(result);
    }
    require_execution_id_granted(&store, id.clone()).await?;
    flow_service(&store, &services, window.app_handle())
        .reject(id, expected_revision)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_flow_execution(
    id: String,
    expected_revision: u64,
    repo_path: Option<String>,
    store: State<'_, Arc<store::SqlStore>>,
    services: State<'_, Arc<RunServices>>,
    window: Window,
) -> Result<FlowExecution, IpcError> {
    if let Some(result) = remote_flow(
        repo_path.as_deref(),
        FlowOperation::Stop { id: id.clone(), expected_revision },
        &window,
    )
    .await?
    {
        return remote_execution(result);
    }
    require_execution_id_granted(&store, id.clone()).await?;
    flow_service(&store, &services, window.app_handle())
        .stop(id, expected_revision)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_flow_executions(
    store: State<'_, Arc<store::SqlStore>>,
    flow_id: String,
    repo_path: Option<String>,
    window: Window,
) -> Result<Vec<FlowExecution>, IpcError> {
    let mut offset = 0;
    let mut executions = Vec::new();
    while let Some(result) = remote_flow(
        repo_path.as_deref(),
        FlowOperation::List { flow_id: flow_id.clone(), offset },
        &window,
    )
    .await?
    {
        let FlowResult::List { executions: page, next_offset } = result else {
            return Err(Error::RemoteTransport { reason: REMOTE_FLOW_RESULT }.into());
        };
        executions.extend(page);
        let Some(next) = next_offset else {
            return Ok(executions);
        };
        offset = next;
    }
    let executions = list_flow_executions_shared(store.as_ref(), flow_id).await?;
    retain_granted_executions(executions).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_flow_execution(
    store: State<'_, Arc<store::SqlStore>>,
    id: String,
    repo_path: Option<String>,
    window: Window,
) -> Result<FlowExecution, IpcError> {
    if let Some(result) =
        remote_flow(repo_path.as_deref(), FlowOperation::Get { id: id.clone() }, &window).await?
    {
        return remote_execution(result);
    }
    require_execution_id_granted(&store, id.clone()).await?;
    reconcile_execution(store.as_ref(), id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_flow_execution_for_run(
    store: State<'_, Arc<store::SqlStore>>,
    run_id: String,
    repo_path: Option<String>,
    window: Window,
) -> Result<Option<FlowExecution>, IpcError> {
    if let Some(result) =
        remote_flow(repo_path.as_deref(), FlowOperation::ForRun { run_id: run_id.clone() }, &window)
            .await?
    {
        return match result {
            FlowResult::ForRun(execution) => Ok(execution),
            _ => Err(Error::RemoteTransport { reason: REMOTE_FLOW_RESULT }.into()),
        };
    }
    if let Some(execution) = store.get_flow_execution_for_run(run_id.clone()).await? {
        require_execution_granted(&execution)?;
    }
    lookup_flow_execution_for_run(store.as_ref(), run_id).await.map_err(IpcError::from)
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
    store.save_flow_version(id, flows::validate).await.map_err(IpcError::from)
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

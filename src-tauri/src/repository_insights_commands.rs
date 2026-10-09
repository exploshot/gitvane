use std::sync::Arc;

use shared_types::repository_insights::{CouplingReport, CouplingUnavailableReason};
use tauri::State;
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::reads::{ReadOperation, ReadServices};

use crate::error::IpcError;
use crate::ipc::dispatch::run_repository_read;
use crate::ipc::route;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;

const INVALID_SELECTION: &str = "coupling selection exceeds its path limits";

#[tauri::command]
#[specta::specta]
pub async fn get_repository_coupling(
    repo_path: String,
    paths: Vec<String>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
    cache: State<'_, Arc<GraphCacheService>>,
) -> Result<CouplingReport, IpcError> {
    if paths.len() > workspace_runtime::repository_insights::COUPLING_SELECTION_LIMIT
        || paths
            .iter()
            .any(|path| !workspace_runtime::repository_insights::valid_selection_path(path))
    {
        return Err(
            shared_errors::Error::Validation { reason: INVALID_SELECTION.to_owned() }.into()
        );
    }
    let services = ReadServices {
        graph_cache: Some(Arc::clone(cache.inner())),
        graph_pages: None,
        history_index: None,
    };
    let selected = paths.clone();
    let result = run_repository_read(
        route(&window, &remote, &windows),
        repo_path,
        ReadOperation::Coupling { paths },
        services,
        None,
    )
    .await;
    match result.and_then(|result| result.coupling_report(&selected).map_err(IpcError::from)) {
        Ok(report) => Ok(report),
        Err(_) => Ok(CouplingReport::Unavailable { reason: CouplingUnavailableReason::Repository }),
    }
}

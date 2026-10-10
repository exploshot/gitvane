use std::sync::Arc;

use shared_errors::Error;
use shared_types::repository_insights::CouplingReport;
use tauri::State;
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::reads::{ReadOperation, ReadServices};

use crate::error::IpcError;
use crate::ipc::dispatch::run_repository_read;
use crate::ipc::route;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;

const INVALID_SELECTION: &str = "coupling selection exceeds its path limits";

pub fn unavailable_for_scope_refusal(
    refusal: IpcError,
    metadata: shared_errors::Result<()>,
) -> Result<CouplingReport, IpcError> {
    if metadata
        .as_ref()
        .err()
        .is_some_and(|error| shared_errors::is_repository_unavailable_code(error.code()))
    {
        Ok(coupling_unavailable())
    } else {
        Err(refusal)
    }
}

pub fn validate_coupling_read(
    result: Result<workspace_runtime::reads::ReadResult, IpcError>,
    selected: &[String],
) -> Result<CouplingReport, IpcError> {
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            if error.is_repository_unavailable() {
                return Ok(coupling_unavailable());
            }
            if let Some(source) = error.source.as_deref()
                && let Error::RepositoryNotInSession { path: Some(path) } = source
            {
                let metadata = path
                    .to_str()
                    .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.clone() })
                    .and_then(|text| git_engine::repository_metadata(text).map(|_| ()));
                return unavailable_for_scope_refusal(error, metadata);
            }
            return Err(error);
        }
    };
    result.coupling_report(selected).map_err(IpcError::from)
}

fn coupling_unavailable() -> CouplingReport {
    CouplingReport::Unavailable {
        reason: shared_types::repository_insights::CouplingUnavailableReason::Repository,
    }
}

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
    validate_coupling_read(
        run_repository_read(
            route(&window, &remote, &windows),
            repo_path,
            ReadOperation::Coupling { paths },
            services,
            None,
        )
        .await,
        &selected,
    )
}

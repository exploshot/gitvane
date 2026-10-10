use std::sync::Arc;

use shared_types::repository_insights::CouplingReport;
use tauri::State;
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::reads::{ReadOperation, ReadServices};

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::run_repository_read;
use crate::ipc::route;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;

const INVALID_SELECTION: &str = "coupling selection exceeds its path limits";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsightLoss {
    Repository,
    RemoteSession,
}

pub fn insight_loss(error: &IpcError) -> Option<InsightLoss> {
    if insight_refusal(error) {
        return None;
    }
    match error.code {
        IpcErrorCode::RepositoryPathUnavailable
        | IpcErrorCode::RepositoryNotFound
        | IpcErrorCode::WorktreeNotAWorkingTree => Some(InsightLoss::Repository),
        IpcErrorCode::Transport
        | IpcErrorCode::RemoteConnect
        | IpcErrorCode::RemoteProtocol
        | IpcErrorCode::RemoteDaemonArtifactUnavailable
        | IpcErrorCode::RemoteRequestCapacityBusy => Some(InsightLoss::RemoteSession),
        _ => None,
    }
}

pub fn insight_refusal(error: &IpcError) -> bool {
    error.refusal.is_some()
        || error.source.as_deref().is_some_and(|source| {
            matches!(
                source.class(),
                shared_errors::ErrorClass::Refused | shared_errors::ErrorClass::InvalidInput
            )
        })
}

pub fn validate_coupling_read(
    result: Result<workspace_runtime::reads::ReadResult, IpcError>,
    selected: &[String],
) -> Result<CouplingReport, IpcError> {
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            if let Some(loss) = insight_loss(&error) {
                return Ok(coupling_unavailable(loss));
            }
            return Err(error);
        }
    };
    result.coupling_report(selected).map_err(IpcError::from)
}

fn coupling_unavailable(loss: InsightLoss) -> CouplingReport {
    CouplingReport::Unavailable {
        reason: match loss {
            InsightLoss::Repository => {
                shared_types::repository_insights::CouplingUnavailableReason::Repository
            }
            InsightLoss::RemoteSession => {
                shared_types::repository_insights::CouplingUnavailableReason::RemoteSession
            }
        },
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

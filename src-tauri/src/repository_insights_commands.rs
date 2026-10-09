use std::sync::Arc;

use crate::ipc::dispatch::{self, GitOperationKind};
use shared_types::PrInsightsUnavailableReason;
use shared_types::RepositoryPrInsightsState;
use tauri::State;

use crate::error::{IpcError, IpcErrorCode};

#[tauri::command]
#[specta::specta]
pub async fn get_repository_pr_insights(
    repo_path: String,
    sql: State<'_, Arc<store::SqlStore>>,
    cache: State<'_, Arc<store::StoreHandle>>,
) -> Result<RepositoryPrInsightsState, IpcError> {
    if let Err(error) =
        dispatch::run_repository_operation(repo_path.clone(), GitOperationKind::Read, || Ok(()))
            .await
    {
        return admission_failure(error);
    }
    workspace_runtime::pr_flow_insights::load(
        std::path::Path::new(&repo_path),
        sql.inner(),
        cache.inner(),
    )
    .await
    .map_err(IpcError::from)
}

pub fn admission_failure(error: IpcError) -> Result<RepositoryPrInsightsState, IpcError> {
    match error.code {
        IpcErrorCode::RepositoryNotFound | IpcErrorCode::RepositoryPathUnavailable => {
            Ok(RepositoryPrInsightsState::Unavailable {
                reason: PrInsightsUnavailableReason::Repository,
            })
        }
        IpcErrorCode::RepositoryNotInSession => Ok(RepositoryPrInsightsState::Unavailable {
            reason: PrInsightsUnavailableReason::RemoteSession,
        }),
        _ => Err(error),
    }
}

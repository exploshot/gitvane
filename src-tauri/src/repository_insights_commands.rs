use std::sync::Arc;

use crate::ipc::dispatch::{self, GitOperationKind};
use shared_types::PrInsightsUnavailableReason;
use shared_types::RepositoryPrInsightsState;
use tauri::State;

#[tauri::command]
#[specta::specta]
pub async fn get_repository_pr_insights(
    repo_path: String,
    sql: State<'_, Arc<store::SqlStore>>,
    cache: State<'_, Arc<store::StoreHandle>>,
) -> RepositoryPrInsightsState {
    if dispatch::run_repository_operation(repo_path.clone(), GitOperationKind::Read, || Ok(()))
        .await
        .is_err()
    {
        return RepositoryPrInsightsState::Unavailable {
            reason: PrInsightsUnavailableReason::Repository,
        };
    }
    workspace_runtime::pr_flow_insights::load(
        std::path::Path::new(&repo_path),
        sql.inner(),
        cache.inner(),
    )
    .await
}

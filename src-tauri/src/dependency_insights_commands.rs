use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};
use shared_types::{
    AdvisoryCorpusStatus, DependencyAnalysisScope, DependencyComparison, DependencyInsight,
    DependencyInsightReport, Ecosystem, SyncAdvisoryCorpusRequest,
};
#[path = "ipc/dependency_insights.rs"]
pub mod implementation;
use implementation::*;

#[tauri::command]
#[specta::specta]
pub async fn analyze_dependencies(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<DependencyInsightReport, IpcError> {
    let request = begin_request(&repo_path, ANALYSIS_LANE)?;
    dispatch::run_repository_identity_operation(repo_path.clone(), GitOperationKind::Read, |_| {
        Ok(())
    })
    .await?;
    analyze_dependencies_impl(repo_path, scope, request).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_dependency_insight(
    repo_path: String,
    scope: DependencyAnalysisScope,
    ecosystem: Ecosystem,
    name: String,
) -> Result<DependencyInsight, IpcError> {
    let request = begin_request(&repo_path, INSIGHT_LANE)?;
    dispatch::run_repository_identity_operation(repo_path.clone(), GitOperationKind::Read, |_| {
        Ok(())
    })
    .await?;
    get_dependency_insight_impl(repo_path, scope, ecosystem, name, request).await
}

#[tauri::command]
#[specta::specta]
pub async fn compare_dependencies(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<DependencyComparison, IpcError> {
    let request = begin_request(&repo_path, COMPARISON_LANE)?;
    dispatch::run_repository_identity_operation(repo_path.clone(), GitOperationKind::Read, |_| {
        Ok(())
    })
    .await?;
    compare_dependencies_impl(repo_path, scope, request).await
}

#[tauri::command]
#[specta::specta]
pub async fn get_advisory_corpus_status() -> Result<AdvisoryCorpusStatus, IpcError> {
    get_advisory_corpus_status_impl().await
}

#[tauri::command]
#[specta::specta]
pub async fn sync_advisory_corpus(
    request: SyncAdvisoryCorpusRequest,
) -> Result<AdvisoryCorpusStatus, IpcError> {
    sync_advisory_corpus_impl(request).await
}

#[tauri::command]
#[specta::specta]
pub async fn scan_dependencies_online(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<DependencyInsightReport, IpcError> {
    let request = begin_request(&repo_path, ONLINE_LANE)?;
    dispatch::run_repository_identity_operation(repo_path.clone(), GitOperationKind::Read, |_| {
        Ok(())
    })
    .await?;
    scan_dependencies_online_impl(repo_path, scope, request).await
}

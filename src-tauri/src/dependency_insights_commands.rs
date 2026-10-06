use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};
use crate::provider_commands::ProviderService;
use crate::review_repository::ReviewRepositoryService;
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, DependencyAnalysisScope, DependencyComparison,
    DependencyInsight, DependencyInsightReport, DependencyInsightSelector,
    DependencyRepositoryTarget, SyncAdvisoryCorpusRequest,
};
use std::sync::Arc;
use tauri::State;
#[path = "ipc/dependency_insights.rs"]
pub mod implementation;
use implementation::*;

const DEPENDENCY_REPOSITORY_TARGET_INVALID: &str =
    "Dependency repository target must select exactly one source";

async fn repository_access(
    target: DependencyRepositoryTarget,
    scope: &DependencyAnalysisScope,
    store: &store::SqlStore,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<DependencyRepositoryAccess, IpcError> {
    match (target.repo_path, target.review) {
        (Some(repo_path), None) => Ok(DependencyRepositoryAccess::Local(repo_path)),
        (None, Some(review)) => {
            let repository = crate::review_analysis_commands::dependency_repository(
                &review, scope, store, provider, service,
            )
            .await?;
            Ok(DependencyRepositoryAccess::Review { repository, review })
        }
        _ => Err(IpcError::from(shared_errors::Error::Validation {
            reason: DEPENDENCY_REPOSITORY_TARGET_INVALID.to_owned(),
        })),
    }
}

async fn revalidate_repository_access(
    repository: &DependencyRepositoryAccess,
    scope: &DependencyAnalysisScope,
    store: &store::SqlStore,
    provider: &ProviderService,
    service: &ReviewRepositoryService,
) -> Result<(), IpcError> {
    let DependencyRepositoryAccess::Review { repository, review } = repository else {
        return Ok(());
    };
    let current = crate::review_analysis_commands::dependency_repository(
        review, scope, store, provider, service,
    )
    .await?;
    if repository.same_identity(&current) {
        Ok(())
    } else {
        Err(IpcError::from(shared_errors::Error::ReviewRepository {
            reason: shared_errors::ReviewRepositoryRejection::IdentityMismatch,
        }))
    }
}

#[tauri::command]
#[specta::specta]
pub async fn analyze_dependencies(
    target: DependencyRepositoryTarget,
    scope: DependencyAnalysisScope,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<DependencyInsightReport, IpcError> {
    let request = begin_request(&scope)?;
    if let Some(repo_path) = target.repo_path.clone() {
        dispatch::run_repository_operation(repo_path, GitOperationKind::Read, || Ok(())).await?;
    }
    let repository = repository_access(target, &scope, store.inner(), &provider, &service).await?;
    let result = analyze_dependencies_impl(repository.clone(), scope.clone(), request).await?;
    revalidate_repository_access(&repository, &scope, store.inner(), &provider, &service).await?;
    Ok(result)
}

#[tauri::command]
#[specta::specta]
pub async fn get_dependency_insight(
    target: DependencyRepositoryTarget,
    scope: DependencyAnalysisScope,
    selector: DependencyInsightSelector,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<DependencyInsight, IpcError> {
    let request = begin_request(&scope)?;
    if let Some(repo_path) = target.repo_path.clone() {
        dispatch::run_repository_operation(repo_path, GitOperationKind::Read, || Ok(())).await?;
    }
    let repository = repository_access(target, &scope, store.inner(), &provider, &service).await?;
    let result =
        get_dependency_insight_impl(repository.clone(), scope.clone(), selector, request).await?;
    revalidate_repository_access(&repository, &scope, store.inner(), &provider, &service).await?;
    Ok(result)
}

#[tauri::command]
#[specta::specta]
pub async fn compare_dependencies(
    target: DependencyRepositoryTarget,
    scope: DependencyAnalysisScope,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<DependencyComparison, IpcError> {
    let request = begin_request(&scope)?;
    if let Some(repo_path) = target.repo_path.clone() {
        dispatch::run_repository_operation(repo_path, GitOperationKind::Read, || Ok(())).await?;
    }
    let repository = repository_access(target, &scope, store.inner(), &provider, &service).await?;
    let result = compare_dependencies_impl(repository.clone(), scope.clone(), request).await?;
    revalidate_repository_access(&repository, &scope, store.inner(), &provider, &service).await?;
    Ok(result)
}

#[tauri::command]
#[specta::specta]
pub async fn get_advisory_corpus_status() -> Result<AdvisoryCorpusStatus, IpcError> {
    get_advisory_corpus_status_impl().await
}

#[tauri::command]
#[specta::specta]
pub fn get_scheduled_advisory_corpus_status(
    status: State<'_, Arc<implementation::AdvisorySchedulerStatus>>,
) -> Result<Option<implementation::ScheduledCorpusSnapshot>, IpcError> {
    status.latest().map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_advisory_corpus(
    request: SyncAdvisoryCorpusRequest,
) -> Result<AdvisoryCorpusSyncOutcome, IpcError> {
    sync_advisory_corpus_impl(request).await
}

#[tauri::command]
#[specta::specta]
pub async fn scan_dependencies_online(
    target: DependencyRepositoryTarget,
    scope: DependencyAnalysisScope,
    visible: Vec<DependencyInsightSelector>,
    store: State<'_, Arc<store::SqlStore>>,
    provider: State<'_, Arc<ProviderService>>,
    service: State<'_, Arc<ReviewRepositoryService>>,
) -> Result<DependencyInsightReport, IpcError> {
    let request = begin_online_scan(&scope)?;
    if let Some(repo_path) = target.repo_path.clone() {
        dispatch::run_repository_operation(repo_path, GitOperationKind::Read, || Ok(())).await?;
    }
    let repository = repository_access(target, &scope, store.inner(), &provider, &service).await?;
    let result =
        scan_dependencies_online_impl(repository.clone(), scope.clone(), visible, request).await?;
    revalidate_repository_access(&repository, &scope, store.inner(), &provider, &service).await?;
    Ok(result)
}

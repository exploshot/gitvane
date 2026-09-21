use shared_errors::DependencyInsightsRejection;
use shared_types::{
    AdvisoryCorpusStatus, AdvisorySourceKind, DependencyAnalysisScope, DependencyComparison,
    DependencyInsight, DependencyInsightReport, Ecosystem, SyncAdvisoryCorpusRequest,
};

use crate::error::IpcError;
use crate::ipc::dispatch::{self, GitOperationKind};

fn refused<T>(reason: DependencyInsightsRejection) -> shared_errors::Result<T> {
    Err(shared_errors::Error::DependencyInsights { reason })
}

#[tauri::command]
#[specta::specta]
pub async fn analyze_dependencies(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<DependencyInsightReport, IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| -> shared_errors::Result<DependencyInsightReport> {
            scope.validated(shared_types::DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
            refused(DependencyInsightsRejection::CorpusAbsent)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_dependency_insight(
    repo_path: String,
    scope: DependencyAnalysisScope,
    ecosystem: Ecosystem,
    name: String,
) -> Result<DependencyInsight, IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| -> shared_errors::Result<DependencyInsight> {
            scope.validated(shared_types::DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
            let _ = ecosystem;
            if name.len() > shared_types::MAX_DEPENDENCY_NAME_BYTES {
                return refused(DependencyInsightsRejection::DependencyNameTooLong {
                    length: name.len(),
                    limit: shared_types::MAX_DEPENDENCY_NAME_BYTES,
                });
            }
            refused(DependencyInsightsRejection::CorpusAbsent)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn compare_dependencies(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<DependencyComparison, IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| -> shared_errors::Result<DependencyComparison> {
            scope.validated(shared_types::DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
            refused(DependencyInsightsRejection::CorpusAbsent)
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_advisory_corpus_status() -> Result<AdvisoryCorpusStatus, IpcError> {
    let outcome: shared_errors::Result<AdvisoryCorpusStatus> =
        refused(DependencyInsightsRejection::CorpusAbsent);
    outcome.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_advisory_corpus(
    request: SyncAdvisoryCorpusRequest,
) -> Result<AdvisoryCorpusStatus, IpcError> {
    let outcome: shared_errors::Result<AdvisoryCorpusStatus> =
        if request.budget_bytes > shared_types::MAX_ADVISORY_CORPUS_BYTES {
            refused(DependencyInsightsRejection::CorpusBudgetOutOfRange {
                bytes: request.budget_bytes,
                minimum: shared_types::MIN_ADVISORY_CORPUS_BYTES,
                maximum: shared_types::MAX_ADVISORY_CORPUS_BYTES,
            })
        } else {
            refused(DependencyInsightsRejection::AdvisorySourceUnconfigured {
                advisory_source: AdvisorySourceKind::OsvBulkExport.name().to_owned(),
            })
        };
    outcome.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn scan_dependencies_online(
    repo_path: String,
    scope: DependencyAnalysisScope,
) -> Result<DependencyInsightReport, IpcError> {
    dispatch::run_repository_identity_operation(
        repo_path,
        GitOperationKind::Read,
        move |_identity_path| -> shared_errors::Result<DependencyInsightReport> {
            scope.validated(shared_types::DEPENDENCY_INSIGHTS_SCHEMA_VERSION)?;
            refused(DependencyInsightsRejection::OnlineScanDisabled)
        },
    )
    .await
}

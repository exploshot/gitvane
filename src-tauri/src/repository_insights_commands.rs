use std::sync::Arc;

use crate::ipc::dispatch::{self, GitOperationKind, run_repository_read};
use shared_types::PrInsightsUnavailableReason;
use shared_types::RepositoryPrInsightsState;
use tauri::State;

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::route;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;
use shared_errors::{Error, InsightUnavailability};
use shared_types::repository_insights::CouplingReport;
use shared_types::repository_insights::{ActivityUnavailableReason, RepositoryActivity};
use shared_types::repository_insights::{INSIGHT_REMOTE_SESSION_REASON, INSIGHT_REPOSITORY_REASON};
use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::reads::{ReadOperation, ReadServices};

const PR_INSIGHTS_RESULT_MISMATCH: &str = "remote result mismatch";

pub fn unavailable_for_scope_refusal(
    refusal: IpcError,
    metadata: shared_errors::Result<()>,
) -> Result<CouplingReport, IpcError> {
    if metadata
        .as_ref()
        .err()
        .is_some_and(|error| shared_errors::is_repository_unavailable_code(error.code()))
    {
        Ok(coupling_unavailable(InsightUnavailability::Repository))
    } else {
        Err(refusal)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_repository_pr_insights(
    repo_path: String,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
    sql: State<'_, Arc<store::SqlStore>>,
    cache: State<'_, Arc<store::StoreHandle>>,
) -> Result<RepositoryPrInsightsState, IpcError> {
    repository_pr_insights_command(
        repo_path,
        window,
        remote.inner(),
        windows.inner(),
        sql.inner(),
        cache.inner(),
    )
    .await
}

pub async fn repository_pr_insights_command<R: tauri::Runtime>(
    repo_path: String,
    window: tauri::Window<R>,
    remote: &RemoteConnectionService,
    windows: &RemoteWindowRegistry,
    sql: &Arc<store::SqlStore>,
    cache: &Arc<store::StoreHandle>,
) -> Result<RepositoryPrInsightsState, IpcError> {
    repository_pr_insights_state(
        &repo_path,
        crate::remote_connections::routing::RemoteRoute::new(&window, remote, windows),
        sql,
        cache,
    )
    .await
}

pub async fn repository_pr_insights_state(
    repo_path: &str,
    route: crate::remote_connections::routing::RemoteRoute<'_>,
    sql: &Arc<store::SqlStore>,
    cache: &Arc<store::StoreHandle>,
) -> Result<RepositoryPrInsightsState, IpcError> {
    if crate::remote_connections::routing::is_remote(repo_path)? {
        return match run_repository_read(
            Some(route),
            repo_path.to_owned(),
            ReadOperation::Remotes {},
            ReadServices::default(),
            None,
        )
        .await
        {
            Ok(workspace_runtime::reads::ReadResult::Remotes(_)) => {
                Ok(RepositoryPrInsightsState::Unavailable {
                    reason: PrInsightsUnavailableReason::SyncedData,
                })
            }
            Ok(_) => Err(shared_errors::Error::Validation {
                reason: PR_INSIGHTS_RESULT_MISMATCH.to_owned(),
            }
            .into()),
            Err(error) => admission_failure(error),
        };
    }
    let sql = Arc::clone(sql);
    let cache = Arc::clone(cache);
    match dispatch::run_repository_identity_operation(
        repo_path.to_owned(),
        GitOperationKind::Read,
        move |canonical| {
            gitvane_core::stack_journal::block_on(
                workspace_runtime::pr_flow_insights::load_by_repository_identity(
                    &canonical,
                    sql.as_ref(),
                    cache.as_ref(),
                ),
            )
        },
    )
    .await
    {
        Ok(state) => Ok(state),
        Err(error) => admission_failure(error),
    }
}

pub fn admission_failure(error: IpcError) -> Result<RepositoryPrInsightsState, IpcError> {
    let reason = match insight_unavailability(&error) {
        Some(InsightUnavailability::Repository) => PrInsightsUnavailableReason::Repository,
        Some(InsightUnavailability::RemoteSession) => PrInsightsUnavailableReason::RemoteSession,
        None => return Err(error),
    };
    Ok(RepositoryPrInsightsState::Unavailable { reason })
}

pub(crate) fn insight_unavailability(error: &IpcError) -> Option<InsightUnavailability> {
    if let Some(source) = &error.source {
        return InsightUnavailability::from_error(source);
    }
    match error.code {
        IpcErrorCode::RepositoryNotFound | IpcErrorCode::RepositoryPathUnavailable => {
            Some(InsightUnavailability::Repository)
        }
        IpcErrorCode::RemotePeerClosed | IpcErrorCode::RemoteSessionUnavailable => {
            Some(InsightUnavailability::RemoteSession)
        }
        _ => None,
    }
}
const INVALID_SELECTION: &str = "coupling selection exceeds its path limits";

pub fn unavailable_activity_read(
    result: Result<RepositoryActivity, IpcError>,
) -> Result<RepositoryActivity, IpcError> {
    match result {
        Ok(activity) => Ok(activity),
        Err(error) => {
            let reason = match insight_unavailability(&error) {
                Some(InsightUnavailability::Repository) => ActivityUnavailableReason::Repository,
                Some(InsightUnavailability::RemoteSession) => {
                    ActivityUnavailableReason::RemoteSession
                }
                None => return Err(error),
            };
            Ok(RepositoryActivity::Unavailable { reason })
        }
    }
}

pub fn unavailable_hotspots_read(
    result: Result<FileHotspots, IpcError>,
) -> Result<FileHotspots, IpcError> {
    match result {
        Ok(hotspots) => Ok(hotspots),
        Err(error) => {
            let reason = match insight_unavailability(&error) {
                Some(InsightUnavailability::Repository) => INSIGHT_REPOSITORY_REASON,
                Some(InsightUnavailability::RemoteSession) => INSIGHT_REMOTE_SESSION_REASON,
                None => return Err(error),
            };
            Ok(FileHotspots::Unavailable { reason: reason.to_owned() })
        }
    }
}

pub fn validate_coupling_read(
    result: Result<workspace_runtime::reads::ReadResult, IpcError>,
    selected: &[String],
) -> Result<CouplingReport, IpcError> {
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            if let Some(reason) = insight_unavailability(&error) {
                return Ok(coupling_unavailable(reason));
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

fn coupling_unavailable(unavailability: InsightUnavailability) -> CouplingReport {
    CouplingReport::Unavailable {
        reason: match unavailability {
            InsightUnavailability::Repository => {
                shared_types::repository_insights::CouplingUnavailableReason::Repository
            }
            InsightUnavailability::RemoteSession => {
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

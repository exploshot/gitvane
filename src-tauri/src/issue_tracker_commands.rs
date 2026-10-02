use std::sync::Arc;

use shared_errors::Error;
use shared_types::{
    RepositoryTrackerBinding, RepositoryTrackerBindingsOutcome, TrackerConnection,
    TrackerIssueListOutcome, TrackerIssueOutcome,
};
use tauri::State;

use crate::error::IpcError;
use crate::ipc::dispatch::{
    GitOperationKind, run_repository_operation, run_repository_workdir_operation,
};

pub type TrackerService = gitvane_core::issue_trackers::TrackerService;

const ISSUE_BROWSER_FAILED: &str = "could not open the issue in your browser";
const ISSUE_TRACKER_REPOSITORY_PATH_INVALID: &str =
    "issue tracker repository path is not valid UTF-8";

#[derive(Debug, serde::Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TrackerConnectOutcome {
    Connected {
        connection: TrackerConnection,
    },
    Partial {
        connection: TrackerConnection,
        credentials: TrackerCredentialState,
        #[serde(rename = "metadataError")]
        metadata_error: Box<IpcError>,
        #[serde(rename = "cleanupError")]
        cleanup_error: Option<Box<IpcError>>,
    },
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum TrackerCredentialState {
    Saved,
    CleanupUncertain,
}

impl From<gitvane_core::issue_trackers::TrackerPersistence> for TrackerConnectOutcome {
    fn from(outcome: gitvane_core::issue_trackers::TrackerPersistence) -> Self {
        match outcome {
            gitvane_core::issue_trackers::TrackerPersistence::Connected(connection) => {
                Self::Connected { connection }
            }
            gitvane_core::issue_trackers::TrackerPersistence::Partial {
                connection,
                previously_configured,
                metadata_error,
                cleanup_error,
            } => Self::Partial {
                connection,
                credentials: if previously_configured {
                    TrackerCredentialState::Saved
                } else {
                    TrackerCredentialState::CleanupUncertain
                },
                metadata_error: Box::new(IpcError::from(*metadata_error)),
                cleanup_error: cleanup_error.map(|error| Box::new(IpcError::from(*error))),
            },
        }
    }
}

pub fn persist_connected_tracker(
    connection: TrackerConnection,
    previously_configured: bool,
    persist: impl FnOnce() -> Result<(), Error>,
    cleanup: impl FnOnce() -> Result<(), Error>,
) -> Result<TrackerConnectOutcome, IpcError> {
    gitvane_core::issue_trackers::persist_connected_tracker(
        connection,
        previously_configured,
        persist,
        cleanup,
    )
    .map(TrackerConnectOutcome::from)
    .map_err(IpcError::from)
}

async fn admitted_bindings(
    store: Arc<store::SqlStore>,
    repo_path: String,
) -> Result<Vec<RepositoryTrackerBinding>, IpcError> {
    run_repository_workdir_operation(repo_path, GitOperationKind::Read, move |canonical| {
        let canonical = canonical.into_os_string().into_string().map_err(|_| {
            Error::Validation { reason: ISSUE_TRACKER_REPOSITORY_PATH_INVALID.to_owned() }
        })?;
        gitvane_core::issue_trackers::get_bindings_impl(&store, &canonical)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_issue_tracker_connections(
    service: State<'_, Arc<TrackerService>>,
) -> Result<Vec<TrackerConnection>, IpcError> {
    gitvane_core::issue_trackers::list_connections_impl(&service).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn connect_issue_tracker(
    connection: TrackerConnection,
    access_token: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<TrackerConnectOutcome, IpcError> {
    gitvane_core::issue_trackers::connect_impl(&service, connection, access_token)
        .await
        .map(TrackerConnectOutcome::from)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn disconnect_issue_tracker(
    connection: TrackerConnection,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    gitvane_core::issue_trackers::disconnect_impl(&service, connection)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_issue_tracker_bindings(
    repo_path: String,
    refresh: bool,
    service: State<'_, Arc<TrackerService>>,
) -> Result<RepositoryTrackerBindingsOutcome, IpcError> {
    let candidates = admitted_bindings(service.store(), repo_path.clone()).await?;
    if refresh {
        service.refresh_project_lists(&candidates).await;
    }
    let verified = service
        .verify_detected_bindings(&repo_path, candidates, !refresh)
        .await
        .map_err(IpcError::from)?;
    Ok(verified)
}

#[tauri::command]
#[specta::specta]
pub async fn put_issue_tracker_binding(
    binding: RepositoryTrackerBinding,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    gitvane_core::issue_trackers::put_binding_admitted(
        &service,
        binding,
        |store, binding| async move {
            let repo_path = binding.repository_path.clone();
            run_repository_operation(repo_path, GitOperationKind::Read, move || {
                gitvane_core::issue_trackers::put_binding_impl(&store, &binding)
            })
            .await
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_issue_tracker_binding(
    repo_path: String,
    connection_id: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    gitvane_core::issue_trackers::remove_binding_admitted(
        &service,
        repo_path,
        connection_id,
        |store, repo_path, connection_id| async move {
            run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
                gitvane_core::issue_trackers::remove_binding_impl(
                    &store,
                    &repo_path,
                    &connection_id,
                )
            })
            .await
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_issue_tracker_preview(
    repo_path: String,
    connection_id: String,
    issue_id: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<TrackerIssueOutcome, IpcError> {
    gitvane_core::issue_trackers::preview_admitted(
        &service,
        repo_path,
        connection_id,
        issue_id,
        admitted_bindings,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_assigned_issue_tracker_issues(
    repo_path: String,
    connection_id: String,
    project_key: String,
    offset: u32,
    service: State<'_, Arc<TrackerService>>,
) -> Result<TrackerIssueListOutcome, IpcError> {
    gitvane_core::issue_trackers::list_assigned_admitted(
        &service,
        repo_path,
        connection_id,
        project_key,
        offset,
        admitted_bindings,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_open_issue_tracker_issues(
    repo_path: String,
    connection_id: String,
    project_key: String,
    offset: u32,
    service: State<'_, Arc<TrackerService>>,
) -> Result<TrackerIssueListOutcome, IpcError> {
    gitvane_core::issue_trackers::list_open_admitted(
        &service,
        repo_path,
        connection_id,
        project_key,
        offset,
        admitted_bindings,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn open_issue_tracker_issue(
    repo_path: String,
    connection_id: String,
    issue_id: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    gitvane_core::issue_trackers::open_issue_admitted(
        &service,
        repo_path,
        connection_id,
        issue_id,
        admitted_bindings,
        |url| {
            tauri_plugin_opener::open_url(url, None::<&str>)
                .map_err(|_| Error::Ipc { detail: ISSUE_BROWSER_FAILED.to_owned() })?;
            Ok(())
        },
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_issue_tracker_asset(
    repo_path: String,
    connection_id: String,
    issue_id: String,
    asset_id: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<Vec<u8>, IpcError> {
    gitvane_core::issue_trackers::asset_admitted(
        &service,
        repo_path,
        connection_id,
        issue_id,
        asset_id,
        admitted_bindings,
    )
    .await
}

use std::path::Path;
use std::sync::Arc;

use providers::contract::auth::ApiToken;
use providers::issue_tracker::{
    self, PreviewCache, TrackerAssets, TrackerClient, ValidatedTrackerConnection,
};
use shared_errors::Error;
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerIssueOutcome};
use tauri::State;
use tokio::sync::Mutex;

use crate::error::IpcError;
use crate::ipc::dispatch::{run_repository_operation, GitOperationKind};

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

pub fn persist_connected_tracker(
    connection: TrackerConnection,
    previously_configured: bool,
    persist: impl FnOnce() -> Result<(), Error>,
    cleanup: impl FnOnce() -> Result<(), Error>,
) -> Result<TrackerConnectOutcome, IpcError> {
    match persist() {
        Ok(()) => Ok(TrackerConnectOutcome::Connected { connection }),
        Err(metadata_error) if previously_configured => Ok(TrackerConnectOutcome::Partial {
            connection,
            credentials: TrackerCredentialState::Saved,
            metadata_error: Box::new(metadata_error.into()),
            cleanup_error: None,
        }),
        Err(metadata_error) => match cleanup() {
            Ok(()) => Err(metadata_error.into()),
            Err(cleanup_error) => Ok(TrackerConnectOutcome::Partial {
                connection,
                credentials: TrackerCredentialState::CleanupUncertain,
                metadata_error: Box::new(metadata_error.into()),
                cleanup_error: Some(Box::new(cleanup_error.into())),
            }),
        },
    }
}

pub struct TrackerService {
    store: Arc<store::SqlStore>,
    edits: Mutex<()>,
    cache: PreviewCache,
    assets: Arc<TrackerAssets>,
}

impl TrackerService {
    pub fn new(store: Arc<store::SqlStore>) -> Self {
        Self {
            store,
            edits: Mutex::new(()),
            cache: PreviewCache::default(),
            assets: Arc::new(TrackerAssets::default()),
        }
    }

    fn invalidate_connection(&self, connection_id: &str) -> Result<(), IpcError> {
        self.cache.invalidate_connection(connection_id)?;
        self.assets.invalidate_connection(connection_id)?;
        Ok(())
    }

    fn client(&self, connection: &TrackerConnection) -> Result<Option<TrackerClient>, IpcError> {
        Ok(TrackerClient::from_keychain(connection)?
            .map(|client| client.with_assets(Arc::clone(&self.assets)))
            .transpose()?)
    }

    async fn connection_for_prefix(
        &self,
        bindings: &[RepositoryTrackerBinding],
        connection_id: &str,
        prefix: &str,
    ) -> Result<TrackerConnection, IpcError> {
        if !bindings.iter().any(|binding| {
            binding.connection_id == connection_id
                && binding.prefixes.iter().any(|key| key == prefix)
        }) {
            return Err(invalid("issue prefix is not configured for this repository").into());
        }
        let store = Arc::clone(&self.store);
        let connection_id = connection_id.to_owned();
        blocking_store(move || store::get_tracker_connection(&store, &connection_id))
            .await?
            .ok_or_else(|| invalid("issue tracker connection is not configured").into())
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

async fn blocking_store<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, IpcError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::Ipc { detail: "issue tracker storage task failed".to_owned() })?
        .map_err(IpcError::from)
}

fn issue_prefix(issue_id: &str) -> Result<&str, IpcError> {
    issue_tracker::validate_issue_id(issue_id)?;
    let (prefix, _) = issue_id.split_once('-').ok_or_else(|| invalid("invalid issue key"))?;
    Ok(prefix)
}

#[tauri::command]
#[specta::specta]
pub async fn list_issue_tracker_connections(
    service: State<'_, Arc<TrackerService>>,
) -> Result<Vec<TrackerConnection>, IpcError> {
    let _edit = service.edits.lock().await;
    let store = Arc::clone(&service.store);
    blocking_store(move || store::list_tracker_connections(&store)).await
}

#[tauri::command]
#[specta::specta]
pub async fn connect_issue_tracker(
    connection: TrackerConnection,
    access_token: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<TrackerConnectOutcome, IpcError> {
    let _edit = service.edits.lock().await;
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    store::validate_tracker_connection(&canonical)?;
    let store = Arc::clone(&service.store);
    let connection_id = canonical.connection_id.clone();
    let previous =
        blocking_store(move || store::get_tracker_connection(&store, &connection_id)).await?;
    if previous.as_ref().is_some_and(|old| old.base_url != canonical.base_url) {
        return Err(invalid("remove the connection before changing its base URL").into());
    }
    service.invalidate_connection(&canonical.connection_id)?;
    let token = ApiToken::from_secret(access_token.into_bytes())?;
    issue_tracker::connect(&canonical, token).await?;
    let store = Arc::clone(&service.store);
    let saved = canonical.clone();
    match blocking_store(move || store::put_tracker_connection(&store, &saved)).await {
        Ok(()) => Ok(TrackerConnectOutcome::Connected { connection: canonical }),
        Err(metadata_error) if previous.is_some() => Ok(TrackerConnectOutcome::Partial {
            connection: canonical,
            credentials: TrackerCredentialState::Saved,
            metadata_error: Box::new(metadata_error),
            cleanup_error: None,
        }),
        Err(metadata_error) => match issue_tracker::disconnect(&canonical) {
            Ok(()) => Err(metadata_error),
            Err(cleanup_error) => Ok(TrackerConnectOutcome::Partial {
                connection: canonical,
                credentials: TrackerCredentialState::CleanupUncertain,
                metadata_error: Box::new(metadata_error),
                cleanup_error: Some(Box::new(cleanup_error.into())),
            }),
        },
    }
}

#[tauri::command]
#[specta::specta]
pub async fn disconnect_issue_tracker(
    connection: TrackerConnection,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    let _edit = service.edits.lock().await;
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    let store = Arc::clone(&service.store);
    let connection_id = canonical.connection_id.clone();
    let previous =
        blocking_store(move || store::get_tracker_connection(&store, &connection_id)).await?;
    if previous.as_ref().is_some_and(|old| old.base_url != canonical.base_url) {
        return Err(invalid("issue tracker connection origin does not match").into());
    }
    service.invalidate_connection(&canonical.connection_id)?;
    issue_tracker::disconnect(&canonical)?;
    if previous.is_some() {
        let store = Arc::clone(&service.store);
        let connection_id = canonical.connection_id.clone();
        blocking_store(move || store::remove_tracker_connection(&store, &connection_id)).await?;
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_issue_tracker_bindings(
    repo_path: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<Vec<RepositoryTrackerBinding>, IpcError> {
    let store = Arc::clone(&service.store);
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        store::get_repository_tracker_bindings(&store, Path::new(&repo_path))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn put_issue_tracker_binding(
    binding: RepositoryTrackerBinding,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    let _edit = service.edits.lock().await;
    service.invalidate_connection(&binding.connection_id)?;
    let store = Arc::clone(&service.store);
    run_repository_operation(binding.repository_path.clone(), GitOperationKind::Read, move || {
        store::put_repository_tracker_binding(&store, &binding)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn remove_issue_tracker_binding(
    repo_path: String,
    connection_id: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    let _edit = service.edits.lock().await;
    service.invalidate_connection(&connection_id)?;
    let store = Arc::clone(&service.store);
    run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        store::remove_repository_tracker_binding(&store, Path::new(&repo_path), &connection_id)
    })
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
    let prefix = issue_prefix(&issue_id)?;
    let (client, generation) = {
        let _edit = service.edits.lock().await;
        let store = Arc::clone(&service.store);
        let bindings =
            run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
                store::get_repository_tracker_bindings(&store, Path::new(&repo_path))
            })
            .await?;
        let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
        (service.client(&connection)?, service.cache.snapshot(&connection_id)?)
    };
    match client {
        Some(client) => service
            .cache
            .lookup(Arc::new(client), &issue_id, generation)
            .await
            .map_err(|error| IpcError::from(error.as_ref())),
        None => Ok(TrackerIssueOutcome::SignInRequired { connection_id, issue_id }),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn open_issue_tracker_issue(
    repo_path: String,
    connection_id: String,
    issue_id: String,
    service: State<'_, Arc<TrackerService>>,
) -> Result<(), IpcError> {
    let prefix = issue_prefix(&issue_id)?;
    let _edit = service.edits.lock().await;
    let store = Arc::clone(&service.store);
    let bindings = run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
        store::get_repository_tracker_bindings(&store, Path::new(&repo_path))
    })
    .await?;
    let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
    let url = ValidatedTrackerConnection::new(&connection)?.issue_url(&issue_id)?;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|_| Error::Ipc {
        detail: "could not open the issue in your browser".to_owned(),
    })?;
    Ok(())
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
    let prefix = issue_prefix(&issue_id)?;
    let client = {
        let _edit = service.edits.lock().await;
        let store = Arc::clone(&service.store);
        let bindings =
            run_repository_operation(repo_path.clone(), GitOperationKind::Read, move || {
                store::get_repository_tracker_bindings(&store, Path::new(&repo_path))
            })
            .await?;
        let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
        service.client(&connection)?.ok_or_else(|| Error::Provider {
            provider: "YouTrack".to_owned(),
            detail: "sign in to view issue images".to_owned(),
        })?
    };
    Ok(client.asset(&issue_id, &asset_id).await?)
}

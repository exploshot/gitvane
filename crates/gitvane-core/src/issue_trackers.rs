use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use providers::contract::auth::ApiToken;
use providers::issue_tracker::{
    self, PreviewCache, TrackerAssets, TrackerClient, ValidatedTrackerConnection,
};
use shared_errors::Error;
use shared_types::{RepositoryTrackerBinding, TrackerConnection, TrackerIssueOutcome};
use tokio::sync::Mutex;

const PREFIX_NOT_CONFIGURED: &str = "issue prefix is not configured for this repository";
const CONNECTION_NOT_CONFIGURED: &str = "issue tracker connection is not configured";
const STORAGE_TASK_FAILED: &str = "issue tracker storage task failed";
const INVALID_ISSUE_KEY: &str = "invalid issue key";
const CONNECTION_ORIGIN_CHANGED: &str = "remove the connection before changing its base URL";
const CONNECTION_ORIGIN_MISMATCH: &str = "issue tracker connection origin does not match";
const TRACKER_PROVIDER: &str = "YouTrack";
const ISSUE_IMAGES_SIGN_IN: &str = "sign in to view issue images";

pub enum TrackerPersistence {
    Connected(TrackerConnection),
    Partial {
        connection: TrackerConnection,
        previously_configured: bool,
        metadata_error: Box<Error>,
        cleanup_error: Option<Box<Error>>,
    },
}

pub fn persist_connected_tracker(
    connection: TrackerConnection,
    previously_configured: bool,
    persist: impl FnOnce() -> Result<(), Error>,
    cleanup: impl FnOnce() -> Result<(), Error>,
) -> Result<TrackerPersistence, Error> {
    match persist() {
        Ok(()) => Ok(TrackerPersistence::Connected(connection)),
        Err(metadata_error) if previously_configured => Ok(TrackerPersistence::Partial {
            connection,
            previously_configured,
            metadata_error: Box::new(metadata_error),
            cleanup_error: None,
        }),
        Err(metadata_error) => match cleanup() {
            Ok(()) => Err(metadata_error),
            Err(cleanup_error) => Ok(TrackerPersistence::Partial {
                connection,
                previously_configured,
                metadata_error: Box::new(metadata_error),
                cleanup_error: Some(Box::new(cleanup_error)),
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

    pub fn store(&self) -> Arc<store::SqlStore> {
        Arc::clone(&self.store)
    }

    fn invalidate_connection(&self, connection_id: &str) -> Result<(), Error> {
        self.cache.invalidate_connection(connection_id)?;
        self.assets.invalidate_connection(connection_id)?;
        Ok(())
    }

    fn client(&self, connection: &TrackerConnection) -> Result<Option<TrackerClient>, Error> {
        TrackerClient::from_keychain(connection)?
            .map(|client| client.with_assets(Arc::clone(&self.assets)))
            .transpose()
    }

    async fn connection_for_prefix(
        &self,
        bindings: &[RepositoryTrackerBinding],
        connection_id: &str,
        prefix: &str,
    ) -> Result<TrackerConnection, Error> {
        if !bindings.iter().any(|binding| {
            binding.connection_id == connection_id
                && binding.prefixes.iter().any(|key| key == prefix)
        }) {
            return Err(invalid(PREFIX_NOT_CONFIGURED));
        }
        let store = Arc::clone(&self.store);
        let connection_id = connection_id.to_owned();
        blocking_store(move || store::get_tracker_connection(&store, &connection_id))
            .await?
            .ok_or_else(|| invalid(CONNECTION_NOT_CONFIGURED))
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

async fn blocking_store<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::Ipc { detail: STORAGE_TASK_FAILED.to_owned() })?
}

fn issue_prefix(issue_id: &str) -> Result<&str, Error> {
    issue_tracker::validate_issue_id(issue_id)?;
    let (prefix, _) = issue_id.split_once('-').ok_or_else(|| invalid(INVALID_ISSUE_KEY))?;
    Ok(prefix)
}

pub async fn list_connections_impl(
    service: &TrackerService,
) -> Result<Vec<TrackerConnection>, Error> {
    let _edit = service.edits.lock().await;
    let store = Arc::clone(&service.store);
    blocking_store(move || store::list_tracker_connections(&store)).await
}

pub async fn connect_impl(
    service: &TrackerService,
    connection: TrackerConnection,
    access_token: String,
) -> Result<TrackerPersistence, Error> {
    let _edit = service.edits.lock().await;
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    store::validate_tracker_connection(&canonical)?;
    let store = Arc::clone(&service.store);
    let connection_id = canonical.connection_id.clone();
    let previous =
        blocking_store(move || store::get_tracker_connection(&store, &connection_id)).await?;
    if previous.as_ref().is_some_and(|old| old.base_url != canonical.base_url) {
        return Err(invalid(CONNECTION_ORIGIN_CHANGED));
    }
    service.invalidate_connection(&canonical.connection_id)?;
    let token = ApiToken::from_secret(access_token.into_bytes())?;
    issue_tracker::connect(&canonical, token).await?;
    let store = Arc::clone(&service.store);
    let saved = canonical.clone();
    let persisted = blocking_store(move || store::put_tracker_connection(&store, &saved)).await;
    persist_connected_tracker(
        canonical.clone(),
        previous.is_some(),
        || persisted,
        || issue_tracker::disconnect(&canonical),
    )
}

pub async fn disconnect_impl(
    service: &TrackerService,
    connection: TrackerConnection,
) -> Result<(), Error> {
    let _edit = service.edits.lock().await;
    let canonical = ValidatedTrackerConnection::new(&connection)?.connection().clone();
    let store = Arc::clone(&service.store);
    let connection_id = canonical.connection_id.clone();
    let previous =
        blocking_store(move || store::get_tracker_connection(&store, &connection_id)).await?;
    if previous.as_ref().is_some_and(|old| old.base_url != canonical.base_url) {
        return Err(invalid(CONNECTION_ORIGIN_MISMATCH));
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

pub fn get_bindings_impl(
    store: &store::SqlStore,
    repo_path: &str,
) -> Result<Vec<RepositoryTrackerBinding>, Error> {
    store::get_repository_tracker_bindings(store, Path::new(repo_path))
}

pub fn put_binding_impl(
    store: &store::SqlStore,
    binding: &RepositoryTrackerBinding,
) -> Result<(), Error> {
    store::put_repository_tracker_binding(store, binding)
}

pub fn remove_binding_impl(
    store: &store::SqlStore,
    repo_path: &str,
    connection_id: &str,
) -> Result<(), Error> {
    store::remove_repository_tracker_binding(store, Path::new(repo_path), connection_id)
}

pub async fn put_binding_admitted<F, Fut, E>(
    service: &TrackerService,
    binding: RepositoryTrackerBinding,
    admitted: F,
) -> Result<(), E>
where
    F: FnOnce(Arc<store::SqlStore>, RepositoryTrackerBinding) -> Fut,
    Fut: Future<Output = Result<(), E>>,
    E: From<Error>,
{
    let _edit = service.edits.lock().await;
    service.invalidate_connection(&binding.connection_id)?;
    admitted(Arc::clone(&service.store), binding).await
}

pub async fn remove_binding_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    admitted: F,
) -> Result<(), E>
where
    F: FnOnce(Arc<store::SqlStore>, String, String) -> Fut,
    Fut: Future<Output = Result<(), E>>,
    E: From<Error>,
{
    let _edit = service.edits.lock().await;
    service.invalidate_connection(&connection_id)?;
    admitted(Arc::clone(&service.store), repo_path, connection_id).await
}

pub async fn preview_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    admitted: F,
) -> Result<TrackerIssueOutcome, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error> + for<'a> From<&'a Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let (client, generation) = {
        let _edit = service.edits.lock().await;
        let bindings = admitted(Arc::clone(&service.store), repo_path).await?;
        let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
        (service.client(&connection)?, service.cache.snapshot(&connection_id)?)
    };
    match client {
        Some(client) => service
            .cache
            .lookup(Arc::new(client), &issue_id, generation)
            .await
            .map_err(|error| E::from(error.as_ref())),
        None => Ok(TrackerIssueOutcome::SignInRequired { connection_id, issue_id }),
    }
}

pub async fn open_issue_admitted<F, Fut, O, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    admitted: F,
    open: O,
) -> Result<(), E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    O: FnOnce(String) -> Result<(), E>,
    E: From<Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let _edit = service.edits.lock().await;
    let bindings = admitted(Arc::clone(&service.store), repo_path).await?;
    let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
    let url = ValidatedTrackerConnection::new(&connection)?.issue_url(&issue_id)?;
    open(url)
}

pub async fn asset_admitted<F, Fut, E>(
    service: &TrackerService,
    repo_path: String,
    connection_id: String,
    issue_id: String,
    asset_id: String,
    admitted: F,
) -> Result<Vec<u8>, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error>,
{
    let prefix = issue_prefix(&issue_id)?;
    let client = {
        let _edit = service.edits.lock().await;
        let bindings = admitted(Arc::clone(&service.store), repo_path).await?;
        let connection = service.connection_for_prefix(&bindings, &connection_id, prefix).await?;
        service.client(&connection)?.ok_or_else(|| Error::Provider {
            provider: TRACKER_PROVIDER.to_owned(),
            detail: ISSUE_IMAGES_SIGN_IN.to_owned(),
        })?
    };
    Ok(client.asset(&issue_id, &asset_id).await?)
}

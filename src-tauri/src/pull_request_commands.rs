use std::sync::Arc;

use gitvane_core::provider_adapter::{resolve_sync_scope, sync_pull_requests_for_adapter};
use gitvane_core::provider_commands::repository_identity;
use gitvane_core::pull_requests::{
    get_pull_request_details_impl, list_cached_pull_requests_for_scope,
    list_cached_pull_requests_impl, validate_page_bounds,
};
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{NormalizedPullRequest, PrPageResponse, PrSyncSummary};
use tauri::State;

use crate::error::IpcError;
use crate::provider_commands::{Connection, ProviderService};

pub async fn sync_pull_requests_with_clock(
    provider: &ProviderService,
    store: &store::SqlStore,
    repository: ProviderRepository,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    let connection = provider.connection(&repository.connection_id).await?;
    sync_pull_requests_for_adapter(
        store,
        &connection.adapter,
        &connection.account,
        &repository,
        clock,
    )
    .await
}

pub async fn list_cached_pull_requests_for_connection(
    store: &store::SqlStore,
    connection: &Connection,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
    clock: &dyn Clock,
) -> Result<PrPageResponse, Error> {
    validate_page_bounds(page, limit)?;
    repository_identity(connection.adapter.scope(), &repository)?;
    let scope =
        resolve_sync_scope(store, &connection.adapter, &connection.account, &repository).await?;
    list_cached_pull_requests_for_scope(store, scope, state_filter, page, limit, clock).await
}

pub async fn list_cached_pull_requests_for_provider(
    provider: &ProviderService,
    store: &store::SqlStore,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
) -> Result<PrPageResponse, Error> {
    validate_page_bounds(page, limit)?;
    let connection = provider.connection(&repository.connection_id).await?;
    repository_identity(connection.adapter.scope(), &repository)?;
    let scope =
        resolve_sync_scope(store, &connection.adapter, &connection.account, &repository).await?;
    list_cached_pull_requests_impl(store, scope, state_filter, page, limit).await
}

#[tauri::command]
#[specta::specta]
pub async fn sync_pull_requests(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, IpcError> {
    sync_pull_requests_with_clock(&provider, &store, repository, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_cached_pull_requests(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    repository: ProviderRepository,
    state_filter: Option<PrQueryState>,
    page: u32,
    limit: u32,
) -> Result<PrPageResponse, IpcError> {
    list_cached_pull_requests_for_provider(&provider, &store, repository, state_filter, page, limit)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_pull_request_details(
    store: State<'_, Arc<store::SqlStore>>,
    pr_id: String,
) -> Result<NormalizedPullRequest, IpcError> {
    get_pull_request_details_impl(&store, pr_id).await.map_err(|error| match error {
        Error::RecordNotFound { detail, .. } => IpcError::not_found(detail),
        other => IpcError::from(other),
    })
}

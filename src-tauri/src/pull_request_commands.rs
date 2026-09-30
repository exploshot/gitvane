use std::sync::Arc;

use gitvane_core::provider_adapter::{resolve_sync_scope, sync_pull_requests_for_adapter};
use gitvane_core::provider_commands::repository_identity;
use gitvane_core::pull_requests::{
    list_cached_pull_requests_for_scope, list_cached_pull_requests_impl, validate_page_bounds,
};
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{PrPageResponse, PrSyncSummary};
use tauri::{AppHandle, Emitter, State};

use crate::error::IpcError;
use crate::provider_commands::{
    Connection, PrFactRefreshEvent, PrFactRefreshOutcome, ProviderService, PR_FACT_REFRESH_EVENT,
};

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
    app: AppHandle,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, IpcError> {
    let summary = sync_pull_requests_with_clock(&provider, &store, repository, &SystemClock)
        .await
        .map_err(IpcError::from)?;
    if let PrSyncSummary::Synced { provider_account_id, .. } = &summary {
        let outcome = PrFactRefreshOutcome::from_sync_summary(&summary);
        app.emit(
            PR_FACT_REFRESH_EVENT,
            PrFactRefreshEvent { provider_account_id: provider_account_id.clone(), outcome },
        )
        .map_err(|_| {
            IpcError::from(Error::Validation {
                reason: "PR fact refresh event could not be emitted".to_string(),
            })
        })?;
    }
    Ok(summary)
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

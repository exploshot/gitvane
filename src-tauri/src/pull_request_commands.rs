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
use shared_types::{ReviewRepositoryProgress, WorkspaceReview};
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    State,
};
use workspace_runtime::review_precompute::{reconcile_review_precomputes, ReviewPrecomputeQueue};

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
    credentials: State<'_, Arc<dyn crate::ipc::dispatch::RepositoryCredentials>>,
    service: State<'_, Arc<crate::review_repository::ReviewRepositoryService>>,
    queue: State<'_, Arc<ReviewPrecomputeQueue>>,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, IpcError> {
    let summary =
        sync_pull_requests_with_clock(&provider, &store, repository.clone(), &SystemClock)
            .await
            .map_err(IpcError::from)?;
    if !matches!(summary, PrSyncSummary::Synced { .. }) {
        return Ok(summary);
    }
    let connection =
        provider.connection(&repository.connection_id).await.map_err(IpcError::from)?;
    let scope = resolve_sync_scope(&store, &connection.adapter, &connection.account, &repository)
        .await
        .map_err(IpcError::from)?;
    reconcile_review_precomputes(&store, &queue, &scope, |target| {
        let review = WorkspaceReview {
            connection_id: repository.connection_id.clone(),
            remote_id: repository.remote_id.clone(),
            full_path: repository.full_path.clone(),
            number: target.number,
        };
        let job_key = target.pull_request_id;
        let job_head = target.head_oid;
        let job_queue = Arc::clone(&queue);
        let job_store = Arc::clone(&store);
        let job_provider = Arc::clone(&provider);
        let job_credentials = Arc::clone(&credentials);
        let job_service = Arc::clone(&service);
        async move {
            let progress = Channel::new(move |body| {
                let update: ReviewRepositoryProgress = match body {
                    InvokeResponseBody::Json(json) => serde_json::from_str(&json)?,
                    InvokeResponseBody::Raw(bytes) => serde_json::from_slice(&bytes)?,
                };
                job_queue
                    .update_progress(&job_key, &job_head, update)
                    .map_err(|error| tauri::Error::Io(std::io::Error::other(error.to_string())))
            });
            crate::review_analysis_commands::analyze_pull_request_manifest_impl(
                review,
                &job_store,
                &job_provider,
                &job_credentials,
                &job_service,
                &progress,
            )
            .await
            .map(|_| ())
            .map_err(|error| Error::Ipc { detail: error.message })
        }
    })
    .await
    .map_err(IpcError::from)?;
    Ok(summary)
}

#[tauri::command]
#[specta::specta]
pub async fn get_review_precompute_progress(
    review: WorkspaceReview,
    head_oid: String,
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    queue: State<'_, Arc<ReviewPrecomputeQueue>>,
) -> Result<Option<ReviewRepositoryProgress>, IpcError> {
    let number = i32::try_from(review.number).map_err(|_| {
        IpcError::from(Error::Validation {
            reason: "review precompute pull request number is invalid".to_owned(),
        })
    })?;
    let (_, account_id) = provider
        .registered_connected_account_identity(&review.connection_id)
        .await
        .map_err(IpcError::from)?;
    let repository = store
        .find_provider_repository_by_remote_id(account_id, review.remote_id)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found("Review target is not present in the local cache"))?;
    if !repository.full_path.eq_ignore_ascii_case(&review.full_path) {
        return Err(IpcError::from(Error::Validation {
            reason: "Review repository path does not match the cached provider repository"
                .to_owned(),
        }));
    }
    let row = store
        .find_pull_request_by_provider_repository_and_number(repository.id, number)
        .await
        .map_err(IpcError::from)?
        .ok_or_else(|| IpcError::not_found("Review target is not present in the local cache"))?;
    queue.progress(row.id.as_str(), &head_oid).map_err(IpcError::from)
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

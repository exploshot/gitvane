use std::future::Future;
use std::sync::Arc;

use gitvane_core::provider_adapter::{resolve_sync_scope, sync_pull_requests_for_adapter};
use gitvane_core::provider_commands::repository_identity;
use gitvane_core::pull_requests::{
    list_cached_pull_requests_for_scope, list_cached_pull_requests_impl, validate_page_bounds,
};
use providers::contract::time::{Clock, SystemClock};
use shared_errors::Error;
use shared_types::pr_query::PrQueryState;
use shared_types::provider::ProviderAccountListing;
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::{PrPageResponse, PrSyncSummary};
use shared_types::{ReviewRepositoryProgress, WorkspaceReview};
use tauri::{AppHandle, Emitter, State};
use workspace_runtime::review_precompute::{
    ReviewPrecomputeQueue, complete_pr_sync_with_precompute, reconcile_review_precomputes,
};

use crate::error::IpcError;
use crate::provider_commands::{
    Connection, PR_FACT_REFRESH_EVENT, PrFactRefreshEvent, PrFactRefreshOutcome, ProviderService,
    app_fact_refresh_emitter,
};

pub async fn reconcile_cached_review_precomputes(
    accounts: &ProviderAccountListing,
    store: Arc<store::SqlStore>,
    queue: &ReviewPrecomputeQueue,
    provider: Arc<ProviderService>,
    credentials: Arc<dyn crate::ipc::dispatch::RepositoryCredentials>,
    service: Arc<crate::review_repository::ReviewRepositoryService>,
) -> Result<(), Error> {
    schedule_cached_review_precomputes(accounts, &store, |scope, repository| {
        let store = Arc::clone(&store);
        let provider = Arc::clone(&provider);
        let credentials = Arc::clone(&credentials);
        let service = Arc::clone(&service);
        async move {
            reconcile_review_precomputes(
                &store,
                queue,
                &scope,
                &repository,
                |review, progress_sink, cancellation| {
                    crate::review_analysis_commands::review_precompute_work(
                        review,
                        progress_sink,
                        cancellation,
                        Arc::clone(&store),
                        Arc::clone(&provider),
                        Arc::clone(&credentials),
                        Arc::clone(&service),
                    )
                },
            )
            .await
        }
    })
    .await?;
    Ok(())
}

pub async fn schedule_cached_review_precomputes<F, Fut>(
    accounts: &ProviderAccountListing,
    store: &store::SqlStore,
    mut schedule: F,
) -> Result<usize, Error>
where
    F: FnMut(store::PullRequestSyncScope, ProviderRepository) -> Fut,
    Fut: Future<Output = Result<(), Error>>,
{
    let mut scheduled = 0;
    let mut cursor = None;
    loop {
        let page = store.list_pull_request_cache_targets(cursor).await?;
        for target in page.targets {
            let Some(account) = accounts
                .accounts
                .iter()
                .find(|account| account.provider_account_id == target.provider_account_id.as_str())
            else {
                continue;
            };
            let repository = store
                .find_provider_repository(target.provider_repository_id.clone())
                .await?
                .ok_or_else(|| Error::Validation {
                    reason: "cached review repository is absent".to_owned(),
                })?;
            let scope = store::PullRequestSyncScope {
                provider_account_id: target.provider_account_id,
                provider_repository_id: target.provider_repository_id,
            };
            let repository = ProviderRepository {
                connection_id: account.connection_id.clone(),
                remote_id: repository.remote_repository_id,
                web_url: format!(
                    "{}/{}",
                    account.web_origin.trim_end_matches('/'),
                    repository.full_path
                ),
                full_path: repository.full_path,
                can_write: false,
            };
            schedule(scope, repository).await?;
            scheduled += 1;
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(scheduled),
        }
    }
}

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
    credentials: State<'_, Arc<dyn crate::ipc::dispatch::RepositoryCredentials>>,
    service: State<'_, Arc<crate::review_repository::ReviewRepositoryService>>,
    queue: State<'_, Arc<ReviewPrecomputeQueue>>,
    repository: ProviderRepository,
) -> Result<PrSyncSummary, IpcError> {
    let summary = queue
        .with_sync_admission(async {
            let summary =
                sync_pull_requests_with_clock(&provider, &store, repository.clone(), &SystemClock)
                    .await
                    .map_err(IpcError::from)?;
            let scheduling = async {
                let connection = provider.connection(&repository.connection_id).await?;
                let scope = resolve_sync_scope(
                    &store,
                    &connection.adapter,
                    &connection.account,
                    &repository,
                )
                .await?;
                reconcile_review_precomputes(
                    &store,
                    &queue,
                    &scope,
                    &repository,
                    |review, progress_sink, cancellation| {
                        crate::review_analysis_commands::review_precompute_work(
                            review,
                            progress_sink,
                            cancellation,
                            Arc::clone(&store),
                            Arc::clone(&provider),
                            Arc::clone(&credentials),
                            Arc::clone(&service),
                        )
                    },
                )
                .await
            };
            Ok::<PrSyncSummary, IpcError>(
                complete_pr_sync_with_precompute(summary, scheduling).await,
            )
        })
        .await?;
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
        provider
            .inner()
            .enqueue_fact_refresh_for_account(
                provider_account_id.clone(),
                app_fact_refresh_emitter(app),
            )
            .await;
    }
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

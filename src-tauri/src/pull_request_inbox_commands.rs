use std::sync::Arc;

use gitvane_core::inbox_filters::{
    delete_saved_pr_inbox_filter_impl, get_pr_inbox_last_used_filter_impl,
    list_saved_pr_inbox_filters_impl, set_pr_inbox_last_used_filter_impl,
    upsert_saved_pr_inbox_filter_impl,
};
pub use gitvane_core::provider_service::{InboxAccountId, ReconnectAccount};
pub use gitvane_core::pull_request_inbox::{
    InboxAccount, MIN_PR_INBOX_POLL_SECONDS, PR_INBOX_FALLBACK_SWEEP_SECONDS, PrInboxChangeSink,
    PullRequestInboxSource, list_pull_request_inbox_with, poll_pull_request_inbox_with,
    sweep_pull_request_inbox_with,
};
use gitvane_core::pull_request_inbox::{
    list_pull_request_inbox_service_scoped, poll_pull_request_inbox_refreshing_facts,
    sweep_pull_request_inbox_refreshing_facts,
};
use providers::contract::time::SystemClock;
use shared_errors::Error;
use shared_types::pull_request_inbox::{
    PR_INBOX_CHANGED_EVENT, PrInboxLastUsedFilter, PrInboxListRequest, PrInboxPage,
    PrInboxPollOutcome, PrInboxSyncSummary, SavedPrInboxFilterDto, SavedPrInboxFilterInput,
    SavedPrInboxFilterPage,
};
use tauri::{AppHandle, Emitter, State};
pub use workspace_runtime::pull_request_inbox_sweep::{PR_INBOX_BUCKETS, PullRequestInboxGate};

use crate::error::IpcError;
use crate::provider_commands::{ProviderService, app_fact_refresh_emitter};

struct AppInboxChangeSink<'a>(&'a AppHandle);

impl PrInboxChangeSink for AppInboxChangeSink<'_> {
    fn inbox_changed(
        &self,
        event: shared_types::pull_request_inbox::PrInboxChangedEvent,
    ) -> Result<(), Error> {
        self.0
            .emit(PR_INBOX_CHANGED_EVENT, event)
            .map_err(|error| Error::Ipc { detail: error.to_string() })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn sweep_pull_request_inbox(
    app: AppHandle,
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    gate: State<'_, Arc<PullRequestInboxGate>>,
) -> Result<PrInboxSyncSummary, IpcError> {
    sweep_pull_request_inbox_refreshing_facts(
        &provider,
        &store,
        &gate,
        &SystemClock,
        app_fact_refresh_emitter(app),
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn poll_pull_request_inbox(
    app: tauri::AppHandle,
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    gate: State<'_, Arc<PullRequestInboxGate>>,
) -> Result<PrInboxPollOutcome, IpcError> {
    poll_pull_request_inbox_refreshing_facts(
        &provider,
        &store,
        &gate,
        &AppInboxChangeSink(&app),
        &SystemClock,
        app_fact_refresh_emitter(app.clone()),
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_pull_request_inbox(
    provider: State<'_, Arc<ProviderService>>,
    store: State<'_, Arc<store::SqlStore>>,
    request: PrInboxListRequest,
) -> Result<PrInboxPage, IpcError> {
    let scope = request.provider_account_id.clone();
    list_pull_request_inbox_service_scoped(
        &provider,
        &store,
        scope.as_deref(),
        request,
        &SystemClock,
    )
    .await
    .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_saved_pr_inbox_filters(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<SavedPrInboxFilterPage, IpcError> {
    list_saved_pr_inbox_filters_impl(&store).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn upsert_saved_pr_inbox_filter(
    store: State<'_, Arc<store::SqlStore>>,
    filter: SavedPrInboxFilterInput,
) -> Result<SavedPrInboxFilterDto, IpcError> {
    upsert_saved_pr_inbox_filter_impl(&store, filter, &SystemClock).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_saved_pr_inbox_filter(
    store: State<'_, Arc<store::SqlStore>>,
    filter_id: String,
) -> Result<(), IpcError> {
    delete_saved_pr_inbox_filter_impl(&store, filter_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_pr_inbox_last_used_filter(
    store: State<'_, Arc<store::SqlStore>>,
) -> Result<Option<PrInboxLastUsedFilter>, IpcError> {
    get_pr_inbox_last_used_filter_impl(&store).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn set_pr_inbox_last_used_filter(
    store: State<'_, Arc<store::SqlStore>>,
    last_used: PrInboxLastUsedFilter,
) -> Result<PrInboxLastUsedFilter, IpcError> {
    set_pr_inbox_last_used_filter_impl(&store, last_used, &SystemClock)
        .await
        .map_err(IpcError::from)
}

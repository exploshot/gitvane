use std::sync::Arc;

use gitvane_core::saved_pr_views::{
    delete_saved_pr_view_impl, list_saved_pr_view_matches_impl, list_saved_pr_views_impl,
    preview_saved_pr_view_matches_impl, reorder_saved_pr_views_impl, upsert_saved_pr_view_impl,
};
use providers::contract::time::SystemClock;
use shared_types::pr_query::PrQuery;
use shared_types::saved_pr_view_ipc::{
    SavedPrViewDto, SavedPrViewInput, SavedPrViewMatchPreview, SavedPrViewPage, SavedPrViewResults,
};
use tauri::State;

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub async fn list_saved_pr_views(
    store: State<'_, Arc<store::SqlStore>>,
    provider_account_id: String,
) -> Result<SavedPrViewPage, IpcError> {
    list_saved_pr_views_impl(&store, provider_account_id, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn upsert_saved_pr_view(
    store: State<'_, Arc<store::SqlStore>>,
    provider_account_id: String,
    view: SavedPrViewInput,
) -> Result<SavedPrViewDto, IpcError> {
    upsert_saved_pr_view_impl(&store, provider_account_id, view, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn delete_saved_pr_view(
    store: State<'_, Arc<store::SqlStore>>,
    provider_account_id: String,
    view_id: String,
) -> Result<(), IpcError> {
    delete_saved_pr_view_impl(&store, provider_account_id, view_id).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn reorder_saved_pr_views(
    store: State<'_, Arc<store::SqlStore>>,
    provider_account_id: String,
    ordered_ids: Vec<String>,
) -> Result<(), IpcError> {
    reorder_saved_pr_views_impl(&store, provider_account_id, ordered_ids, &SystemClock)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn preview_saved_pr_view_matches(
    store: State<'_, Arc<store::SqlStore>>,
    provider_account_id: String,
    filter: PrQuery,
) -> Result<SavedPrViewMatchPreview, IpcError> {
    preview_saved_pr_view_matches_impl(&store, provider_account_id, filter)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn list_saved_pr_view_matches(
    store: State<'_, Arc<store::SqlStore>>,
    provider_account_id: String,
    filter: PrQuery,
) -> Result<SavedPrViewResults, IpcError> {
    list_saved_pr_view_matches_impl(&store, provider_account_id, filter)
        .await
        .map_err(IpcError::from)
}

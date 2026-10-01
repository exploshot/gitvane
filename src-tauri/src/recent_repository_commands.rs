use std::sync::Arc;

use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use tauri::State;

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub async fn load_recent_repositories(
    store: State<'_, Arc<store::SqlStore>>,
    profile: RecentRepositoryProfile,
    legacy_entries: Vec<RecentRepositoryEntry>,
) -> Result<Vec<RecentRepositoryEntry>, IpcError> {
    store.load_recent_repositories(profile, legacy_entries).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn replace_recent_repositories(
    store: State<'_, Arc<store::SqlStore>>,
    profile: RecentRepositoryProfile,
    entries: Vec<RecentRepositoryEntry>,
) -> Result<(), IpcError> {
    store.replace_recent_repositories(profile, entries).await.map_err(IpcError::from)
}

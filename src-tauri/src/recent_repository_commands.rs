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
    let mut entries = workspace_runtime::recent_repositories::load(&store, profile, legacy_entries)
        .await
        .map_err(IpcError::from)?;
    classify_recent_repository_availability(&mut entries)?;
    Ok(entries)
}

pub fn classify_recent_repository_availability(
    entries: &mut [RecentRepositoryEntry],
) -> Result<(), IpcError> {
    workspace_runtime::recent_repositories::classify(entries).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn replace_recent_repositories(
    store: State<'_, Arc<store::SqlStore>>,
    profile: RecentRepositoryProfile,
    entries: Vec<RecentRepositoryEntry>,
) -> Result<(), IpcError> {
    workspace_runtime::recent_repositories::replace(&store, profile, entries)
        .await
        .map_err(IpcError::from)
}

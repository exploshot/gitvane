use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use tauri::State;

use crate::error::IpcError;
use crate::remote_connections::RemoteWindowRegistry;
use crate::remote_connections::service::RemoteConnectionService;

#[tauri::command]
#[specta::specta]
pub async fn load_recent_repositories(
    store: State<'_, Arc<store::SqlStore>>,
    profile: RecentRepositoryProfile,
    legacy_entries: Vec<RecentRepositoryEntry>,
    window: tauri::Window,
    remote: State<'_, RemoteConnectionService>,
    windows: State<'_, RemoteWindowRegistry>,
) -> Result<Vec<RecentRepositoryEntry>, IpcError> {
    let mut entries = workspace_runtime::recent_repositories::load(&store, profile, legacy_entries)
        .await
        .map_err(IpcError::from)?;
    let recorded = workspace_runtime::recent_repositories::recorded_identities(
        store.inner().as_ref(),
        store::DurableGrantee::Gui,
    )
    .map_err(IpcError::from)?;
    let live_endpoints = match windows.resolve_optional(window.label()).map_err(IpcError::from)? {
        Some(registered) => remote.live_endpoints(&registered).map_err(IpcError::from)?,
        None => HashSet::new(),
    };
    classify_recent_repository_availability(&mut entries, &recorded, &live_endpoints)?;
    Ok(entries)
}

pub fn classify_recent_repository_availability(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
    live_endpoints: &HashSet<String>,
) -> Result<(), IpcError> {
    workspace_runtime::recent_repositories::classify(entries, recorded, live_endpoints)
        .map_err(IpcError::from)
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

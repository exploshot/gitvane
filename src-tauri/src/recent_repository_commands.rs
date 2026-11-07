use std::collections::HashMap;
use std::sync::Arc;

use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use tauri::State;
use workspace_runtime::recent_repositories::RemoteSessions;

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
    let sessions = match windows.resolve_optional(window.label()).map_err(IpcError::from)? {
        Some(registered) => RemoteSessions {
            live_endpoints: remote.live_endpoints(&registered).map_err(IpcError::from)?,
            unreachable_locations: remote
                .unreachable_locations(&registered)
                .map_err(IpcError::from)?,
        },
        None => RemoteSessions::process_without_sessions(),
    };
    classify_recent_repository_availability(&mut entries, &recorded, &sessions)?;
    Ok(entries)
}

pub fn classify_recent_repository_availability(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
    sessions: &RemoteSessions,
) -> Result<(), IpcError> {
    workspace_runtime::recent_repositories::classify(entries, recorded, sessions)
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

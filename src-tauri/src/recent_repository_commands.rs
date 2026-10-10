use std::sync::Arc;

use shared_types::recent_repositories::{
    RecentRepositoryAvailability, RecentRepositoryEntry, RecentRepositoryProfile,
};
use shared_types::{RepositoryEndpoint, RepositoryUnavailableReason, parse_repository_endpoint};
use tauri::State;

use crate::error::IpcError;

#[tauri::command]
#[specta::specta]
pub async fn load_recent_repositories(
    store: State<'_, Arc<store::SqlStore>>,
    profile: RecentRepositoryProfile,
    legacy_entries: Vec<RecentRepositoryEntry>,
) -> Result<Vec<RecentRepositoryEntry>, IpcError> {
    let mut entries = store.load_recent_repositories(profile, legacy_entries).await?;
    classify_recent_repository_availability(&mut entries)?;
    Ok(entries)
}

pub fn classify_recent_repository_availability(
    entries: &mut [RecentRepositoryEntry],
) -> Result<(), IpcError> {
    for entry in entries.iter_mut() {
        entry.availability = match parse_repository_endpoint(&entry.path) {
            Ok(RepositoryEndpoint::Remote { .. }) => None,
            Ok(RepositoryEndpoint::Local { .. }) => {
                Some(match git_engine::repository_metadata(&entry.path) {
                    Ok(_) => RecentRepositoryAvailability::Available,
                    Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                        eprintln!("recent repository unavailable: {}: {error}", entry.path);
                        unavailable_availability(git_engine::repository_unavailable_reason(
                            std::path::Path::new(&entry.path),
                        ))
                    }
                    Err(error) => return Err(IpcError::from(error)),
                })
            }
            Err(shared_errors::Error::RepositoryUriInvalid { .. }) => {
                Some(RecentRepositoryAvailability::InvalidRepository)
            }
            Err(error) => return Err(IpcError::from(error)),
        };
    }
    Ok(())
}

fn unavailable_availability(reason: RepositoryUnavailableReason) -> RecentRepositoryAvailability {
    match reason {
        RepositoryUnavailableReason::Missing => RecentRepositoryAvailability::Missing,
        RepositoryUnavailableReason::InvalidRepository => {
            RecentRepositoryAvailability::InvalidRepository
        }
        RepositoryUnavailableReason::PermissionDenied => {
            RecentRepositoryAvailability::PermissionDenied
        }
    }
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

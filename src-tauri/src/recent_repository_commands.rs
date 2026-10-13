use std::collections::HashMap;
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
    let grants =
        store::load_authorized_repositories(store.inner().as_ref(), store::DurableGrantee::Gui)?;
    let recorded: HashMap<String, Vec<String>> =
        grants.grants.into_iter().fold(HashMap::new(), |mut indexed, grant| {
            indexed.entry(grant.canonical_path).or_default().push(grant.identity);
            indexed
        });
    classify_recent_repository_availability(&mut entries, &recorded)?;
    Ok(entries)
}

pub fn classify_recent_repository_availability(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
) -> Result<(), IpcError> {
    for entry in entries.iter_mut() {
        entry.availability = match parse_repository_endpoint(&entry.path) {
            Ok(RepositoryEndpoint::Remote { .. }) => None,
            Ok(RepositoryEndpoint::Local { .. }) => {
                Some(match git_engine::repository_metadata(&entry.path) {
                    Ok(_) => match recorded.get(&entry.path) {
                        Some(identities) if !identities.is_empty() => {
                            let current = workspace_runtime::repository_scope::repository_identity_from_directory(
                                std::path::Path::new(&entry.path),
                            ).map_err(IpcError::from)?;
                            if identities.iter().any(|identity| identity == current.as_str()) {
                                RecentRepositoryAvailability::Available
                            } else {
                                RecentRepositoryAvailability::IdentityChanged
                            }
                        }
                        _ => RecentRepositoryAvailability::Available,
                    },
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

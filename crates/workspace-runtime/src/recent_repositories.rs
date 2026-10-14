use std::collections::HashMap;

use shared_errors::{Error, Result};
use shared_types::recent_repositories::{
    RecentRepositoryAvailability, RecentRepositoryEntry, RecentRepositoryProfile,
};
use shared_types::{RepositoryEndpoint, RepositoryUnavailableReason, parse_repository_endpoint};

pub async fn load(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
    legacy_entries: Vec<RecentRepositoryEntry>,
) -> Result<Vec<RecentRepositoryEntry>> {
    store.load_recent_repositories(profile, legacy_entries).await
}

pub async fn list(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    store.list_recent_repositories(profile).await
}

pub fn recorded_identities(
    store: &store::SqlStore,
    grantee: store::DurableGrantee,
) -> Result<HashMap<String, Vec<String>>> {
    let grants = store::load_authorized_repositories(store, grantee)?;
    Ok(grants.grants.into_iter().fold(HashMap::new(), |mut indexed, grant| {
        indexed.entry(grant.canonical_path).or_default().push(grant.identity);
        indexed
    }))
}

fn local_availability(
    path: &str,
    recorded: &HashMap<String, Vec<String>>,
) -> Result<RecentRepositoryAvailability> {
    match recorded.get(path) {
        Some(identities) if !identities.is_empty() => {
            let current = crate::repository_scope::repository_identity_from_directory(
                std::path::Path::new(path),
            )?;
            if identities.iter().any(|identity| identity == current.as_str()) {
                Ok(RecentRepositoryAvailability::Available)
            } else {
                Ok(RecentRepositoryAvailability::IdentityChanged)
            }
        }
        _ => Ok(RecentRepositoryAvailability::Available),
    }
}

pub fn classify(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
) -> Result<()> {
    for entry in entries.iter_mut() {
        entry.availability = match parse_repository_endpoint(&entry.path) {
            Ok(RepositoryEndpoint::Remote { .. }) => None,
            Ok(RepositoryEndpoint::Local { .. }) => {
                Some(match git_engine::repository_metadata(&entry.path) {
                    Ok(_) => local_availability(&entry.path, recorded)?,
                    Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                        match git_engine::repository_unavailable_reason(std::path::Path::new(
                            &entry.path,
                        )) {
                            RepositoryUnavailableReason::Missing => {
                                RecentRepositoryAvailability::Missing
                            }
                            RepositoryUnavailableReason::InvalidRepository => {
                                RecentRepositoryAvailability::InvalidRepository
                            }
                            RepositoryUnavailableReason::PermissionDenied => {
                                RecentRepositoryAvailability::PermissionDenied
                            }
                        }
                    }
                    Err(error) => return Err(error),
                })
            }
            Err(Error::RepositoryUriInvalid { .. }) => {
                Some(RecentRepositoryAvailability::InvalidRepository)
            }
            Err(error) => return Err(error),
        };
    }
    Ok(())
}

pub async fn replace(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
    entries: Vec<RecentRepositoryEntry>,
) -> Result<()> {
    store.replace_recent_repositories(profile, entries).await
}

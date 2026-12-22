use std::collections::BTreeMap;

use providers::contract::dto::{ForgeRepositoryListing, ForgeRepositorySummary};
use shared_errors::{Error, Result};
use shared_types::forge_repository::{
    ForgeRepository, ForgeRepositoryPage, ForgeRepositoryQuery, normalized_remote_identity,
};
use workspace_runtime::blocking::run_blocking;

use crate::provider_commands::ProviderFuture;
use crate::provider_service::ProviderService;

const LOCAL_IDENTITY_OPERATION: &str = "forge_local_identities";
const PATH_SEPARATOR: char = '/';
const CLONE_URL_SUFFIX: &str = ".git";

pub trait ForgeRepositorySource: Send + Sync {
    fn list_forge_repositories<'a>(
        &'a self,
        connection_id: &'a str,
        query: &'a ForgeRepositoryQuery,
    ) -> ProviderFuture<'a, ForgeRepositoryListing>;
}

impl ForgeRepositorySource for ProviderService {
    fn list_forge_repositories<'a>(
        &'a self,
        connection_id: &'a str,
        query: &'a ForgeRepositoryQuery,
    ) -> ProviderFuture<'a, ForgeRepositoryListing> {
        Box::pin(async move {
            self.connection(connection_id).await?.adapter.list_forge_repositories(query).await
        })
    }
}

pub async fn list_forge_repositories(
    source: &impl ForgeRepositorySource,
    connection_id: &str,
    query: ForgeRepositoryQuery,
    local_repositories: Vec<String>,
) -> Result<ForgeRepositoryPage> {
    let listing = source.list_forge_repositories(connection_id, &query).await?;
    let cloned = cloned_identities(local_repositories).await?;
    let items =
        listing.items.into_iter().map(|summary| forge_repository(summary, &cloned)).collect();
    Ok(ForgeRepositoryPage { items, page: query.page(), has_more: listing.has_more })
}

async fn cloned_identities(local_repositories: Vec<String>) -> Result<BTreeMap<String, String>> {
    run_blocking(LOCAL_IDENTITY_OPERATION, move || {
        let mut identities = BTreeMap::new();
        for path in local_repositories {
            let remotes = match available_remotes(&path) {
                Ok(remotes) => remotes,
                Err(error) => {
                    tracing::warn!(
                        path = %path,
                        code = error.code(),
                        "cloned repository config unreadable; excluded from clone-status matching"
                    );
                    continue;
                }
            };
            for remote in remotes {
                if let Some(identity) = normalized_remote_identity(&remote.sanitized_url) {
                    identities.entry(identity).or_insert_with(|| path.clone());
                }
            }
        }
        Ok(identities)
    })
    .await
}

fn available_remotes(path: &str) -> Result<Vec<shared_types::RemoteEntry>> {
    match git_engine::list_remotes(path) {
        Ok(remotes) => Ok(remotes),
        Err(Error::RepositoryNotFound { .. } | Error::RepositoryPathUnavailable { .. }) => {
            Ok(Vec::new())
        }
        Err(error) => Err(error),
    }
}

fn forge_repository(
    summary: ForgeRepositorySummary,
    cloned: &BTreeMap<String, String>,
) -> ForgeRepository {
    let clone_url = format!("{}{CLONE_URL_SUFFIX}", summary.summary.web_url);
    let cloned_at =
        normalized_remote_identity(&clone_url).and_then(|identity| cloned.get(&identity).cloned());
    let name = match summary.summary.full_path.rsplit_once(PATH_SEPARATOR) {
        Some((_, name)) => name.to_owned(),
        None => summary.summary.full_path.clone(),
    };
    ForgeRepository {
        full_path: summary.summary.full_path,
        name,
        web_url: summary.summary.web_url,
        clone_url,
        visibility: summary.visibility,
        stars: summary.stars,
        pushed_at: summary.pushed_at,
        is_fork: summary.summary.is_fork,
        cloned_at,
    }
}

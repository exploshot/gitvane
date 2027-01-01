use std::collections::BTreeMap;
use std::path::Path;

use providers::contract::dto::{ForgeRepositoryListing, ForgeRepositorySummary};
use shared_errors::{Error, Result};
use shared_types::forge_repository::{
    ForgeRepository, ForgeRepositoryPage, ForgeRepositoryQuery, LocalRepositoryUnavailable,
    normalized_remote_identity,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::lore::LoreRepository;

use crate::provider_commands::ProviderFuture;
use crate::provider_service::ProviderService;

const LOCAL_IDENTITY_OPERATION: &str = "forge_local_identities";
const REMOTE_READ_OPERATION: &str = "remotes";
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
    let (cloned, unavailable_local_repositories) = cloned_identities(local_repositories).await?;
    let items =
        listing.items.into_iter().map(|summary| forge_repository(summary, &cloned)).collect();
    Ok(ForgeRepositoryPage {
        items,
        page: query.page(),
        has_more: listing.has_more,
        unavailable_local_repositories,
    })
}

async fn cloned_identities(
    local_repositories: Vec<String>,
) -> Result<(BTreeMap<String, String>, Vec<LocalRepositoryUnavailable>)> {
    run_blocking(LOCAL_IDENTITY_OPERATION, move || {
        let mut identities = BTreeMap::new();
        let mut unavailable = Vec::new();
        for path in local_repositories {
            if LoreRepository::containing(Path::new(&path)).is_some() {
                continue;
            }
            let remotes = match engine_git::list_remotes(&path) {
                Ok(remotes) => remotes,
                Err(
                    error @ (Error::RepositoryNotFound { .. }
                    | Error::RepositoryPathUnavailable { .. }
                    | Error::GitConfigurationUnreadable { .. }
                    | Error::Repo { path: Some(_), .. }
                    | Error::Git { operation: REMOTE_READ_OPERATION, .. }),
                ) => {
                    unavailable
                        .push(LocalRepositoryUnavailable { path, reason: error.to_string() });
                    continue;
                }
                Err(error) => return Err(error),
            };
            for remote in remotes {
                if let Some(identity) = normalized_remote_identity(&remote.sanitized_url) {
                    identities.entry(identity).or_insert_with(|| path.clone());
                }
            }
        }
        Ok((identities, unavailable))
    })
    .await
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

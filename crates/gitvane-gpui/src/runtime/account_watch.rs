use std::sync::Arc;

use gitvane_core::stack_convert::provider_kind_to_stored;
use shared_errors::Result;
use shared_types::provider::ProviderRepository;
use store::{RecordId, SqlStore};
use workspace_runtime::gitvane_account::{GitVaneAccountService, WatchHint, WatchHints};
use workspace_runtime::live_spaces::LiveSpaces;
use workspace_runtime::pull_request_offline::find_offline_repository;

use super::{RepositoryRuntime, RuntimeFuture};
use crate::pull_requests::connected_account;

pub async fn resolve_hint(store: &SqlStore, hint: WatchHint) -> Result<Option<Vec<RecordId>>> {
    let hint = match hint {
        WatchHint::Repository(hint) => hint,
        WatchHint::Spaces => return Ok(Some(Vec::new())),
        WatchHint::RefreshEverything => return Ok(None),
    };
    let mut repositories = Vec::new();
    for account in store.list_provider_accounts().await? {
        if account.provider_kind == provider_kind_to_stored(hint.kind)
            && let Some(repository) = store
                .find_provider_repository_by_remote_id(account.id, hint.remote_id.clone())
                .await?
        {
            repositories.push(repository.id);
        }
    }
    Ok(Some(repositories))
}

type WatchedRepositories = (Option<Vec<RecordId>>, Vec<(usize, RecordId)>);

impl RepositoryRuntime {
    pub async fn start_watch(
        &self,
        service: Arc<GitVaneAccountService>,
        spaces: Arc<LiveSpaces>,
    ) -> Result<WatchHints> {
        service.start_watch(self.providers()?.sync, spaces).await
    }

    pub fn watch_repositories(
        &self,
        hint: Option<WatchHint>,
        open: Vec<ProviderRepository>,
    ) -> RuntimeFuture<WatchedRepositories> {
        self.on_providers(move |providers| async move {
            let providers = providers?;
            let env = &providers.environment;
            let store = env.store();
            let targets = match hint {
                Some(hint) => {
                    let targets = resolve_hint(store, hint).await?;
                    providers.sync.refresh_open_reviews(targets.as_deref())?;
                    targets
                }
                None => Some(Vec::new()),
            };
            let mut ids = Vec::new();
            for (index, repo) in open.into_iter().enumerate() {
                let resolved = match connected_account(env, &repo.connection_id).await {
                    Ok(account) => find_offline_repository(store, &account, &repo.remote_id).await,
                    Err(error) => Err(error),
                };
                match resolved {
                    Ok(repository) => ids.push((index, repository.id)),
                    Err(error) => tracing::warn!(?repo, %error),
                }
            }
            Ok((targets, ids))
        })
    }
}

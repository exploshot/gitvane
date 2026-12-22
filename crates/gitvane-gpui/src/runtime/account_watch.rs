use std::sync::Arc;

use gitvane_core::stack_convert::provider_kind_to_stored;
use gitvane_core::team_document_endpoint::local_key_vault;
use shared_errors::Result;
use shared_types::provider::ProviderRepository;
use store::{RecordId, SqlStore};
use workspace_runtime::gitvane_account::{GitVaneAccountService, WatchHint, WatchHints};
use workspace_runtime::live_spaces::LiveSpaces;
use workspace_runtime::pull_request_offline::find_offline_repository;

use super::{RepositoryRuntime, RuntimeFuture, run_on};
use crate::pull_requests::connected_account;

pub async fn resolve_hint(store: &SqlStore, hint: WatchHint) -> Result<Option<Vec<RecordId>>> {
    let WatchHint::Repository(hint) = hint else { return Ok(None) };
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
    pub async fn start_watch(&self, service: Arc<GitVaneAccountService>) -> Result<WatchHints> {
        let providers = self.providers()?;
        let store = Arc::clone(providers.environment.store());
        let spaces = Arc::new(LiveSpaces::new(store, Arc::new(local_key_vault())));
        service.start_watch(providers.sync, spaces).await
    }

    pub fn watch_repositories(
        &self,
        hint: Option<WatchHint>,
        open: Vec<ProviderRepository>,
    ) -> RuntimeFuture<WatchedRepositories> {
        let providers = self.providers();
        run_on(&self.handle, async move {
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

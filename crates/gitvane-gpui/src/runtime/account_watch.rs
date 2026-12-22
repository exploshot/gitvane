use std::sync::Arc;

use shared_errors::Result;
use shared_types::provider::{ProviderKind, ProviderRepository};
use store::{RecordId, SqlStore, StoredProviderKind};
use workspace_runtime::gitvane_account::{GitVaneAccountService, WatchHint, WatchHints};
use workspace_runtime::pull_request_offline::find_offline_repository;

use super::{RepositoryRuntime, RuntimeFuture, run_on};

pub async fn resolve_hint(store: &SqlStore, hint: WatchHint) -> Result<Option<Vec<RecordId>>> {
    let WatchHint::Repository(hint) = hint else { return Ok(None) };
    let kind = match hint.kind {
        ProviderKind::GitHub => StoredProviderKind::GitHub,
        ProviderKind::GitLab => StoredProviderKind::GitLab,
    };
    let mut repositories = Vec::new();
    for account in store.list_provider_accounts().await? {
        if account.provider_kind == kind
            && let Some(repository) = store
                .find_provider_repository_by_remote_id(account.id, hint.remote_id.clone())
                .await?
        {
            repositories.push(repository.id);
        }
    }
    Ok(Some(repositories))
}

impl RepositoryRuntime {
    pub async fn start_watch(&self, service: Arc<GitVaneAccountService>) -> Result<WatchHints> {
        service.start_watch(self.providers()?.sync).await
    }

    pub fn watch_repositories(
        &self,
        hint: Option<WatchHint>,
        open: Vec<ProviderRepository>,
    ) -> RuntimeFuture<(Option<Vec<RecordId>>, Vec<RecordId>)> {
        let providers = self.providers();
        run_on(&self.handle, async move {
            let providers = providers?;
            let env = &providers.environment;
            let store = env.store();
            let targets = match hint {
                Some(hint) => {
                    let targets = resolve_hint(store, hint).await?;
                    if targets.is_none() {
                        store.invalidate_pull_request_lists().await?;
                    }
                    providers.sync.refresh_open_reviews(targets.as_deref())?;
                    targets
                }
                None => Some(Vec::new()),
            };
            let mut ids = Vec::new();
            for repo in open {
                let account =
                    crate::pull_requests::connected_account(env, &repo.connection_id).await?;
                ids.push(find_offline_repository(store, &account, &repo.remote_id).await?.id);
            }
            Ok((targets, ids))
        })
    }
}

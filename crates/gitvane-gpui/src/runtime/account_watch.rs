use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderRepository};
use store::{RecordId, SqlStore, StoredProviderKind};
use workspace_runtime::gitvane_account::{GitVaneAccountService, WatchHint, WatchHints};

use super::{RepositoryRuntime, RuntimeFuture, run_on};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WatchRepository {
    pub id: String,
    pub account_id: String,
    pub remote_id: String,
}

impl WatchRepository {
    pub fn matches_open(&self, account_id: &str, remote_id: &str) -> bool {
        self.account_id == account_id && self.remote_id == remote_id
    }
}

pub async fn resolve_watch_hint(
    store: &SqlStore,
    hint: WatchHint,
    open: Option<(String, String)>,
) -> Result<Vec<WatchRepository>> {
    let accounts = match hint {
        WatchHint::Repository(hint) => {
            let kind = match hint.kind {
                ProviderKind::GitHub => StoredProviderKind::GitHub,
                ProviderKind::GitLab => StoredProviderKind::GitLab,
            };
            store
                .list_provider_accounts()
                .await?
                .into_iter()
                .filter(|account| account.provider_kind == kind)
                .map(|account| (account.id, hint.remote_id.clone()))
                .collect()
        }
        WatchHint::RefreshEverything => {
            let mut accounts = Vec::new();
            if let Some((account, remote)) = open {
                accounts.push((RecordId::parse(&account)?, remote));
            }
            accounts
        }
    };
    let mut repositories = Vec::new();
    for (account, remote) in accounts {
        if let Some(repository) =
            store.find_provider_repository_by_remote_id(account, remote).await?
        {
            repositories.push(WatchRepository {
                id: repository.id.as_str().to_owned(),
                account_id: repository.provider_account_id.as_str().to_owned(),
                remote_id: repository.remote_repository_id,
            });
        }
    }
    Ok(repositories)
}

impl RepositoryRuntime {
    pub fn report_watch_failure(&self, error: Error) {
        tracing::warn!(%error);
        if let Err(error) = self.providers().and_then(|providers| {
            providers
                .sync
                .report_saas(workspace_runtime::pull_request_sync_coordinator::SaasState::Down)
        }) {
            tracing::warn!(%error);
        }
    }

    pub fn start_account_watch(
        &self,
        service: Arc<GitVaneAccountService>,
    ) -> RuntimeFuture<WatchHints> {
        let providers = self.providers();
        run_on(&self.handle, async move { service.start_watch(providers?.sync).await })
    }

    pub fn watch_repositories(
        &self,
        hint: WatchHint,
        open: Option<ProviderRepository>,
    ) -> RuntimeFuture<Vec<WatchRepository>> {
        let providers = self.providers();
        run_on(&self.handle, async move {
            let providers = providers?;
            let mut identity = None;
            if let Some(open) = open
                && let Some(account) =
                    providers.environment.provider().connected_account_id(&open.connection_id).await
            {
                identity = Some((account, open.remote_id));
            }
            resolve_watch_hint(providers.environment.store(), hint, identity).await
        })
    }

    pub fn refresh_watch_repository(
        &self,
        repository: WatchRepository,
        open: Option<ProviderRepository>,
    ) -> RuntimeFuture<Option<ProviderRepository>> {
        let providers = self.providers();
        run_on(&self.handle, async move {
            let providers = providers?;
            providers.sync.refresh_open_reviews(&repository.id)?;
            let Some(open) = open else { return Ok(None) };
            let account =
                providers.environment.provider().connected_account_id(&open.connection_id).await;
            Ok(account
                .filter(|account| repository.matches_open(account, &open.remote_id))
                .map(|_| open))
        })
    }
}

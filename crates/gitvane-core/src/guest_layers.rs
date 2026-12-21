use std::sync::Arc;

use providers::contract::auth::{ApiCredentialStore, OsApiCredentialStore};
use providers::guest_layers::{
    GuestLayerFetcher, GuestRegistryCredentialFuture, GuestRegistryCredentials,
    package_access_required,
};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::SpendCaller;
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderDeployment, ProviderKind};

use crate::provider_adapter::{AdapterCredential, restore_adapter};
use crate::provider_commands::profile_scope;

struct ConnectedGitHubCredential(Arc<store::SqlStore>);

impl GuestRegistryCredentials for ConnectedGitHubCredential {
    fn credential(&self) -> GuestRegistryCredentialFuture<'_> {
        Box::pin(async move {
            let profile = store::list_provider_profiles(&self.0)?
                .profiles
                .into_iter()
                .find(|profile| {
                    profile.account.kind == ProviderKind::GitHub
                        && profile.account.deployment == ProviderDeployment::Cloud
                })
                .ok_or_else(package_access_required)?;
            let token = if profile.oauth.is_some() {
                let sessions = crate::provider_accounts::session_dependencies(
                    Arc::clone(&self.0),
                    Arc::new(OsOAuthCredentialStore),
                )?;
                let restored = restore_adapter(
                    &profile,
                    AdapterCredential::Stored {
                        credentials: &OsApiCredentialStore,
                        sessions: &sessions,
                    },
                    SpendCaller::ManualRefresh,
                )?;
                restored.session.ok_or(Error::OAuthSessionUnavailable)?.access_token().await?
            } else {
                OsApiCredentialStore.load(&profile_scope(&profile)?)?
            };
            Ok((profile.account.login, token))
        })
    }
}

pub fn fetcher(store: Arc<store::SqlStore>) -> Result<GuestLayerFetcher> {
    Ok(GuestLayerFetcher::new()?.with_credentials(Arc::new(ConnectedGitHubCredential(store))))
}

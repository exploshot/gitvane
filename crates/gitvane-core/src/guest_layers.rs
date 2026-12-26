use std::path::PathBuf;
use std::sync::Arc;

use futures_util::{StreamExt, stream};
use providers::contract::auth::{ApiCredentialStore, OsApiCredentialStore};
use providers::guest_layers::{
    GuestLayerFetcher, GuestRegistryCredentialStream, GuestRegistryCredentials,
};
use providers::oauth::config::GITHUB_PACKAGE_SCOPE;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{SpendCaller, origin::InstanceOrigin};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderDeployment, ProviderKind, ProviderProfile};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::preview_guest_layers::ScheduledGuestLayers;

use crate::provider_adapter::{AdapterCredential, restore_adapter};
use crate::provider_commands::profile_scope;

struct ConnectedGitHubCredential(Arc<store::SqlStore>);

fn github_profiles(store: &store::SqlStore) -> Result<Vec<ProviderProfile>> {
    let github = InstanceOrigin::parse(providers::oauth::config::api_origin(ProviderKind::GitHub))?;
    let mut profiles = Vec::new();
    for profile in store::list_provider_profiles(store)?.profiles {
        if profile.account.kind == ProviderKind::GitHub
            && profile.account.deployment == ProviderDeployment::Cloud
            && InstanceOrigin::parse(&profile.account.api_origin)? == github
        {
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

pub fn package_access_lacking(store: &store::SqlStore) -> Result<bool> {
    let profiles = github_profiles(store)?;
    Ok(!profiles.is_empty()
        && profiles.iter().all(|profile| {
            profile.oauth.as_ref().is_some_and(|grant| {
                !grant.scopes.iter().any(|scope| scope == GITHUB_PACKAGE_SCOPE)
            })
        }))
}

impl GuestRegistryCredentials for ConnectedGitHubCredential {
    fn credentials(&self) -> Result<GuestRegistryCredentialStream<'_>> {
        let profiles = github_profiles(&self.0)?;
        Ok(Box::pin(stream::iter(profiles).then(move |profile| async move {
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
        })))
    }
}

pub fn fetcher(store: Arc<store::SqlStore>) -> Result<GuestLayerFetcher> {
    Ok(GuestLayerFetcher::new()?.with_credentials(Arc::new(ConnectedGitHubCredential(store))))
}

pub fn preview_layers(
    store: Arc<store::SqlStore>,
    scheduler: GitScheduler,
    data_dir: PathBuf,
) -> ScheduledGuestLayers {
    ScheduledGuestLayers {
        scheduler,
        data_dir,
        fetcher: Box::new(move || Ok(Arc::new(fetcher(Arc::clone(&store))?))),
    }
}

use std::sync::Arc;

use gitvane_core::provider_adapter::{ProviderTransportFactory, SystemProviderTransportFactory};
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::{
    OAuthCredentialEnvelope, OAuthCredentialStore, OsOAuthCredentialStore,
};
use providers::transport::{HttpTransport, SpendCaller};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

struct Credentials;

impl ApiCredentialStore for Credentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        ApiToken::new("fixture-token")
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        panic!("restoring a profile must not save credentials")
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        panic!("restoring a profile must not disconnect credentials")
    }
}

impl OAuthCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> Result<OAuthCredentialEnvelope> {
        Err(Error::MissingCredential { host: scope.id(), username: None })
    }

    fn save(&self, _: &AccountScope, _: &OAuthCredentialEnvelope) -> Result<()> {
        panic!("restoring a PAT profile must not save OAuth credentials")
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        panic!("restoring a PAT profile must not disconnect OAuth credentials")
    }
}

struct Transport(Arc<dyn HttpTransport>);

impl ProviderTransportFactory for Transport {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::clone(&self.0))
    }
}

pub fn github_profile(
    connection_id: impl Into<String>,
    account_id: &str,
    login: &str,
) -> ProviderProfile {
    let (api, web) = ("https://api.github.com:443", "https://github.com:443");
    token_profile(ProviderKind::GitHub, connection_id, account_id, login, api, web)
}

pub fn token_profile(
    kind: ProviderKind,
    connection_id: impl Into<String>,
    account_id: &str,
    login: &str,
    api_origin: &str,
    web_origin: &str,
) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: connection_id.into(),
            kind,
            deployment: ProviderDeployment::Cloud,
            account_id: account_id.to_owned(),
            login: login.to_owned(),
            api_origin: api_origin.to_owned(),
            web_origin: web_origin.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

pub fn deferred_service(
    sql: &Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
) -> Result<ProviderService> {
    ProviderService::deferred_with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        credentials,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemProviderTransportFactory),
        SpendCaller::ManualRefresh,
    )
}

pub async fn restored(
    sql: Arc<store::SqlStore>,
    profile: &ProviderProfile,
    transport: Arc<dyn HttpTransport>,
    caller: SpendCaller,
) -> ProviderService {
    store::put_provider_profile(&sql, profile).expect("profile persisted");
    let service = ProviderService::deferred_with_dependencies(
        Arc::clone(&sql),
        sql,
        Arc::new(Credentials),
        Arc::new(Credentials),
        Arc::new(Transport(transport)),
        caller,
    )
    .expect("provider service");
    let listing = service.restore().await.expect("provider restoration");
    assert_eq!(listing.accounts.len(), 1);
    assert_eq!(listing.accounts[0].connection_id, profile.account.connection_id);
    service
}

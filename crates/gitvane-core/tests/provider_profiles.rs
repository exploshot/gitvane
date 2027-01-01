use std::sync::Arc;

use gitvane_core::provider_adapter::SystemProviderTransportFactory;
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::ApiCredentialStore;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::SpendCaller;
use shared_errors::Result;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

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

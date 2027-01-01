use std::sync::Arc;

use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::{OAuthCredentialEnvelope, OAuthCredentialStore};
use providers::transport::{HttpTransport, SpendCaller};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderProfile;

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

use gitvane_core::provider_accounts::persist_profile_with_credential;
use providers::contract::auth::ApiToken;
use providers::contract::identity;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct Credentials;

impl ApiCredentialStore for Credentials {
    fn load(&self, scope: &identity::AccountScope) -> Result<ApiToken, Error> {
        if scope.account().as_str() == "16" {
            return Err(invalid("API credential is not connected"));
        }
        ApiToken::new("fixture-credential")
    }
    fn save(&self, _: &identity::AccountScope, _: &ApiToken) -> Result<(), Error> {
        Ok(())
    }
    fn disconnect(&self, _: &identity::AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

fn profile(id: u64) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|https://api.github.com:443|{id}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: id.to_string(),
            login: format!("reviewer-{id}"),
            api_origin: "https://api.github.com:443".into(),
            web_origin: "https://github.com:443".into(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

#[tokio::test]
async fn unavailable_profiles_reserve_capacity_before_a_credential_is_written() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let database =
        Arc::new(store::open_app_sql_store(&directory.path().join("app")).expect("database"));
    for id in 1..=store::PROVIDER_PROFILE_LIMIT {
        store::put_provider_profile(&database, &profile(id)).expect("saved profile");
    }
    let service = ProviderService::with_credentials(
        Arc::clone(&database),
        Arc::clone(&database),
        Arc::new(Credentials),
    )
    .expect("restored service");
    let listing = service.accounts().await.unwrap();
    assert_eq!(listing.accounts.len(), 15);
    assert_eq!(listing.unavailable.len(), 1);
    let writes = AtomicUsize::new(0);
    let result = persist_profile_with_credential(&database, &profile(17), || {
        writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    assert!(matches!(result, Err(Error::Store { .. })));
    assert_eq!(writes.load(Ordering::SeqCst), 0);
    assert_eq!(store::list_provider_profiles(&database).expect("profiles").profiles.len(), 16);
    persist_profile_with_credential(&database, &profile(16), || {
        writes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    })
    .expect("reconnecting an existing profile does not consume another slot");
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(store::list_provider_profiles(&database).expect("profiles").profiles.len(), 16);
}

use providers::contract::auth::ApiToken;
use providers::contract::identity;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

struct Credentials(AtomicUsize);
impl ApiCredentialStore for Credentials {
    fn load(&self, _: &identity::AccountScope) -> Result<ApiToken, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        ApiToken::new("fixture-token")
    }
    fn save(&self, _: &identity::AccountScope, _: &ApiToken) -> Result<(), Error> {
        Ok(())
    }
    fn disconnect(&self, _: &identity::AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

#[tokio::test]
async fn startup_never_opens_the_keychain_before_explicit_account_restoration() {
    let directory = tempfile::tempdir().unwrap();
    let database =
        Arc::new(store::open_app_sql_store(&directory.path().join("profiles-app")).unwrap());
    let profile: ProviderProfile = serde_json::from_value(serde_json::json!({
        "account": { "connectionId": "github|https://api.github.com:443|1", "kind": "gitHub",
            "deployment": "cloud", "accountId": "1", "login": "fixture-user",
            "apiOrigin": "https://api.github.com:443", "webOrigin": "https://github.com:443", "serverVersion": null },
        "tokenKind": "personalAccess", "proxy": null, "trustedRootPem": null
    })).unwrap();
    store::put_provider_profile(&database, &profile).unwrap();
    let credentials = Arc::new(Credentials(AtomicUsize::new(0)));
    let service = ProviderService::deferred_with_credentials(
        database,
        Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap()),
        credentials.clone(),
    )
    .unwrap();
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
    assert!(service.accounts().await.unwrap().accounts.is_empty());
    let listing = service.restore().await.unwrap();
    assert_eq!(credentials.0.load(Ordering::SeqCst), 1);
    assert_eq!(listing.accounts.len(), 1);
    assert!(listing.unavailable.is_empty());
    assert_eq!(listing.accounts[0].connection_id, profile.account.connection_id);
}

#[test]
fn failed_background_restore_is_rearmed_for_a_later_account_read() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let service = ProviderService::deferred_with_credentials(
        Arc::clone(&database),
        database,
        Arc::new(Credentials(AtomicUsize::new(0))),
    )
    .unwrap();

    assert!(service.begin_restore());
    assert!(!service.begin_restore());
    service.finish_restore(false);
    assert!(service.begin_restore());
    service.finish_restore(true);
    assert!(!service.begin_restore());
    service.allow_retry();
    assert!(service.begin_restore());
}

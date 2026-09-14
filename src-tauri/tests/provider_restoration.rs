use std::collections::HashSet;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

use ngg::provider_commands::ProviderService;
use providers::contract::{
    auth::{ApiCredentialStore, ApiToken},
    identity::AccountScope,
};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

#[derive(Default)]
struct Credentials {
    present: Mutex<HashSet<String>>,
    loaded: Mutex<Vec<String>>,
    fail_disconnect: AtomicBool,
}
impl ApiCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> Result<ApiToken> {
        self.loaded.lock().unwrap().push(scope.id());
        if !self.present.lock().unwrap().contains(&scope.id()) {
            return Err(Error::Provider {
                provider: "fixture".into(),
                detail: "API credential is not connected".into(),
            });
        }
        ApiToken::new("fixture-credential-never-in-profile")
    }
    fn save(&self, scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        self.present.lock().unwrap().insert(scope.id());
        Ok(())
    }
    fn disconnect(&self, scope: &AccountScope) -> Result<()> {
        if self.fail_disconnect.load(Ordering::SeqCst) {
            return Err(Error::Provider {
                provider: "fixture".into(),
                detail: "Keychain is locked".into(),
            });
        }
        self.present.lock().unwrap().remove(&scope.id());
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
async fn reopening_restores_exact_account_credentials_and_keeps_missing_profiles_visible() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("store.redb");
    let database = store::open_or_create(&path).unwrap();
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    drop(database);
    let database = Arc::new(store::open_or_create(&path).unwrap());
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service =
        ProviderService::with_credentials(Arc::clone(&database), credentials.clone()).unwrap();
    let listing = service.accounts().await;
    assert_eq!(listing.accounts.len(), 1);
    assert_eq!(listing.unavailable.len(), 1);
    assert_eq!(listing.accounts[0].connection_id, profile(1).account.connection_id);
    assert_eq!(listing.unavailable[0].connection_id, profile(2).account.connection_id);
    assert!(listing.unavailable[0].can_disconnect);
    assert_eq!(
        *credentials.loaded.lock().unwrap(),
        vec![profile(1).account.connection_id, profile(2).account.connection_id]
    );
    assert!(!serde_json::to_string(&listing)
        .unwrap()
        .contains("fixture-credential-never-in-profile"));
    credentials.present.lock().unwrap().insert(profile(2).account.connection_id);
    let retried = service.restore().await.unwrap();
    assert_eq!(retried.accounts.len(), 2);
    assert!(retried.unavailable.is_empty());
}

#[tokio::test]
async fn corrupt_profile_does_not_hide_a_valid_restored_account_or_touch_its_credential() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("store.redb")).unwrap());
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(store::PROVIDER_PROFILES_TABLE)
            .unwrap()
            .insert("corrupt", &[99_u8][..])
            .unwrap();
    }
    write.commit().unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service = ProviderService::with_credentials(database, credentials.clone()).unwrap();
    let listing = service.accounts().await;
    assert_eq!(listing.accounts.len(), 1);
    assert_eq!(listing.unavailable.len(), 1);
    assert_eq!(listing.unavailable[0].connection_id, "corrupt");
    assert!(!listing.unavailable[0].can_disconnect);
    assert_eq!(*credentials.loaded.lock().unwrap(), vec![profile(1).account.connection_id]);
}

#[tokio::test]
async fn disconnect_removes_profile_and_keychain_and_allows_already_missing_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("store.redb")).unwrap());
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service =
        ProviderService::with_credentials(Arc::clone(&database), credentials.clone()).unwrap();
    assert_eq!(service.accounts().await.accounts.len(), 1);
    assert_eq!(service.accounts().await.unavailable.len(), 1);
    for id in [1, 2] {
        service.disconnect(&profile(id).account.connection_id).await.unwrap();
    }
    assert_eq!(credentials.present.lock().unwrap().len(), 0);
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 0);
    let listing = service.restore().await.unwrap();
    assert_eq!(listing.accounts.len(), 0);
    assert_eq!(listing.unavailable.len(), 0);
}

#[tokio::test]
async fn failed_keychain_disconnect_keeps_profile_and_reports_an_unavailable_account() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("store.redb")).unwrap());
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    credentials.fail_disconnect.store(true, Ordering::SeqCst);
    let service =
        ProviderService::with_credentials(Arc::clone(&database), credentials.clone()).unwrap();
    assert_eq!(service.accounts().await.accounts.len(), 1);
    assert!(service.disconnect(&profile(1).account.connection_id).await.is_err());
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 1);
    assert_eq!(credentials.present.lock().unwrap().len(), 1);
    let listing = service.accounts().await;
    assert_eq!(listing.accounts.len(), 0);
    assert_eq!(listing.unavailable.len(), 1);
    assert!(listing.unavailable[0].detail.contains("Keychain is locked"));
    credentials.fail_disconnect.store(false, Ordering::SeqCst);
    service.disconnect(&profile(1).account.connection_id).await.unwrap();
    assert_eq!(store::list_provider_profiles(&database).unwrap().profiles.len(), 0);
}

#[tokio::test]
async fn repeated_restore_reuses_live_connections_without_rereading_the_keychain() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("store.redb")).unwrap());
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let credentials = Arc::new(Credentials::default());
    for id in [1, 2] {
        credentials.present.lock().unwrap().insert(profile(id).account.connection_id);
    }
    let service =
        ProviderService::with_credentials(Arc::clone(&database), credentials.clone()).unwrap();
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);

    let first = service.restore().await.unwrap();
    assert_eq!(first.accounts.len(), 2);
    assert!(first.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);

    let second = service.restore().await.unwrap();
    assert_eq!(second.accounts.len(), 2);
    assert!(second.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn restore_retries_missing_credentials_but_never_reloads_connected_ones() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("store.redb")).unwrap());
    for id in [1, 2] {
        store::put_provider_profile(&database, &profile(id)).unwrap();
    }
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service =
        ProviderService::with_credentials(Arc::clone(&database), credentials.clone()).unwrap();
    assert_eq!(credentials.loaded.lock().unwrap().len(), 2);

    let first = service.restore().await.unwrap();
    assert_eq!(first.accounts.len(), 1);
    assert_eq!(first.unavailable.len(), 1);
    assert_eq!(credentials.loaded.lock().unwrap().len(), 3);

    credentials.present.lock().unwrap().insert(profile(2).account.connection_id);
    let second = service.restore().await.unwrap();
    assert_eq!(second.accounts.len(), 2);
    assert!(second.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn disconnect_drops_the_cached_connection_so_restore_cannot_resurrect_it() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("store.redb")).unwrap());
    store::put_provider_profile(&database, &profile(1)).unwrap();
    let credentials = Arc::new(Credentials::default());
    credentials.present.lock().unwrap().insert(profile(1).account.connection_id.clone());
    let service =
        ProviderService::with_credentials(Arc::clone(&database), credentials.clone()).unwrap();
    assert_eq!(credentials.loaded.lock().unwrap().len(), 1);
    assert_eq!(service.restore().await.unwrap().accounts.len(), 1);
    assert_eq!(credentials.loaded.lock().unwrap().len(), 1);

    service.disconnect(&profile(1).account.connection_id).await.unwrap();
    let after = service.restore().await.unwrap();
    assert_eq!(after.accounts.len(), 0);
    assert!(after.unavailable.is_empty());
    assert_eq!(credentials.loaded.lock().unwrap().len(), 1);
}

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gitvane_core::provider_accounts::persist_pat_profile_with_credential;
use gitvane_core::provider_commands::profile_scope;
use providers::contract::auth::ApiToken;
use providers::contract::identity;
use providers::contract::time::{Clock, SystemClock};
use providers::oauth::secret::{OAuthCredentialBinding, OAuthCredentialEnvelope, OAuthSecret};
use providers::oauth::session::OAuthSession;

use super::*;

#[derive(Default)]
struct Credentials {
    entries: Mutex<HashMap<String, OAuthCredentialEnvelope>>,
    fail_delete: AtomicBool,
    loads: AtomicUsize,
}
impl OAuthCredentialStore for Credentials {
    fn load(&self, scope: &identity::AccountScope) -> Result<OAuthCredentialEnvelope, Error> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        self.entries
            .lock()
            .unwrap()
            .get(&scope.id())
            .cloned()
            .ok_or_else(|| invalid("missing fixture credential"))
    }
    fn save(
        &self,
        scope: &identity::AccountScope,
        envelope: &OAuthCredentialEnvelope,
    ) -> Result<(), Error> {
        self.entries.lock().unwrap().insert(scope.id(), envelope.clone());
        Ok(())
    }
    fn disconnect(&self, scope: &identity::AccountScope) -> Result<(), Error> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(invalid("fixture deletion failed"));
        }
        self.entries.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}
struct NoLegacyCredential;
impl ApiCredentialStore for NoLegacyCredential {
    fn load(&self, _: &identity::AccountScope) -> Result<ApiToken, Error> {
        Err(invalid("no legacy token"))
    }
    fn save(&self, _: &identity::AccountScope, _: &ApiToken) -> Result<(), Error> {
        panic!("OAuth must not save a legacy token")
    }
    fn disconnect(&self, _: &identity::AccountScope) -> Result<(), Error> {
        Ok(())
    }
}
struct Fixture {
    _directory: tempfile::TempDir,
    database: Arc<store::SqlStore>,
    credentials: Arc<Credentials>,
    service: ProviderService,
    id: String,
}
impl Fixture {
    fn new(kind: ProviderKind, read_only: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let database =
            Arc::new(store::open_app_sql_store(&directory.path().join("profiles-app")).unwrap());
        let (api, web, prefix, grant, scopes) = match kind {
            ProviderKind::GitHub => (
                "https://api.github.com:443",
                "https://github.com:443",
                "github",
                ProviderOAuthGrant::DeviceCode,
                vec!["repo".into(), "read:user".into()],
            ),
            ProviderKind::GitLab => (
                "https://gitlab.com:443/api/v4",
                "https://gitlab.com:443",
                "gitlab",
                ProviderOAuthGrant::AuthorizationCodePkce,
                vec![if read_only { "read_api".into() } else { "api".into() }],
            ),
        };
        let id = format!("{prefix}|{api}|1");
        let profile = ProviderProfile {
            account: ProviderAccount {
                connection_id: id.clone(),
                kind,
                deployment: ProviderDeployment::Cloud,
                account_id: "1".into(),
                login: "fixture-user".into(),
                api_origin: api.into(),
                web_origin: web.into(),
                server_version: None,
            },
            token_kind: ProviderTokenKind::OAuth,
            proxy: None,
            trusted_root_pem: None,
            oauth: Some(ProviderOAuthGrantRecord {
                grant,
                client_id: "fixture-public-client-id".into(),
                scopes,
                expires_at: None,
                refreshable: false,
            }),
        };
        let scope = profile_scope(&profile).unwrap();
        let credentials = Arc::new(Credentials::default());
        let envelope = OAuthCredentialEnvelope::new(
            OAuthSecret::new("fixture-access").unwrap(),
            None,
            SystemClock.unix_seconds().unwrap(),
            None,
            OAuthCredentialBinding {
                scope_id: scope.id(),
                client_id: "fixture-public-client-id".into(),
                grant,
            },
        );
        credentials.save(&scope, &envelope).unwrap();
        store::put_provider_profile(&database, &profile).unwrap();
        let service = ProviderService::with_stores(
            database.clone(),
            Arc::new(store::open_app_sql_store(&directory.path().join("app")).unwrap()),
            Arc::new(NoLegacyCredential),
            credentials.clone(),
        )
        .unwrap();
        Self { _directory: directory, database, credentials, service, id }
    }
    async fn session(&self) -> Arc<OAuthSession> {
        self.service.state.lock().await.connections.get(&self.id).unwrap().session.clone().unwrap()
    }
}

#[tokio::test]
async fn restoring_reuses_live_adapters_and_keeps_the_same_keychain_envelope() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    let live = fixture.session().await;
    assert!(live.access_token().await.is_ok());
    assert_eq!(fixture.credentials.loads.load(Ordering::SeqCst), 1);
    let listing = fixture.service.restore().await.unwrap();
    assert_eq!(listing.accounts.len(), 1);
    assert!(listing.unavailable.is_empty());
    assert!(live.access_token().await.is_ok());
    let replacement = fixture.session().await;
    assert!(Arc::ptr_eq(&live, &replacement));
    assert_eq!(fixture.credentials.loads.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.credentials.entries.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn disconnect_retires_retained_adapters_and_removes_both_profile_and_secret() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    let retained = fixture.session().await;
    fixture.service.disconnect(&fixture.id).await.unwrap();
    assert!(retained.access_token().await.is_err());
    assert!(fixture.service.accounts().await.unwrap().accounts.is_empty());
    assert!(fixture.credentials.entries.lock().unwrap().is_empty());
    assert!(store::get_provider_profile(&fixture.database, &fixture.id).unwrap().is_none());
}

#[tokio::test]
async fn failed_keychain_deletion_retires_the_session_until_retry() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    let retained = fixture.session().await;
    fixture.credentials.fail_delete.store(true, Ordering::SeqCst);
    assert!(fixture.service.disconnect(&fixture.id).await.is_err());
    assert!(retained.access_token().await.is_err());
    let listing = fixture.service.accounts().await.unwrap();
    assert!(listing.accounts.is_empty());
    assert_eq!(listing.unavailable.len(), 1);
    assert_eq!(listing.unavailable[0].connection_id, fixture.id);
    assert!(listing.unavailable[0].can_disconnect);
    fixture.credentials.fail_delete.store(false, Ordering::SeqCst);
    fixture.service.disconnect(&fixture.id).await.unwrap();
    assert!(retained.access_token().await.is_err());
    let listing = fixture.service.accounts().await.unwrap();
    assert!(listing.accounts.is_empty());
    assert!(listing.unavailable.is_empty());
    assert!(fixture.credentials.entries.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_validator_cleanup_after_oauth_disconnect_marks_account_unavailable() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    let retained = fixture.session().await;
    let initial = fixture.service.accounts().await.unwrap();
    assert_eq!(initial.accounts.len(), 1);
    assert_eq!(fixture.credentials.entries.lock().unwrap().len(), 1);
    fixture.service.sql.close().await.unwrap();

    assert!(matches!(fixture.service.disconnect(&fixture.id).await, Err(Error::Store { .. })));
    assert!(retained.access_token().await.is_err());
    assert_eq!(fixture.credentials.entries.lock().unwrap().len(), 1);
    let listing = fixture.service.accounts().await.unwrap();
    assert!(listing.accounts.is_empty());
    assert_eq!(listing.unavailable.len(), 1);
    assert_eq!(listing.unavailable[0].connection_id, fixture.id);
    assert!(listing.unavailable[0].can_disconnect);
    assert!(store::get_provider_profile(&fixture.database, &fixture.id).unwrap().is_some());
}

#[tokio::test]
async fn restored_gitlab_read_only_sessions_never_offer_review_writes() {
    for (kind, read_only, allowed) in [
        (ProviderKind::GitHub, false, true),
        (ProviderKind::GitLab, false, true),
        (ProviderKind::GitLab, true, false),
    ] {
        let fixture = Fixture::new(kind, read_only);
        let state = fixture.service.state.lock().await;
        assert_eq!(state.connections.len(), 1);
        assert_eq!(state.connections.get(&fixture.id).unwrap().can_review(), allowed);
    }
}

#[tokio::test]
async fn pat_replacement_removes_durable_oauth_even_without_a_live_connection() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    fixture.session().await.retire().await.unwrap();
    fixture.service.state.lock().await.connections.clear();
    assert!(fixture.service.accounts().await.unwrap().accounts.is_empty());
    assert_eq!(fixture.credentials.entries.lock().unwrap().len(), 1);
    let mut profile = store::get_provider_profile(&fixture.database, &fixture.id).unwrap().unwrap();
    profile.oauth = None;
    profile.token_kind = ProviderTokenKind::PersonalAccess;
    let writes = AtomicUsize::new(0);
    persist_pat_profile_with_credential(
        &fixture.database,
        &profile,
        fixture.credentials.as_ref(),
        || {
            assert_eq!(fixture.credentials.entries.lock().unwrap().len(), 1);
            writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert!(fixture.credentials.entries.lock().unwrap().is_empty());
    let stored = store::get_provider_profile(&fixture.database, &fixture.id).unwrap().unwrap();
    assert!(stored.oauth.is_none());
    assert_eq!(stored.token_kind, ProviderTokenKind::PersonalAccess);
}

#[tokio::test]
async fn failed_oauth_cleanup_keeps_the_old_profile_discoverable_until_retry() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    fixture.session().await.retire().await.unwrap();
    let mut profile = store::get_provider_profile(&fixture.database, &fixture.id).unwrap().unwrap();
    profile.oauth = None;
    profile.token_kind = ProviderTokenKind::PersonalAccess;
    let writes = AtomicUsize::new(0);
    fixture.credentials.fail_delete.store(true, Ordering::SeqCst);
    let result = persist_pat_profile_with_credential(
        &fixture.database,
        &profile,
        fixture.credentials.as_ref(),
        || {
            writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::Store { operation: "replace_oauth_credential", .. })));
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.credentials.entries.lock().unwrap().len(), 1);
    assert!(
        store::get_provider_profile(&fixture.database, &fixture.id)
            .unwrap()
            .unwrap()
            .oauth
            .is_some()
    );
    fixture.credentials.fail_delete.store(false, Ordering::SeqCst);
    persist_pat_profile_with_credential(
        &fixture.database,
        &profile,
        fixture.credentials.as_ref(),
        || {
            writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(writes.load(Ordering::SeqCst), 2);
    assert!(fixture.credentials.entries.lock().unwrap().is_empty());
    assert!(
        store::get_provider_profile(&fixture.database, &fixture.id)
            .unwrap()
            .unwrap()
            .oauth
            .is_none()
    );
}

#[tokio::test]
async fn legacy_pat_replacement_does_not_probe_unrelated_oauth_storage() {
    let fixture = Fixture::new(ProviderKind::GitHub, false);
    let mut profile = store::get_provider_profile(&fixture.database, &fixture.id).unwrap().unwrap();
    profile.oauth = None;
    profile.token_kind = ProviderTokenKind::PersonalAccess;
    store::put_provider_profile(&fixture.database, &profile).unwrap();
    fixture.credentials.entries.lock().unwrap().clear();
    fixture.credentials.fail_delete.store(true, Ordering::SeqCst);
    let writes = AtomicUsize::new(0);
    persist_pat_profile_with_credential(
        &fixture.database,
        &profile,
        fixture.credentials.as_ref(),
        || {
            writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(writes.load(Ordering::SeqCst), 1);
    assert_eq!(store::list_provider_profiles(&fixture.database).unwrap().profiles.len(), 1);
    assert!(fixture.credentials.entries.lock().unwrap().is_empty());
}

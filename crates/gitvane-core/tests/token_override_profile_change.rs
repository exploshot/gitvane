use crate::provider_service_support;
use providers::transport::SpendCaller;
use std::sync::Arc;

use gitvane_core::provider_service::{OAUTH_TOKEN_OVERRIDE_UNSUPPORTED, ProviderService};
use shared_errors::Error;
use shared_types::provider::{ProviderOAuthGrant, ProviderOAuthGrantRecord, ProviderTokenKind};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1634";

#[tokio::test]
async fn token_override_refuses_profile_changed_to_oauth_before_restoration() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let mut profile = provider_service_support::github_profile(CONNECTION_ID, "1634", "reviewer");
    store::put_provider_profile(&sql, &profile).expect("personal token profile");
    let service =
        ProviderService::new(Arc::clone(&sql), Arc::clone(&sql), SpendCaller::ManualRefresh)
            .expect("service");
    let initial = store::list_provider_profiles(&sql).expect("initial profiles");
    assert_eq!(initial.profiles.len(), 1);
    assert_eq!(initial.profiles[0].token_kind, ProviderTokenKind::PersonalAccess);

    profile.token_kind = ProviderTokenKind::OAuth;
    profile.oauth = Some(ProviderOAuthGrantRecord {
        grant: ProviderOAuthGrant::DeviceCode,
        client_id: "test-client".to_owned(),
        scopes: vec!["repo".to_owned()],
        expires_at: None,
        refreshable: false,
    });
    store::put_provider_profile(&sql, &profile).expect("OAuth profile");

    let error = service
        .restore_with_personal_access(CONNECTION_ID)
        .await
        .expect_err("OAuth profile must refuse token override");
    assert!(matches!(
        error,
        Error::Validation { reason } if reason == OAUTH_TOKEN_OVERRIDE_UNSUPPORTED
    ));
    let accounts = service.accounts().await.expect("unchanged account state");
    assert!(accounts.accounts.is_empty());
    assert!(accounts.unavailable.is_empty());
}

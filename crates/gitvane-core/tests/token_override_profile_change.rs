use providers::transport::SpendCaller;
use std::sync::Arc;

use gitvane_core::provider_service::{OAUTH_TOKEN_OVERRIDE_UNSUPPORTED, ProviderService};
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderOAuthGrant,
    ProviderOAuthGrantRecord, ProviderProfile, ProviderTokenKind,
};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1634";

#[tokio::test]
async fn token_override_refuses_profile_changed_to_oauth_before_restoration() {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let mut profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1634".to_owned(),
            login: "reviewer".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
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

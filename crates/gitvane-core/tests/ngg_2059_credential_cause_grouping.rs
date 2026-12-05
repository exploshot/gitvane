use providers::transport::SpendCaller;
use std::sync::Arc;

use gitvane_core::provider_adapter::SystemProviderTransportFactory;
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::OsOAuthCredentialStore;
use shared_errors::{CredentialStoreUnavailableReason, Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

const SAVED_ACCOUNTS: usize = 4;
const MINIMUM_SHARED_CAUSE_ACCOUNTS: usize = 2;

struct FailingCredentials {
    reason: CredentialStoreUnavailableReason,
}

impl ApiCredentialStore for FailingCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        Err(Error::CredentialStoreUnavailable { reason: self.reason })
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

fn profile(number: usize) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|https://api.github.com:443|{number}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: number.to_string(),
            login: format!("reviewer-{number}"),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

async fn unavailable_reasons(
    reason: CredentialStoreUnavailableReason,
) -> Vec<Option<CredentialStoreUnavailableReason>> {
    let directory = tempfile::tempdir().expect("data directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    for number in 1..=SAVED_ACCOUNTS {
        store::put_provider_profile(&sql, &profile(number)).expect("provider profile");
    }
    let service =
        eager_service(&sql, Arc::new(FailingCredentials { reason })).expect("provider service");
    let listing = service.accounts().await.expect("account listing");
    assert!(listing.accounts.is_empty());
    listing.unavailable.iter().map(|entry| entry.credential_store_reason).collect()
}

fn eager_service(
    sql: &Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
) -> Result<ProviderService> {
    ProviderService::with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        credentials,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemProviderTransportFactory),
        SpendCaller::ManualRefresh,
    )
}

#[tokio::test]
async fn saved_accounts_without_a_secret_service_share_one_named_cause() {
    let reasons = unavailable_reasons(CredentialStoreUnavailableReason::ServiceMissing).await;
    assert!(reasons.len() >= MINIMUM_SHARED_CAUSE_ACCOUNTS);
    assert_eq!(reasons.len(), SAVED_ACCOUNTS);
    let distinct_causes: std::collections::HashSet<_> = reasons.iter().collect();
    assert_eq!(distinct_causes.len(), 1);
    assert_eq!(reasons[0], Some(CredentialStoreUnavailableReason::ServiceMissing));
}

#[tokio::test]
async fn unrecognised_credential_failure_is_not_reported_as_locked() {
    let reasons = unavailable_reasons(CredentialStoreUnavailableReason::Unrecognised).await;
    assert_eq!(reasons.len(), SAVED_ACCOUNTS);
    assert!(
        reasons
            .iter()
            .all(|reason| *reason == Some(CredentialStoreUnavailableReason::Unrecognised))
    );
}

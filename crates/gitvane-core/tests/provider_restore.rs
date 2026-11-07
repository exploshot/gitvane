use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::dashboard_pull_requests::{
    restore_dashboard_accounts, sweep_dashboard_pull_requests,
};
use gitvane_core::pr_fact_refresh::FactRefreshEmitter;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_restore::{ProviderRestoreGate, ProviderRestoreOutcome};
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use shared_errors::Error;
use shared_types::provider::ProviderProfile;

const STORE_DIRECTORY: &str = "app";
const PROFILE_CONNECTION: &str = "github|https://api.github.com:443|1";

struct CountingCredentials(AtomicUsize);

impl ApiCredentialStore for CountingCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        ApiToken::new("fixture-token")
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<(), Error> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

fn profile() -> ProviderProfile {
    serde_json::from_value(serde_json::json!({
        "account": { "connectionId": PROFILE_CONNECTION, "kind": "gitHub",
            "deployment": "cloud", "accountId": "1", "login": "fixture-user",
            "apiOrigin": "https://api.github.com:443", "webOrigin": "https://github.com:443",
            "serverVersion": null },
        "tokenKind": "personalAccess", "proxy": null, "trustedRootPem": null
    }))
    .expect("provider profile")
}

fn counting_emitter() -> (FactRefreshEmitter, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&count);
    let emit: FactRefreshEmitter = Arc::new(move |_| {
        observed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    (emit, count)
}

#[test]
fn restore_gate_claims_once_and_rearms_after_failure_or_retry() {
    let gate = ProviderRestoreGate::default();
    assert!(!gate.allow_retry());
    assert!(gate.begin());
    assert!(!gate.begin());
    assert!(!gate.allow_retry());
    gate.finish(false);
    assert!(gate.begin());
    gate.finish(true);
    assert!(!gate.begin());
    assert!(gate.allow_retry());
    assert!(gate.begin());
}

#[tokio::test]
async fn restore_once_restores_profiles_a_single_time_until_retry_is_allowed() {
    let directory = tempfile::tempdir().expect("data directory");
    let database = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("store"),
    );
    let profile = profile();
    store::put_provider_profile(&database, &profile).expect("profile stored");
    let credentials = Arc::new(CountingCredentials(AtomicUsize::new(0)));
    let service = ProviderService::deferred_with_credentials(
        Arc::clone(&database),
        database,
        Arc::clone(&credentials) as Arc<dyn ApiCredentialStore>,
    )
    .expect("provider service");
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);

    let ProviderRestoreOutcome::Restored(listing) =
        service.restore_once().await.expect("first restore")
    else {
        panic!("first restore must claim the gate");
    };
    let connections: Vec<&str> =
        listing.accounts.iter().map(|account| account.connection_id.as_str()).collect();
    assert_eq!(connections, vec![PROFILE_CONNECTION]);
    assert_eq!(credentials.0.load(Ordering::SeqCst), 1);

    assert!(matches!(
        service.restore_once().await.expect("second restore"),
        ProviderRestoreOutcome::AlreadyClaimed
    ));
    assert_eq!(credentials.0.load(Ordering::SeqCst), 1);

    assert!(service.allow_restore_retry());
    assert!(matches!(
        service.restore_once().await.expect("retried restore"),
        ProviderRestoreOutcome::Restored(_)
    ));
}

#[tokio::test]
async fn dashboard_restore_and_sweep_run_without_tauri_on_an_empty_profile() {
    let directory = tempfile::tempdir().expect("data directory");
    let store = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("store"),
    );
    let environment = ProviderEnvironment::from_store(Arc::clone(&store)).expect("environment");
    assert!(Arc::ptr_eq(environment.store(), &store));
    let (emit, emitted) = counting_emitter();

    let restored =
        restore_dashboard_accounts(&environment, Arc::clone(&emit)).await.expect("restore");
    assert!(
        matches!(&restored, ProviderRestoreOutcome::Restored(listing) if listing.accounts.is_empty())
    );
    assert!(matches!(
        restore_dashboard_accounts(&environment, Arc::clone(&emit)).await.expect("second restore"),
        ProviderRestoreOutcome::AlreadyClaimed
    ));

    let summary = sweep_dashboard_pull_requests(&environment, emit).await.expect("sweep");
    assert!(summary.accounts.is_empty());
    assert!(!summary.changed);
    assert_eq!(emitted.load(Ordering::SeqCst), 0);
}

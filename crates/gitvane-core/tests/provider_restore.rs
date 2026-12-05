use providers::transport::SpendCaller;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use gitvane_core::dashboard_pull_requests::{
    restore_dashboard_accounts, sweep_dashboard_pull_requests,
};
use gitvane_core::pr_fact_refresh::FactRefreshEmitter;
use gitvane_core::provider_adapter::SystemProviderTransportFactory;
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::provider_restore::{ProviderRestoreGate, ProviderRestoreOutcome};
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::OsOAuthCredentialStore;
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

struct BlockingCredentials {
    entered: Mutex<Option<Sender<()>>>,
    release: Mutex<Receiver<()>>,
}

impl ApiCredentialStore for BlockingCredentials {
    fn load(&self, _: &AccountScope) -> Result<ApiToken, Error> {
        let first = self.entered.lock().expect("entered lock").take();
        if let Some(entered) = first {
            entered.send(()).expect("signal entered");
            self.release.lock().expect("release lock").recv().expect("release");
        }
        ApiToken::new("fixture-token")
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<(), Error> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<(), Error> {
        Ok(())
    }
}

fn deferred_service(
    sql: &Arc<store::SqlStore>,
    credentials: Arc<dyn ApiCredentialStore>,
) -> Result<ProviderService, Error> {
    ProviderService::deferred_with_dependencies(
        Arc::clone(sql),
        Arc::clone(sql),
        credentials,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemProviderTransportFactory),
        SpendCaller::ManualRefresh,
    )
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

#[test]
fn restore_claim_rearms_the_gate_when_dropped_unsettled() {
    let gate = ProviderRestoreGate::default();
    let claim = gate.claim().expect("first claim");
    assert!(gate.claim().is_none());
    drop(claim);
    gate.claim().expect("claim after drop").settle(true);
    assert!(gate.claim().is_none());
    assert!(gate.allow_retry());
    gate.claim().expect("claim after retry").settle(false);
    assert!(gate.claim().is_some());
}

#[tokio::test]
async fn restore_once_rearms_when_cancelled_mid_restore() {
    let directory = tempfile::tempdir().expect("data directory");
    let database = Arc::new(
        store::open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).expect("store"),
    );
    store::put_provider_profile(&database, &profile()).expect("profile stored");
    let (entered_tx, entered_rx) = channel();
    let (release_tx, release_rx) = channel();
    let credentials = Arc::new(BlockingCredentials {
        entered: Mutex::new(Some(entered_tx)),
        release: Mutex::new(release_rx),
    });
    let service = Arc::new(deferred_service(&database, credentials).expect("provider service"));

    let pending = tokio::spawn({
        let service = Arc::clone(&service);
        async move { service.restore_once().await }
    });
    tokio::task::spawn_blocking(move || entered_rx.recv())
        .await
        .expect("entered join")
        .expect("restore reached credentials");
    pending.abort();
    assert!(pending.await.expect_err("restore cancelled").is_cancelled());
    release_tx.send(()).expect("release blocked load");

    assert!(matches!(
        service.restore_once().await.expect("restore after cancel"),
        ProviderRestoreOutcome::Restored(_)
    ));
    assert!(matches!(
        service.restore_once().await.expect("restore after success"),
        ProviderRestoreOutcome::AlreadyClaimed
    ));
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
    let service = deferred_service(&database, Arc::clone(&credentials)).expect("provider service");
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
    let environment =
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment");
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

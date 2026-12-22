use providers::transport::SpendCaller;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::SystemProviderTransportFactory;
use gitvane_core::provider_restore::ProviderRestoreOutcome;
use gitvane_core::provider_service::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::OsOAuthCredentialStore;
use shared_errors::Error;
use shared_types::provider::ProviderProfile;

const STORE_DIRECTORY: &str = "app";
const PROFILE_CONNECTION: &str = "github|https://api.github.com:443|1";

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

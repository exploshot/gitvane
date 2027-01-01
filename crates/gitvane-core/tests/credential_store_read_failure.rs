use crate::provider_service_support;
use std::sync::Arc;

use gitvane_core::provider_accounts::session_dependencies;
use gitvane_core::provider_adapter::{AdapterCredential, restore_adapter};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::SpendCaller;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderProfile;
const API_ORIGIN: &str = "https://api.github.com:443";
const WEB_ORIGIN: &str = "https://github.com:443";
const ACCOUNT_ID: &str = "1046";
const CREDENTIAL_READ_FAILURE: &str = "OS credential store could not read the API credential";

struct FailingCredentialStore;

impl ApiCredentialStore for FailingCredentialStore {
    fn load(&self, _: &providers::contract::identity::AccountScope) -> Result<ApiToken> {
        Err(Error::CredentialFile { reason: CREDENTIAL_READ_FAILURE })
    }

    fn save(&self, _: &providers::contract::identity::AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &providers::contract::identity::AccountScope) -> Result<()> {
        Ok(())
    }
}

fn profile() -> ProviderProfile {
    provider_service_support::github_profile(
        format!("github|{API_ORIGIN}|{ACCOUNT_ID}"),
        ACCOUNT_ID,
        "reviewer",
    )
}

#[test]
fn a_restored_adapter_preserves_credential_store_read_failures() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let sessions = session_dependencies(database, Arc::new(OsOAuthCredentialStore)).unwrap();
    let credential =
        AdapterCredential::Stored { credentials: &FailingCredentialStore, sessions: &sessions };
    let error = restore_adapter(&profile(), credential, SpendCaller::Cli)
        .err()
        .expect("credential store failure must be preserved");
    assert!(matches!(error, Error::CredentialFile { reason: CREDENTIAL_READ_FAILURE }));
}

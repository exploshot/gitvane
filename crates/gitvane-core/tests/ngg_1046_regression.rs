use std::sync::Arc;

use gitvane_core::provider_accounts::session_dependencies;
use gitvane_core::provider_adapter::{AdapterCredential, restore_adapter};
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::SpendCaller;
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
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
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{API_ORIGIN}|{ACCOUNT_ID}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "reviewer".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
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

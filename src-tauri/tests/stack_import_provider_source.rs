use std::sync::Arc;

use gitvane_core::stack_import_binding::StackImportProviderSource;
use ngg::provider_commands::ProviderService;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind as ContractProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use shared_errors::Result;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

const APP_DIRECTORY: &str = "app";
const GITHUB_HOST: &str = "github.com";
const GITLAB_HOST: &str = "gitlab.example";

struct Credentials;

impl ApiCredentialStore for Credentials {
    fn load(&self, _scope: &AccountScope) -> Result<ApiToken> {
        ApiToken::new("fixture-token")
    }

    fn save(&self, _scope: &AccountScope, _token: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _scope: &AccountScope) -> Result<()> {
        Ok(())
    }
}

fn profile(
    kind: ProviderKind,
    contract_kind: ContractProviderKind,
    account_id: &str,
    host: &str,
    api_origin: &str,
) -> ProviderProfile {
    let web_origin = format!("https://{host}");
    let scope = AccountScope::new(
        ProviderInstance::new(
            contract_kind,
            Deployment::SelfHosted,
            InstanceOrigin::parse(api_origin).unwrap(),
            InstanceOrigin::parse(&web_origin).unwrap(),
        ),
        AccountId::new(account_id).unwrap(),
    );
    ProviderProfile {
        account: ProviderAccount {
            connection_id: scope.id(),
            kind,
            deployment: ProviderDeployment::SelfHosted,
            account_id: account_id.to_string(),
            login: "fixture".to_string(),
            api_origin: api_origin.to_string(),
            web_origin,
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

#[tokio::test]
async fn import_source_lists_hosts_without_verifying_unrelated_connections() {
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(&directory.path().join(APP_DIRECTORY)).unwrap());
    let github = profile(
        ProviderKind::GitHub,
        ContractProviderKind::GitHub,
        "1",
        GITHUB_HOST,
        "https://api.github.com",
    );
    let gitlab = profile(
        ProviderKind::GitLab,
        ContractProviderKind::GitLab,
        "2",
        GITLAB_HOST,
        "https://gitlab.example/api/v4",
    );
    store::put_provider_profile(&sql, &github).unwrap();
    store::put_provider_profile(&sql, &gitlab).unwrap();
    let service =
        ProviderService::with_credentials(Arc::clone(&sql), sql, Arc::new(Credentials)).unwrap();
    let accounts = StackImportProviderSource::accounts(&service).await.unwrap();
    assert_eq!(accounts.len(), 2);
    assert!(accounts.iter().any(|account| account.host == GITHUB_HOST));
    assert!(accounts.iter().any(|account| account.host == GITLAB_HOST));
    assert!(accounts.iter().any(|account| account.connection_id == github.account.connection_id));
    assert!(accounts.iter().any(|account| account.connection_id == gitlab.account.connection_id));
}

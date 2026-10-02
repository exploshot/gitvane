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
    deployment: Deployment,
    account_id: &str,
    host: &str,
    api_origin: &str,
) -> ProviderProfile {
    let api = InstanceOrigin::parse(api_origin).unwrap();
    let web = InstanceOrigin::parse(&format!("https://{host}")).unwrap();
    let scope = AccountScope::new(
        ProviderInstance::new(contract_kind, deployment, api.clone(), web.clone()),
        AccountId::new(account_id).unwrap(),
    );
    ProviderProfile {
        account: ProviderAccount {
            connection_id: scope.id(),
            kind,
            deployment: match deployment {
                Deployment::Cloud => ProviderDeployment::Cloud,
                Deployment::SelfHosted => ProviderDeployment::SelfHosted,
            },
            account_id: account_id.to_string(),
            login: "fixture".to_string(),
            api_origin: api.canonical(),
            web_origin: web.canonical(),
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
        Deployment::Cloud,
        "1",
        GITHUB_HOST,
        "https://api.github.com:443",
    );
    let gitlab = profile(
        ProviderKind::GitLab,
        ContractProviderKind::GitLab,
        Deployment::SelfHosted,
        "2",
        GITLAB_HOST,
        "https://gitlab.example:443/api/v4",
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

use std::sync::Arc;

use gitvane_core::provider_accounts::Session;
use gitvane_core::provider_adapter::{ProviderTransportFactory, scope_identity};
use gitvane_core::provider_commands::profile_scope;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::contract::time::SystemClock;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::Result;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use store::{CredentialReference, ProviderAccountRecord, RecordId};

const CONNECTION_ID: &str = "gitlab|https://gitlab.com:443/api/v4|4242";
const TOKEN: &str = "gitlab-token-scope-map-secret";
const USER_PATH: &str = "/api/v4/user";
const TOKEN_SELF_PATH: &str = "/api/v4/personal_access_tokens/self";
const PROJECT_PATH: &str = "/api/v4/projects/team%2Frepo";
const PROJECT_BY_ID_PATH: &str = "/api/v4/projects/42";
const OLD_PATH: &str = "team/old-repo";
const NEW_PATH: &str = "team/new-repo";
const REMOTE_ID: &str = "42";
const CREDENTIAL_REFERENCE: &str = "keychain:gitlab-token-scope-map";
const PROJECT_ID: u64 = 42;
const MAINTAINER_ACCESS_LEVEL: u64 = 40;

fn profile() -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitLab,
            deployment: ProviderDeployment::Cloud,
            account_id: "4242".to_owned(),
            login: "reviewer".to_owned(),
            api_origin: "https://gitlab.com:443/api/v4".to_owned(),
            web_origin: "https://gitlab.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

struct StoredToken;

impl ApiCredentialStore for StoredToken {
    fn load(&self, _: &AccountScope) -> Result<ApiToken> {
        ApiToken::new(TOKEN)
    }

    fn save(&self, _: &AccountScope, _: &ApiToken) -> Result<()> {
        Ok(())
    }

    fn disconnect(&self, _: &AccountScope) -> Result<()> {
        Ok(())
    }
}

struct ScopedGitlab {
    token_scopes: &'static [&'static str],
}

impl HttpTransport for ScopedGitlab {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            let body = match path {
                USER_PATH => serde_json::json!({"id": 4242, "username": "reviewer"}),
                TOKEN_SELF_PATH => {
                    serde_json::json!({"id": 1, "active": true, "scopes": self.token_scopes})
                }
                PROJECT_PATH => serde_json::json!({
                    "id": PROJECT_ID,
                    "path_with_namespace": "team/repo",
                    "default_branch": "main",
                    "web_url": "https://gitlab.com/team/repo",
                    "permissions": {
                        "project_access": {"access_level": MAINTAINER_ACCESS_LEVEL}
                    }
                }),
                PROJECT_BY_ID_PATH => serde_json::json!({
                    "id": PROJECT_ID,
                    "path_with_namespace": NEW_PATH,
                    "default_branch": "main",
                    "web_url": "https://gitlab.com/team/new-repo"
                }),
                other => panic!("unexpected GitLab API path: {other}"),
            };
            Ok(HttpResponse {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: body.to_string().into_bytes(),
            })
        })
    }
}

struct ScopedGitlabFactory {
    token_scopes: &'static [&'static str],
}

impl ProviderTransportFactory for ScopedGitlabFactory {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::new(ScopedGitlab { token_scopes: self.token_scopes }))
    }
}

async fn mapped_can_write(token_scopes: &'static [&'static str]) -> bool {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile()).unwrap();
    let session = Session::open_with_dependencies(
        database,
        CONNECTION_ID,
        None,
        &StoredToken,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemClock),
        &ScopedGitlabFactory { token_scopes },
    )
    .await
    .unwrap();
    session.map("team/repo").await.unwrap().can_write
}

#[tokio::test]
async fn gv_map_clamps_a_read_api_token_to_read_only() {
    assert!(!mapped_can_write(&["read_api"]).await);
}

#[tokio::test]
async fn gv_map_keeps_the_role_permission_for_an_api_scoped_token() {
    assert!(mapped_can_write(&["api"]).await);
}

#[tokio::test]
async fn repo_less_mapping_by_id_succeeds_when_the_account_has_no_cached_project() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let profile = profile();
    store::put_provider_profile(&database, &profile).unwrap();
    let identity = scope_identity(&profile_scope(&profile).unwrap()).unwrap();
    let account = ProviderAccountRecord {
        id: RecordId::generate().unwrap(),
        provider_kind: identity.provider_kind,
        deployment: identity.deployment,
        host: identity.host,
        origin: identity.origin.canonical(),
        remote_account_id: identity.remote_account_id,
        credential_reference: CredentialReference::parse(CREDENTIAL_REFERENCE).unwrap(),
        login: Some(profile.account.login.clone()),
    };
    database.upsert_provider_account(account.clone()).await.unwrap();
    let registered = database
        .find_provider_account_by_natural_key(
            account.provider_kind,
            account.host.clone(),
            account.origin.clone(),
            account.remote_account_id.clone(),
        )
        .await
        .unwrap();
    assert_eq!(registered.map(|record| record.id), Some(account.id.clone()));

    let session = Session::open_with_dependencies(
        Arc::clone(&database),
        CONNECTION_ID,
        None,
        &StoredToken,
        Arc::new(OsOAuthCredentialStore),
        Arc::new(SystemClock),
        &ScopedGitlabFactory { token_scopes: &["api"] },
    )
    .await
    .unwrap();
    let mapped = session.map_linked_with_remote_id(OLD_PATH, Some(REMOTE_ID)).await.unwrap();
    assert_eq!(mapped.repository.remote_id, REMOTE_ID);
    assert_eq!(mapped.repository.full_path, NEW_PATH);
    let stale = mapped.stale_remote_url.unwrap();
    assert_eq!(stale.remote_full_path, OLD_PATH);
    assert_eq!(stale.current_full_path, NEW_PATH);
    let cached = database
        .find_provider_repository_by_remote_id(account.id, REMOTE_ID.to_owned())
        .await
        .unwrap();
    assert!(cached.is_none());
}

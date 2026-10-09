use std::sync::Arc;

use gitvane_core::provider_accounts::Session;
use gitvane_core::provider_adapter::ProviderTransportFactory;
use gitvane_core::pull_request_sync::classify_error_to_sync_failure;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::contract::time::SystemClock;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

const CONNECTION_ID: &str = "gitlab|https://gitlab.com:443/api/v4|4242";
const TOKEN: &str = "gitlab-token-scope-map-secret";
const USER_PATH: &str = "/api/v4/user";
const TOKEN_SELF_PATH: &str = "/api/v4/personal_access_tokens/self";
const PROJECT_PATH: &str = "/api/v4/projects/team%2Frepo";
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
                    "id": 42,
                    "path_with_namespace": "team/repo",
                    "default_branch": "main",
                    "web_url": "https://gitlab.com/team/repo",
                    "permissions": {
                        "project_access": {"access_level": MAINTAINER_ACCESS_LEVEL}
                    }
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

#[test]
fn gitlab_account_mismatch_keeps_its_message_in_sync_failure() {
    let error = Error::ProviderAccountMismatch { provider: "gitlab".to_owned() };

    let failure = classify_error_to_sync_failure(&error);
    let cause = failure.provider_cause().unwrap();

    assert_eq!(cause.code(), "provider_account_mismatch");
    assert!(cause.message().contains("different account than the linked connection"));
}

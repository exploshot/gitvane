use std::sync::Arc;

use gitvane_core::provider_accounts::{Session, session_dependencies};
use gitvane_core::provider_adapter::{ProviderTransportFactory, scope_identity};
use gitvane_core::provider_commands::profile_scope;
use gitvane_core::pull_request_sync::classify_error_to_sync_failure;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use providers::oauth::secret::OsOAuthCredentialStore;
use providers::transport::{HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::{Request, StatusCode, header::HeaderMap};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestCacheRegistration, RecordId,
};

const CONNECTION_ID: &str = "gitlab|https://gitlab.com:443/api/v4|4242";
const TOKEN: &str = "gitlab-token-scope-map-secret";
const USER_PATH: &str = "/api/v4/user";
const TOKEN_SELF_PATH: &str = "/api/v4/personal_access_tokens/self";
const PROJECT_PATH: &str = "/api/v4/projects/team%2Frepo";
const OLD_PROJECT_PATH: &str = "/api/v4/projects/team%2Fold-repo";
const PROJECT_BY_ID_PATH: &str = "/api/v4/projects/42";
const OLD_PATH: &str = "team/old-repo";
const NEW_PATH: &str = "team/new-repo";
const REMOTE_ID: &str = "42";
const CREDENTIAL_REFERENCE: &str = "keychain:gitlab-token-scope-map";
const PROJECT_ID: u64 = 42;
const REASSIGNED_PROJECT_ID: u64 = 43;
const REASSIGNED_REMOTE_ID: &str = "43";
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
    reassigned_path: bool,
    cached_project_status: StatusCode,
}

impl HttpTransport for ScopedGitlab {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            let (status, body) = match path {
                USER_PATH => {
                    (StatusCode::OK, serde_json::json!({"id": 4242, "username": "reviewer"}))
                }
                TOKEN_SELF_PATH => (
                    StatusCode::OK,
                    serde_json::json!({"id": 1, "active": true, "scopes": self.token_scopes}),
                ),
                PROJECT_PATH => (
                    StatusCode::OK,
                    serde_json::json!({
                        "id": PROJECT_ID,
                        "path_with_namespace": "team/repo",
                        "default_branch": "main",
                        "web_url": "https://gitlab.com/team/repo",
                        "permissions": {
                            "project_access": {"access_level": MAINTAINER_ACCESS_LEVEL}
                        }
                    }),
                ),
                OLD_PROJECT_PATH if self.reassigned_path => (
                    StatusCode::OK,
                    serde_json::json!({
                        "id": REASSIGNED_PROJECT_ID,
                        "path_with_namespace": OLD_PATH,
                        "default_branch": "main",
                        "web_url": "https://gitlab.com/team/old-repo"
                    }),
                ),
                OLD_PROJECT_PATH => {
                    (StatusCode::NOT_FOUND, serde_json::json!({"message": "404 Project Not Found"}))
                }
                PROJECT_BY_ID_PATH if self.cached_project_status != StatusCode::OK => (
                    self.cached_project_status,
                    serde_json::json!({"message": "Project unavailable"}),
                ),
                PROJECT_BY_ID_PATH => (
                    StatusCode::OK,
                    serde_json::json!({
                        "id": PROJECT_ID,
                        "path_with_namespace": NEW_PATH,
                        "default_branch": "main",
                        "web_url": "https://gitlab.com/team/new-repo"
                    }),
                ),
                other => panic!("unexpected GitLab API path: {other}"),
            };
            Ok(HttpResponse {
                status,
                headers: HeaderMap::new(),
                body: body.to_string().into_bytes(),
            })
        })
    }
}

struct ScopedGitlabFactory {
    token_scopes: &'static [&'static str],
    reassigned_path: bool,
    cached_project_status: StatusCode,
}

impl ProviderTransportFactory for ScopedGitlabFactory {
    fn for_profile(&self, _: &ProviderProfile) -> Result<Arc<dyn HttpTransport>> {
        Ok(Arc::new(ScopedGitlab {
            token_scopes: self.token_scopes,
            reassigned_path: self.reassigned_path,
            cached_project_status: self.cached_project_status,
        }))
    }
}

async fn mapped_can_write(token_scopes: &'static [&'static str]) -> bool {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    store::put_provider_profile(&database, &profile()).unwrap();
    let session = Session::open_with_dependencies(
        Arc::clone(&database),
        CONNECTION_ID,
        None,
        &StoredToken,
        &session_dependencies(Arc::clone(&database), Arc::new(OsOAuthCredentialStore)).unwrap(),
        &ScopedGitlabFactory {
            token_scopes,
            reassigned_path: false,
            cached_project_status: StatusCode::OK,
        },
        SpendCaller::Cli,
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
        &session_dependencies(Arc::clone(&database), Arc::new(OsOAuthCredentialStore)).unwrap(),
        &ScopedGitlabFactory {
            token_scopes: &["api"],
            reassigned_path: false,
            cached_project_status: StatusCode::OK,
        },
        SpendCaller::Cli,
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

#[tokio::test]
async fn repo_less_mapping_uses_a_reassigned_path_instead_of_the_cached_project_id() {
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
    let cached = ProviderRepositoryRecord {
        id: RecordId::generate().unwrap(),
        provider_account_id: account.id,
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: OLD_PATH.to_owned(),
        full_path: OLD_PATH.to_owned(),
    };
    database.upsert_provider_repository(cached.clone()).await.unwrap();

    let session = Session::open_with_dependencies(
        Arc::clone(&database),
        CONNECTION_ID,
        None,
        &StoredToken,
        &session_dependencies(Arc::clone(&database), Arc::new(OsOAuthCredentialStore)).unwrap(),
        &ScopedGitlabFactory {
            token_scopes: &["api"],
            reassigned_path: true,
            cached_project_status: StatusCode::OK,
        },
        SpendCaller::Cli,
    )
    .await
    .unwrap();
    let mapped = session.map_linked_with_remote_id(OLD_PATH, Some(REMOTE_ID)).await.unwrap();
    assert_eq!(mapped.repository.remote_id, REASSIGNED_REMOTE_ID);
    assert_eq!(mapped.repository.full_path, OLD_PATH);
    assert_eq!(mapped.stale_remote_url, None);
    let previous = database
        .find_provider_repository_by_remote_id(
            cached.provider_account_id.clone(),
            REMOTE_ID.to_owned(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(previous.id, cached.id);
    assert_eq!(previous.full_path, NEW_PATH);
    let current = database
        .find_provider_repository_by_full_path(cached.provider_account_id, OLD_PATH.to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.remote_repository_id, REASSIGNED_REMOTE_ID);
    assert_ne!(current.id, previous.id);
}

async fn mapping_with_unavailable_cached_project(status: StatusCode) {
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
    let cached = ProviderRepositoryRecord {
        id: RecordId::generate().unwrap(),
        provider_account_id: account.id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: OLD_PATH.to_owned(),
        full_path: OLD_PATH.to_owned(),
    };
    database.upsert_provider_repository(cached.clone()).await.unwrap();

    let session = Session::open_with_dependencies(
        Arc::clone(&database),
        CONNECTION_ID,
        None,
        &StoredToken,
        &session_dependencies(Arc::clone(&database), Arc::new(OsOAuthCredentialStore)).unwrap(),
        &ScopedGitlabFactory {
            token_scopes: &["api"],
            reassigned_path: true,
            cached_project_status: status,
        },
        SpendCaller::Cli,
    )
    .await
    .unwrap();
    let mapped = session.map_linked_with_remote_id(OLD_PATH, Some(REMOTE_ID)).await.unwrap();

    assert_eq!(mapped.repository.remote_id, REASSIGNED_REMOTE_ID);
    assert_eq!(mapped.repository.full_path, OLD_PATH);
    assert_eq!(mapped.stale_remote_url, None);
    let retained =
        database.find_provider_repository_history(cached.id.clone()).await.unwrap().unwrap();
    assert!(retained.superseded);
    assert_eq!(retained.repository.id, cached.id);
    assert_eq!(retained.repository.full_path, OLD_PATH);
    let current = database
        .find_provider_repository_by_full_path(account.id.clone(), OLD_PATH.to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.remote_repository_id, REASSIGNED_REMOTE_ID);
    let registered = database
        .register_pull_request_cache(PullRequestCacheRegistration {
            provider_kind: account.provider_kind,
            deployment: account.deployment,
            host: account.host,
            origin: account.origin,
            remote_account_id: account.remote_account_id,
            credential_reference: account.credential_reference,
            login: account.login,
            remote_repository_id: REASSIGNED_REMOTE_ID.to_owned(),
            display_name: OLD_PATH.to_owned(),
            full_path: OLD_PATH.to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(registered.repository.id, current.id);
}

#[tokio::test]
async fn repo_less_mapping_uses_a_reassigned_path_when_the_cached_project_is_gone() {
    mapping_with_unavailable_cached_project(StatusCode::NOT_FOUND).await;
}

#[tokio::test]
async fn repo_less_mapping_uses_a_reassigned_path_when_cached_project_access_is_revoked() {
    mapping_with_unavailable_cached_project(StatusCode::FORBIDDEN).await;
}

#[test]
fn gitlab_account_mismatch_keeps_its_message_in_sync_failure() {
    let error = Error::ProviderAccountMismatch { provider: "gitlab".to_owned() };

    let failure = classify_error_to_sync_failure(&error);
    let cause = failure.provider_cause().unwrap();

    assert_eq!(cause.code(), "provider_account_mismatch");
    assert!(cause.message().contains("different account than the linked connection"));
}

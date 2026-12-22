use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::RepositorySummary;
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryLocator,
};
use providers::gitlab::GitlabAdapter;
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::Error;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const TOKEN: &str = "fixture-token-never-live";
const API_ORIGIN: &str = "https://gitlab.test/api/v4";
const WEB_ORIGIN: &str = "https://gitlab.test";
const MOVED_LOCATION: &str = "https://gitlab.test/api/v4/projects/42";
const OWN_ACCOUNT: &str = "7";
const OTHER_ACCOUNT_ID: u64 = 8;

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn request_paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url().path().to_owned())
            .collect()
    }

    fn assert_exhausted(&self) {
        assert!(self.replies.lock().unwrap().is_empty());
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn json_reply(status: StatusCode, value: Value) -> TransportResult {
    Ok(HttpResponse {
        status,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn ok(value: Value) -> TransportResult {
    json_reply(StatusCode::OK, value)
}

fn status_only(status: StatusCode) -> TransportResult {
    json_reply(status, json!({}))
}

fn moved(status: StatusCode) -> TransportResult {
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("location"), HeaderValue::from_static(MOVED_LOCATION));
    Ok(HttpResponse { status, headers, body: Vec::new() })
}

fn scope_for(api: &str, web: &str) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::SelfHosted,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    );
    AccountScope::new(instance, AccountId::new(OWN_ACCOUNT).unwrap())
}

fn scope() -> AccountScope {
    scope_for(API_ORIGIN, WEB_ORIGIN)
}

fn client(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}

fn adapter(transport: Arc<ScriptedTransport>) -> GitlabAdapter {
    GitlabAdapter::new(client(&scope(), transport)).unwrap()
}

fn locator() -> RepositoryLocator {
    RepositoryLocator::parse("group/project").unwrap()
}

fn project(access_level: u64) -> Value {
    json!({
        "id": 42,
        "path_with_namespace": "group/project",
        "default_branch": "main",
        "web_url": "https://gitlab.test/group/project",
        "permissions": {"project_access": {"access_level": access_level}}
    })
}

fn token_self(scopes: &[&str]) -> Value {
    json!({"id": 1, "active": true, "scopes": scopes})
}

fn writable(summary: &RepositorySummary) -> [bool; 3] {
    [summary.permissions.write, summary.permissions.review, summary.permissions.administer]
}

#[tokio::test]
async fn a_read_api_token_cannot_write_even_with_a_maintainer_role() {
    let transport = ScriptedTransport::new(vec![ok(project(40)), ok(token_self(&["read_api"]))]);
    let adapter = adapter(transport.clone());

    let summary = adapter.repository_within_token_scope(&locator()).await.unwrap();

    assert!(summary.permissions.read);
    assert_eq!(writable(&summary), [false, false, false]);
    assert_eq!(
        transport.request_paths(),
        ["/api/v4/projects/group%2Fproject", "/api/v4/personal_access_tokens/self"]
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_lookup_by_project_id_is_clamped_to_the_token_scope() {
    let transport = ScriptedTransport::new(vec![ok(project(40)), ok(token_self(&["read_api"]))]);
    let adapter = adapter(transport.clone());

    let summary = adapter
        .repository_by_remote_id_within_token_scope(&RemoteRepositoryId::from_number(42))
        .await
        .unwrap();

    assert!(summary.permissions.read);
    assert_eq!(writable(&summary), [false, false, false]);
    assert_eq!(
        transport.request_paths(),
        ["/api/v4/projects/42", "/api/v4/personal_access_tokens/self"]
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_rejected_or_forbidden_introspection_request_propagates_and_is_not_cached() {
    let rejections = [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN];
    let transport = ScriptedTransport::new(
        rejections
            .iter()
            .map(|status| status_only(*status))
            .chain([ok(token_self(&["api"]))])
            .collect(),
    );
    let adapter = adapter(transport.clone());
    let mut propagated = Vec::new();

    for _ in rejections {
        let error = adapter.token_write_access().await.unwrap_err();
        let Error::ProviderResponse { status_code, .. } = error else {
            panic!("expected a provider response error, got {error:?}");
        };
        propagated.push(status_code);
    }

    let expected: Vec<u16> = rejections.iter().map(|status| status.as_u16()).collect();
    assert_eq!(propagated, expected);
    assert!(!expected.is_empty());
    assert_eq!(adapter.token_write_access().await.unwrap(), TokenWriteAccess::Granted);
    assert_eq!(transport.request_paths().len(), expected.len() + 1);
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_moved_project_is_reported_and_the_redirect_is_not_followed() {
    for status in [StatusCode::MOVED_PERMANENTLY, StatusCode::PERMANENT_REDIRECT] {
        let transport = ScriptedTransport::new(vec![moved(status)]);

        let error = adapter(transport.clone()).repository(&locator()).await.unwrap_err();

        let Error::ProviderResponse { status_code, detail, .. } = &error else {
            panic!("expected a provider response error, got {error:?}");
        };
        assert_eq!(*status_code, status.as_u16());
        assert!(detail.contains("project has moved"), "{detail}");
        assert!(detail.contains("not followed"), "{detail}");
        assert_eq!(transport.request_paths().len(), 1);
        transport.assert_exhausted();
    }
}

#[tokio::test]
async fn an_account_mismatch_names_the_linked_connection() {
    let transport =
        ScriptedTransport::new(vec![ok(json!({"id": OTHER_ACCOUNT_ID, "username": "someone"}))]);

    let error = adapter(transport).verify_account().await.unwrap_err();

    assert!(matches!(error, Error::ProviderAccountMismatch { .. }), "{error:?}");
    assert!(error.to_string().contains("different account"));
    assert_eq!(error.class(), shared_errors::ErrorClass::Credential);

    let github = providers::token_scope::account_mismatch(ProviderKind::GitHub);
    assert!(matches!(github, Error::ProviderAccountMismatch { .. }));
    assert_eq!(github.class(), shared_errors::ErrorClass::Credential);
}

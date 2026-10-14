use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::CapabilityOutcome,
    identity::*,
};
use providers::github::GithubAdapter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::Error;

const SECRET: &str = "fixture-token-never-live";
const TRUSTED_REDIRECT_LOCATION: &str =
    "https://productionresultssa.blob.core.windows.net/logs/42.txt?sig=abc";
const UNTRUSTED_REDIRECT_LOCATION: &str = "https://evil.example.test/steal";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }
    fn assert_exhausted(&self, expected_requests: usize) {
        let requests = self.requests.lock().unwrap();
        assert_eq!(requests.len(), expected_requests);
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

fn response(value: Value) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn redirect_response(location: &str) -> TransportResult {
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("location"), HeaderValue::from_str(location).unwrap());
    Ok(HttpResponse {
        status: StatusCode::FOUND,
        headers,
        body: serde_json::to_vec(&json!({"redirect_stub": true})).unwrap(),
    })
}

fn text_response(status: StatusCode, body: &str) -> TransportResult {
    Ok(HttpResponse { status, headers: HeaderMap::new(), body: body.as_bytes().to_vec() })
}

fn github_instance() -> ProviderInstance {
    ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    )
}

fn github_scope() -> AccountScope {
    AccountScope::new(github_instance(), AccountId::new("1").unwrap())
}

fn github_client(transport: Arc<ScriptedTransport>) -> ApiClient {
    let scope = github_scope();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(SECRET).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport).unwrap()
}

fn github_identity() -> RepositoryIdentity {
    RepositoryIdentity::new(
        github_scope(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

fn github_repository() -> Value {
    json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":false,"admin":false},
        "html_url":"https://github.com/group/project"})
}

#[tokio::test]
async fn non_json_reads_identify_provider_operation_and_endpoint_without_body() {
    let transport = ScriptedTransport::new(vec![
        text_response(StatusCode::OK, "<html>not an API response</html>"),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let client = github_client(transport.clone());
    for status in [StatusCode::OK, StatusCode::NO_CONTENT] {
        let error = client.get(&["repos", "group", "project", "pulls"]).await.unwrap_err();
        let Error::Validation { reason } = error else {
            panic!("expected a contextual validation error: {error:?}");
        };
        assert!(reason.contains("github GET /repos/{value}/{value}/pulls"));
        assert!(reason.contains("provider response is not valid JSON"));
        assert!(reason.contains(&format!("status={status}")));
        assert!(!reason.contains("<html>"));
    }
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn same_host_allowlisted_redirect_is_followed_and_its_body_returned() {
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        redirect_response(TRUSTED_REDIRECT_LOCATION),
        text_response(StatusCode::OK, "line one\nline two\n"),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter.job_log(&github_identity(), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.lines[0].text, "line one");
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[2].url().as_str(), TRUSTED_REDIRECT_LOCATION);
}

#[tokio::test]
async fn cross_host_redirect_is_refused_with_a_typed_error() {
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        redirect_response(UNTRUSTED_REDIRECT_LOCATION),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter.job_log(&github_identity(), "77", None).await;
    match outcome {
        Err(Error::Validation { reason }) => {
            assert!(reason.contains("trusted allowlist"), "unexpected reason: {reason}");
        }
        other => panic!("an untrusted redirect host must be refused, got {other:?}"),
    }
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_refused_redirect_never_surfaces_the_redirect_response_body() {
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        redirect_response(UNTRUSTED_REDIRECT_LOCATION),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter.job_log(&github_identity(), "77", None).await;
    let error = outcome.expect_err("a cross-host redirect must be refused");
    let rendered_display = format!("{error}");
    let rendered_debug = format!("{error:?}");
    assert!(
        !rendered_display.contains("redirect_stub"),
        "redirect body sentinel leaked via Display: {rendered_display}"
    );
    assert!(
        !rendered_debug.contains("redirect_stub"),
        "redirect body sentinel leaked via Debug: {rendered_debug}"
    );
}

#[tokio::test]
async fn non_text_redirect_location_returns_a_typed_conversion_error() {
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("location"), HeaderValue::from_bytes(b"\xff").unwrap());
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        Ok(HttpResponse { status: StatusCode::FOUND, headers, body: Vec::new() }),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter.job_log(&github_identity(), "77", None).await;
    match outcome {
        Err(Error::Validation { reason }) => {
            assert_eq!(reason, "provider job log redirect location is not valid text");
        }
        other => panic!("a non-text redirect location must be refused, got {other:?}"),
    }
    transport.assert_exhausted(2);
}

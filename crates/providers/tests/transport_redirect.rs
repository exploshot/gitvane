use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::CapabilityOutcome,
    identity::*,
};
use providers::github::{self, GithubAdapter};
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

const SECRET: &str = "fixture-token-never-live";
const TRUSTED_REDIRECT_LOCATION: &str =
    "https://productionresultssa.blob.core.windows.net/logs/42.txt?sig=abc";
const UNTRUSTED_REDIRECT_LOCATION: &str = "https://evil.example.test/steal";
const ACTIONS_HEAD: &str = "2a20ba5eda32d793be4a29ea1ca6744865969d92";
const ACTIONS_RUN_ID: &str = "24632375728";
const ACTIONS_CHECK_RUN: &str = include_str!("fixtures/github/actions-check-run.json");
const ACTIONS_JOB_LOG: &str = include_str!("fixtures/github/actions-job-log.txt");
const ACTIONS_RUN_FORBIDDEN: &str = include_str!("fixtures/github/actions-run-forbidden.json");
const ACTIONS_RUN_ERROR: &str = include_str!("fixtures/github/actions-run-error.json");
const ACTIONS_RUN_MISSING: &str = include_str!("fixtures/github/actions-run-missing.json");
const EXPECTED_SERVER_ERROR_ATTEMPTS: usize = 4;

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
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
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
async fn actions_check_uses_its_job_id_for_the_redirected_log() {
    let check: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    let parsed = github::parse_check(&check, ACTIONS_HEAD).unwrap();
    assert_eq!(parsed.id, "72021876181");
    assert_eq!(parsed.job_id.as_deref(), Some("72021876181"));
    assert_eq!(parsed.workflow.as_deref(), Some("Repo Guard"));
    assert_eq!(
        parsed.completed_at.as_ref().map(|time| time.as_str()),
        Some("2026-04-19T15:19:35Z")
    );
    let mut distinct_check = check.clone();
    distinct_check["id"] = json!(88);
    let distinct = github::parse_check(&distinct_check, ACTIONS_HEAD).unwrap();
    assert_eq!(distinct.id, "88");
    assert_eq!(distinct.job_id.as_deref(), parsed.job_id.as_deref());
    let identity = RepositoryIdentity::new(
        github_scope(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("netkeep80/PersistMemoryManager").unwrap(),
    );
    let mut repository = github_repository();
    repository["full_name"] = json!("netkeep80/PersistMemoryManager");
    repository["html_url"] = json!("https://github.com/netkeep80/PersistMemoryManager");
    let transport = ScriptedTransport::new(vec![
        response(repository),
        redirect_response(TRUSTED_REDIRECT_LOCATION),
        text_response(StatusCode::OK, ACTIONS_JOB_LOG),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome =
        adapter.job_log(&identity, distinct.job_id.as_deref().unwrap(), None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("the Actions fixture must provide a job log");
    };
    assert!(!log.lines.is_empty());
    assert_eq!(log.lines.len(), ACTIONS_JOB_LOG.lines().count());
    assert!(log.lines[1].text.contains("Complete"));
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert!(requests[1].url().path().ends_with("/actions/jobs/72021876181/logs"));
    assert!(requests[2].headers().get(reqwest::header::AUTHORIZATION).is_none());
}

#[tokio::test]
async fn actions_check_runs_resolve_workflow_name_without_job_metadata() {
    let mut check: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    check.as_object_mut().unwrap().remove("workflow_name");
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(json!({"total_count":1,"check_runs":[check]})),
        response(json!({"name":"Repo Guard"})),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter
        .check_runs(
            &github_identity(),
            ACTIONS_HEAD,
            providers::transport::pagination::PageCursor::First,
        )
        .await
        .unwrap();
    assert!(outcome.errors.is_empty());
    let page = outcome.page;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].workflow.as_deref(), Some("Repo Guard"));
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(requests[2].url().path().ends_with("/actions/runs/24632375728"));
}

#[tokio::test]
async fn actions_run_permission_denial_keeps_every_check_in_its_app_group() {
    let mut check: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    check.as_object_mut().unwrap().remove("workflow_name");
    check["check_suite"] = json!({"app":{"name":"GitHub Actions"}});
    let mut other = check.clone();
    other["id"] = json!(72021876182_u64);
    other["name"] = json!("repo-guard second check");
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(json!({"total_count":2,"check_runs":[check,other]})),
        text_response(StatusCode::FORBIDDEN, ACTIONS_RUN_FORBIDDEN),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter
        .check_runs(
            &github_identity(),
            ACTIONS_HEAD,
            providers::transport::pagination::PageCursor::First,
        )
        .await
        .unwrap();
    assert_eq!(outcome.page.items.len(), 2);
    assert_eq!(
        outcome
            .page
            .items
            .iter()
            .filter(|check| check.workflow.as_deref() == Some("GitHub Actions"))
            .count(),
        2
    );
    assert!(outcome.errors.is_empty());
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn actions_run_not_found_keeps_the_check_and_app_fallback() {
    let mut check: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    check.as_object_mut().unwrap().remove("workflow_name");
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(json!({"total_count":1,"check_runs":[check]})),
        text_response(StatusCode::NOT_FOUND, ACTIONS_RUN_MISSING),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter
        .check_runs(
            &github_identity(),
            ACTIONS_HEAD,
            providers::transport::pagination::PageCursor::First,
        )
        .await
        .unwrap();
    assert_eq!(outcome.page.items.len(), 1);
    assert_eq!(outcome.page.items[0].workflow.as_deref(), Some("github-actions"));
    assert!(outcome.errors.is_empty());
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn actions_run_server_error_keeps_checks_and_reports_typed_error() {
    let mut check: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    check.as_object_mut().unwrap().remove("workflow_name");
    let mut replies = vec![
        response(github_repository()),
        response(json!({"total_count":1,"check_runs":[check]})),
    ];
    replies.extend(
        (0..EXPECTED_SERVER_ERROR_ATTEMPTS)
            .map(|_| text_response(StatusCode::INTERNAL_SERVER_ERROR, ACTIONS_RUN_ERROR)),
    );
    let transport = ScriptedTransport::new(replies);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();
    let outcome = adapter
        .check_runs(
            &github_identity(),
            ACTIONS_HEAD,
            providers::transport::pagination::PageCursor::First,
        )
        .await
        .unwrap();
    assert_eq!(outcome.page.items.len(), 1);
    assert_eq!(outcome.page.items[0].workflow.as_deref(), Some("github-actions"));
    assert_eq!(outcome.errors.len(), 1);
    assert_eq!(outcome.errors[0].0, ACTIONS_RUN_ID);
    // see NGG-215
    assert!(matches!(&outcome.errors[0].1, Error::Provider { provider, detail }
        if provider == "github" && detail.contains("retry attempt ceiling")));
    transport.assert_exhausted(2 + EXPECTED_SERVER_ERROR_ATTEMPTS);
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

#[tokio::test]
async fn a_failed_run_lookup_does_not_stop_other_runs_from_being_cached() {
    let mut broken: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    broken["id"] = json!(72021876182_u64);
    broken["details_url"] = json!("https://github.com/o/r/actions/runs/7/job/72021876182");
    let healthy: Value = serde_json::from_str(ACTIONS_CHECK_RUN).unwrap();
    let checks = json!({"total_count":2,"check_runs":[broken,healthy]});
    let transport = ScriptedTransport::new(vec![
        response(github_repository()),
        response(checks.clone()),
        response(json!({})),
        response(json!({"name":"Repo Guard"})),
        response(checks),
        response(json!({})),
    ]);
    let adapter = GithubAdapter::new(github_client(transport.clone())).unwrap();

    for _ in 0..2 {
        let outcome = adapter
            .check_runs(
                &github_identity(),
                ACTIONS_HEAD,
                providers::transport::pagination::PageCursor::First,
            )
            .await
            .unwrap();
        assert_eq!(outcome.errors.len(), 1);
        assert_eq!(outcome.page.items.len(), 2);
    }

    transport.assert_exhausted(6);
}

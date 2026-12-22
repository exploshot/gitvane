use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::PullRequestInboxCursor,
};
use providers::github::GithubAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    origin::InstanceOrigin,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::{
    PrInboxBucket, PrInboxStateScope, PrTeamMembershipUnavailableReason, ViewerTeam, ViewerTeams,
    ViewerTeamsOutcome,
};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const RATE_LIMIT_RESET: &str = "x-ratelimit-reset";
const RATE_LIMIT_REMAINING: &str = "x-ratelimit-remaining";
const RESET_HORIZON_SECONDS: i64 = 3_600;
struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    paths: Mutex<Vec<String>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), paths: Mutex::new(Vec::new()) })
    }

    fn paths(&self) -> Vec<String> {
        self.paths.lock().unwrap().clone()
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.paths.lock().unwrap().push(request.url().path().to_owned());
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn client(
    kind: ProviderKind,
    api: &str,
    web: &str,
    transport: Arc<ScriptedTransport>,
) -> ApiClient {
    let api_origin = InstanceOrigin::parse(api).unwrap();
    let web_origin = InstanceOrigin::parse(web).unwrap();
    let instance = ProviderInstance::new(kind, Deployment::Cloud, api_origin, web_origin);
    let scope = AccountScope::new(instance, AccountId::new("12345").unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}

fn github(transport: Arc<ScriptedTransport>) -> GithubAdapter {
    GithubAdapter::new(client(
        ProviderKind::GitHub,
        "https://api.github.com",
        "https://github.com",
        transport,
    ))
    .unwrap()
}

fn reply(status: StatusCode, body: Value, link: Option<&str>) -> TransportResult {
    let mut headers = HeaderMap::new();
    if let Some(link) = link {
        headers.insert(HeaderName::from_static("link"), HeaderValue::from_str(link).unwrap());
    }
    Ok(HttpResponse { status, headers, body: serde_json::to_vec(&body).unwrap() })
}

fn team(organization: &str, slug: &str) -> Value {
    json!({ "slug": slug, "organization": { "login": organization } })
}

fn next_link(page: usize) -> String {
    format!("<https://api.github.com/user/teams?per_page=100&page={page}>; rel=\"next\"")
}

#[tokio::test]
async fn github_viewer_teams_walk_every_page_and_fold_identifiers() {
    let transport = ScriptedTransport::new(vec![
        reply(
            StatusCode::OK,
            json!([team("Octo-Org", "Core"), team("octo-org", "docs")]),
            Some(&next_link(2)),
        ),
        reply(StatusCode::OK, json!([team("other", "core")]), None),
    ]);
    let outcome = github(transport.clone()).viewer_teams().await.unwrap();

    let expected = ViewerTeams::new([
        ViewerTeam::new("octo-org", "core").unwrap(),
        ViewerTeam::new("octo-org", "docs").unwrap(),
        ViewerTeam::new("other", "core").unwrap(),
    ])
    .unwrap();
    assert_eq!(expected.len(), 3);
    assert_eq!(outcome, ViewerTeamsOutcome::Available(expected));
    let paths = transport.paths();
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|path| path == "/user/teams"));
}

#[tokio::test]
async fn github_viewer_teams_degrade_to_a_typed_reason_on_403_and_404() {
    let cases = [
        (StatusCode::FORBIDDEN, PrTeamMembershipUnavailableReason::CredentialNotAuthorized),
        (StatusCode::NOT_FOUND, PrTeamMembershipUnavailableReason::EndpointUnavailable),
    ];
    let mut requests = 0;
    for (status, reason) in cases {
        let transport = ScriptedTransport::new(vec![reply(
            status,
            json!({ "message": "Resource not accessible by integration" }),
            None,
        )]);
        let outcome = github(transport.clone()).viewer_teams().await.unwrap();
        assert_eq!(outcome, ViewerTeamsOutcome::Unavailable(reason));
        requests += transport.paths().len();
    }
    assert_eq!(requests, cases.len());
}

fn limited(status: StatusCode, body: Value, limits: &[(&'static str, String)]) -> TransportResult {
    let mut headers = HeaderMap::new();
    for (name, value) in limits {
        headers.insert(HeaderName::from_static(name), HeaderValue::from_str(value).unwrap());
    }
    Ok(HttpResponse { status, headers, body: serde_json::to_vec(&body).unwrap() })
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().try_into().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_rate_limited_403_is_an_error_and_is_not_asked_again_during_the_wait() {
    let reset = unix_now() + 120;
    let secondary = "You have exceeded a secondary rate limit. Please wait a few minutes.";
    let cases = [(json!({}), "0", Some(reset)), (json!({ "message": secondary }), "4000", None)];
    let mut requests = 0;
    for (body, remaining, expected_reset) in cases.clone() {
        let transport = ScriptedTransport::new(vec![limited(
            StatusCode::FORBIDDEN,
            body,
            &[(RATE_LIMIT_REMAINING, remaining.to_owned()), (RATE_LIMIT_RESET, reset.to_string())],
        )]);
        let adapter = github(transport.clone());
        for _ in 0..2 {
            let error = adapter.viewer_teams().await.expect_err("rate limit reported as an answer");
            let Error::RateLimited { reset_at, .. } = error else {
                panic!("rate limit reported as {error:?}");
            };
            assert!(expected_reset.is_none() || reset_at == expected_reset, "{reset_at:?}");
        }
        requests += transport.paths().len();
    }
    assert_eq!(requests, cases.len());
}

#[tokio::test(start_paused = true)]
async fn a_graphql_limit_takes_its_reset_from_the_body_then_the_header_within_the_horizon() {
    let start = unix_now();
    let header_reset = start + 1_200;
    let errors = json!([{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }]);
    let far_reset = json!({ "rateLimit": { "resetAt": "2099-01-01T00:00:00Z" } });
    let cases = [
        (json!({ "errors": errors, "data": far_reset }), start + RESET_HORIZON_SECONDS),
        (json!({ "errors": errors }), header_reset),
    ];
    let mut requests = 0;
    for (body, expected) in cases.clone() {
        let transport = ScriptedTransport::new(vec![limited(
            StatusCode::OK,
            body,
            &[(RATE_LIMIT_RESET, header_reset.to_string())],
        )]);
        let error = authored_inbox_error(transport.clone()).await;
        let elapsed = unix_now() - start;
        let Error::RateLimited { reset_at: Some(reset), .. } = error else {
            panic!("rate limit reported as {error:?}");
        };
        assert!((expected..=expected + elapsed).contains(&reset), "{reset} is not {expected}");
        requests += transport.paths().len();
    }
    assert_eq!(requests, cases.len());
}

#[tokio::test(start_paused = true)]
async fn a_malformed_retry_after_does_not_turn_a_missing_answer_into_a_rate_limit() {
    let transport = ScriptedTransport::new(vec![limited(
        StatusCode::NOT_FOUND,
        json!({ "message": "Not Found" }),
        &[("retry-after", "not-a-retry-after".to_owned())],
    )]);
    let error = authored_inbox_error(transport.clone()).await;
    assert!(matches!(error, Error::ProviderResponse { .. }), "{error:?}");
    assert_eq!(transport.paths().len(), 1);
}

async fn authored_inbox_error(transport: Arc<ScriptedTransport>) -> Error {
    let adapter = github(transport);
    let bucket = PrInboxBucket::Authored;
    let cursor = PullRequestInboxCursor::first(adapter.scope(), bucket, PrInboxStateScope::Open);
    adapter.list_pull_request_inbox_page(bucket, cursor).await.expect_err("refused inbox page")
}

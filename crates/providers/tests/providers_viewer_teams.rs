use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::Capability,
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    time::{Clock, SleepFuture, Sleeper},
};
use providers::github::{GithubAdapter, MAX_VIEWER_TEAM_PAGES};
use providers::gitlab::GitlabAdapter;
use providers::transport::backoff::MAX_RETRY_ATTEMPTS;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    jitter::Jitter, origin::InstanceOrigin, rate_limit::RateLimitLedger,
};
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::{
    PrTeamMembershipUnavailableReason, ViewerTeam, ViewerTeams, ViewerTeamsOutcome,
};

const NOW_SECONDS: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const SECONDARY_LIMIT_BODY: &str =
    "{\"message\":\"You have exceeded a secondary rate limit. Please wait a few minutes.\"}";
const EXHAUSTED_RESET: &str = "1700003600";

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

struct TestClock;
impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(NOW_SECONDS)
    }
}

struct TestSleeper(AtomicI64);
impl Sleeper for TestSleeper {
    fn sleep(&self, _duration: Duration) -> SleepFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
}

struct TestJitter;
impl Jitter for TestJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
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
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
            Arc::new(RateLimitLedger::new().unwrap()),
            Arc::new(TestClock),
            Arc::new(TestSleeper(AtomicI64::new(0))),
            Arc::new(TestJitter),
        )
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

fn raw_reply(status: StatusCode, body: &str, pairs: &[(&'static str, &str)]) -> TransportResult {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(HeaderName::from_static(name), HeaderValue::from_str(value).unwrap());
    }
    Ok(HttpResponse { status, headers, body: body.as_bytes().to_vec() })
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

fn limited_replies(pairs: &[(&'static str, &str)], body: &str) -> Vec<TransportResult> {
    (0..=MAX_RETRY_ATTEMPTS).map(|_| raw_reply(StatusCode::FORBIDDEN, body, pairs)).collect()
}

#[tokio::test]
async fn a_rate_limited_403_is_an_error_not_an_unauthorized_credential() {
    let cases: [Vec<TransportResult>; 2] = [
        limited_replies(
            &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", EXHAUSTED_RESET)],
            "{}",
        ),
        limited_replies(&[("x-ratelimit-remaining", "4000")], SECONDARY_LIMIT_BODY),
    ];
    let total = cases.len();
    let mut rate_limited = 0;
    for replies in cases {
        let transport = ScriptedTransport::new(replies);
        let result = github(transport.clone()).viewer_teams().await;
        assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}");
        assert!(!transport.paths().is_empty());
        rate_limited += 1;
    }
    assert_eq!(rate_limited, total);
}

#[tokio::test]
async fn github_viewer_teams_refuse_a_malformed_or_hostile_item_as_a_typed_reason() {
    let hostile = [
        json!([{ "slug": "core" }]),
        json!([{ "organization": { "login": "octo-org" } }]),
        json!([team("octo-org", "../core")]),
        json!([team("octo org", "core")]),
        json!([team("", "core")]),
    ];
    let mut refused = 0;
    let total = hostile.len();
    for body in hostile {
        let transport = ScriptedTransport::new(vec![reply(StatusCode::OK, body, None)]);
        let outcome = github(transport).viewer_teams().await.unwrap();
        assert_eq!(
            outcome,
            ViewerTeamsOutcome::Unavailable(PrTeamMembershipUnavailableReason::InvalidTeamResponse)
        );
        refused += 1;
    }
    assert_eq!(refused, total);
}

fn bounded_pages(last_has_next: bool) -> Vec<TransportResult> {
    (0..MAX_VIEWER_TEAM_PAGES)
        .map(|index| {
            let link =
                (last_has_next || index + 1 < MAX_VIEWER_TEAM_PAGES).then(|| next_link(index + 2));
            reply(
                StatusCode::OK,
                json!([team("octo-org", &format!("team-{index}"))]),
                link.as_deref(),
            )
        })
        .collect()
}

#[tokio::test]
async fn the_last_permitted_page_without_a_next_link_succeeds() {
    let transport = ScriptedTransport::new(bounded_pages(false));
    let outcome = github(transport.clone()).viewer_teams().await.unwrap();
    let ViewerTeamsOutcome::Available(teams) = &outcome else {
        panic!("expected available teams, got {outcome:?}");
    };
    assert_eq!(teams.len(), MAX_VIEWER_TEAM_PAGES);
    assert_eq!(transport.paths().len(), MAX_VIEWER_TEAM_PAGES);
}

#[tokio::test]
async fn github_viewer_teams_report_the_team_limit_past_the_page_bound() {
    let transport = ScriptedTransport::new(bounded_pages(true));
    let outcome = github(transport.clone()).viewer_teams().await.unwrap();
    assert_eq!(
        outcome,
        ViewerTeamsOutcome::Unavailable(PrTeamMembershipUnavailableReason::TeamLimitExceeded)
    );
    assert_eq!(transport.paths().len(), MAX_VIEWER_TEAM_PAGES);
}

#[tokio::test]
async fn gitlab_viewer_teams_are_unsupported_without_a_request() {
    let transport = ScriptedTransport::new(vec![]);
    let adapter = GitlabAdapter::new(client(
        ProviderKind::GitLab,
        "https://gitlab.com/api/v4",
        "https://gitlab.com",
        transport.clone(),
    ))
    .unwrap();
    let outcome = adapter.viewer_teams().await.unwrap();
    assert_eq!(
        outcome,
        ViewerTeamsOutcome::Unavailable(PrTeamMembershipUnavailableReason::UnsupportedProvider)
    );
    assert!(transport.paths().is_empty());
    assert!(!adapter.capabilities().is_empty());
    assert!(!adapter.capabilities().supports(Capability::TeamMembership));
}

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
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
use shared_types::{
    PrTeamMembershipUnavailableReason, ViewerTeam, ViewerTeams, ViewerTeamsOutcome,
};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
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

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::github::GithubAdapter;
use providers::github_conversation::GithubConversationChange;
use providers::gitlab::GitlabAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
    conditional::ConditionalFetch,
    jitter::Jitter,
    origin::InstanceOrigin,
    pagination::{DEFAULT_PAGE_SIZE, PageCursor},
    rate_limit::RateLimitLedger,
};
use reqwest::Url;
use reqwest::{
    Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, Result};

const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const NOW_SECONDS: i64 = 1_700_000_000;
const ETAG: &str = "\"discussions-v1\"";
const IF_NONE_MATCH: &str = "if-none-match";
const MERGE_REQUEST_NUMBER: u64 = 7;
const CHANGED_ETAG: &str = "\"discussions-v2\"";
const FULL: &str = include_str!("fixtures/gitlab/discussions_full.json");
const MALFORMED: &str = include_str!("fixtures/gitlab/discussions_malformed.json");

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn request_header(&self, index: usize, name: &str) -> Option<String> {
        self.requests.lock().unwrap()[index]
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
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

struct FixedClock;

impl Clock for FixedClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(NOW_SECONDS)
    }
}

struct NoSleep;

impl Sleeper for NoSleep {
    fn sleep(&self, _duration: Duration) -> SleepFuture<'_> {
        Box::pin(async {})
    }
}

struct NoJitter;

impl Jitter for NoJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}

fn scope() -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new("1").unwrap())
}

fn repository(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

fn adapter(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> GitlabAdapter {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
            Arc::new(RateLimitLedger::new().unwrap()),
            Arc::new(FixedClock),
            Arc::new(NoSleep),
            Arc::new(NoJitter),
        );
    GitlabAdapter::new(client).unwrap()
}

fn reply(status: StatusCode, body: &str, headers: &[(&str, &str)]) -> TransportResult {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.append(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(HttpResponse { status, headers: map, body: body.as_bytes().to_vec() })
}

#[tokio::test]
async fn a_second_fetch_with_the_validator_is_not_modified() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, FULL, &[("etag", ETAG)]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let repository = repository(&scope);

    let first = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, None)
        .await
        .unwrap();
    let ConditionalFetch::Fresh { value, validator, .. } = first else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator.as_deref(), Some(ETAG));
    assert_eq!(value.items.len(), 3);

    let second = adapter
        .discussions_if_changed(
            &repository,
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            validator.as_deref(),
        )
        .await
        .unwrap();

    assert!(matches!(second, ConditionalFetch::NotModified { .. }));
    assert_eq!(transport.request_header(0, IF_NONE_MATCH), None);
    assert_eq!(transport.request_header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
}

#[tokio::test]
async fn a_malformed_thread_body_fails_typed() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![reply(StatusCode::OK, MALFORMED, &[])]);
    let adapter = adapter(&scope, transport);

    let error = adapter
        .discussions_if_changed(&repository(&scope), MERGE_REQUEST_NUMBER, PageCursor::First, None)
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
}

#[tokio::test]
async fn a_malformed_caller_validator_is_refused_before_any_request() {
    let scope = scope();
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());

    let error = adapter
        .discussions_if_changed(
            &repository(&scope),
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            Some("not an etag"),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_validator_on_a_continued_page_is_refused_before_any_request() {
    let scope = scope();
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = adapter(&scope, transport.clone());
    let next = PageCursor::Next(
        Url::parse("https://gitlab.com/api/v4/projects/42/merge_requests/7/discussions?page=2")
            .unwrap(),
    );

    let error = adapter
        .discussions_if_changed(&repository(&scope), MERGE_REQUEST_NUMBER, next, Some(ETAG))
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Validation { .. }));
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_malformed_response_etag_is_ignored_on_an_unconditional_fetch() {
    let scope = scope();
    let transport =
        ScriptedTransport::new(vec![reply(StatusCode::OK, FULL, &[("etag", "not an etag")])]);
    let adapter = adapter(&scope, transport);

    let fetched = adapter
        .discussions_if_changed(&repository(&scope), MERGE_REQUEST_NUMBER, PageCursor::First, None)
        .await
        .unwrap();

    let ConditionalFetch::Fresh { validator, .. } = fetched else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator, None);
}

#[test]
fn the_recorded_fixtures_are_populated_json_lists() {
    let populations: Vec<usize> = [FULL, MALFORMED]
        .iter()
        .map(|body| serde_json::from_str::<Value>(body).unwrap().as_array().unwrap().len())
        .collect();
    assert_eq!(populations, vec![3, 1]);
}

#[tokio::test]
async fn unchanged_pr_is_304s_then_an_edit_is_one_fresh_page() {
    let scope = scope();
    let next_link = "<https://gitlab.com/api/v4/projects/42/merge_requests/7/discussions?per_page=100&page=2>; rel=\"next\"";
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, FULL, &[("etag", ETAG)]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
        reply(StatusCode::OK, FULL, &[("etag", CHANGED_ETAG)]),
        reply(StatusCode::OK, FULL, &[("etag", ETAG), ("link", next_link)]),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let repository = repository(&scope);

    let first = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, None)
        .await
        .unwrap();
    let ConditionalFetch::Fresh { validator, .. } = first else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator.as_deref(), Some(ETAG));

    let unchanged = adapter
        .discussions_if_changed(
            &repository,
            MERGE_REQUEST_NUMBER,
            PageCursor::First,
            validator.as_deref(),
        )
        .await
        .unwrap();
    assert!(matches!(unchanged, ConditionalFetch::NotModified { .. }));

    let edited = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, Some(ETAG))
        .await
        .unwrap();
    let ConditionalFetch::Fresh { value, validator, .. } = edited else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator.as_deref(), Some(CHANGED_ETAG));
    assert_eq!(value.items.len(), 3);

    let continued = adapter
        .discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, PageCursor::First, None)
        .await
        .unwrap();
    let ConditionalFetch::Fresh { value, validator, .. } = continued else {
        panic!("expected a fresh page");
    };
    assert!(value.next.is_some());
    assert!(validator.is_some_and(|validator| validator != ETAG));
    assert_eq!(transport.request_header(1, IF_NONE_MATCH).as_deref(), Some(ETAG));
}

const SECOND_PAGE_ETAG: &str = "\"discussions-page-2\"";
const NEXT_LINK: &str = "<https://gitlab.com/api/v4/projects/42/merge_requests/7/discussions?per_page=100&page=2>; rel=\"next\"";

#[tokio::test]
async fn a_two_page_list_is_not_modified_until_either_page_changes() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, FULL, &[("etag", ETAG), ("link", NEXT_LINK)]),
        reply(StatusCode::OK, FULL, &[("etag", SECOND_PAGE_ETAG)]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
        reply(StatusCode::NOT_MODIFIED, "", &[]),
        reply(StatusCode::OK, FULL, &[("etag", CHANGED_ETAG)]),
        reply(StatusCode::OK, FULL, &[("etag", ETAG), ("link", NEXT_LINK)]),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let repository = repository(&scope);
    let fetch = |cursor, validator| {
        adapter.discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, cursor, validator)
    };

    let ConditionalFetch::Fresh { value, validator, .. } =
        fetch(PageCursor::First, None).await.unwrap()
    else {
        panic!("expected a fresh page");
    };
    fetch(value.cursor().unwrap(), None).await.unwrap();
    let unchanged = fetch(PageCursor::First, validator.as_deref()).await.unwrap();
    let changed = fetch(PageCursor::First, validator.as_deref()).await.unwrap();

    assert!(matches!(unchanged, ConditionalFetch::NotModified { .. }));
    assert!(matches!(changed, ConditionalFetch::Fresh { .. }));
    assert_eq!(transport.request_header(2, IF_NONE_MATCH).as_deref(), Some(ETAG));
    assert_eq!(transport.request_header(3, IF_NONE_MATCH).as_deref(), Some(SECOND_PAGE_ETAG));
    assert_eq!(transport.requests.lock().unwrap().len(), 7);
}

#[tokio::test]
async fn a_page_read_with_an_older_cursor_does_not_complete_the_newer_sweep() {
    let scope = scope();
    let transport = ScriptedTransport::new(vec![
        reply(StatusCode::OK, FULL, &[("etag", ETAG), ("link", NEXT_LINK)]),
        reply(StatusCode::OK, FULL, &[("etag", ETAG), ("link", NEXT_LINK)]),
        reply(StatusCode::OK, FULL, &[("etag", SECOND_PAGE_ETAG)]),
        reply(StatusCode::OK, FULL, &[("etag", CHANGED_ETAG)]),
    ]);
    let adapter = adapter(&scope, transport.clone());
    let repository = repository(&scope);
    let fetch = |cursor, validator| {
        adapter.discussions_if_changed(&repository, MERGE_REQUEST_NUMBER, cursor, validator)
    };

    let ConditionalFetch::Fresh { value: older, .. } =
        fetch(PageCursor::First, None).await.unwrap()
    else {
        panic!("expected a fresh page");
    };
    let ConditionalFetch::Fresh { validator, .. } = fetch(PageCursor::First, None).await.unwrap()
    else {
        panic!("expected a fresh page");
    };
    fetch(older.cursor().unwrap(), None).await.unwrap();
    let polled = fetch(PageCursor::First, validator.as_deref()).await.unwrap();

    assert!(matches!(polled, ConditionalFetch::Fresh { .. }));
    assert_eq!(transport.requests.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn a_full_single_page_hands_out_no_validator() {
    let scope = scope();
    let thread = serde_json::from_str::<Value>(FULL).unwrap().as_array().unwrap()[0].clone();
    let full_page = Value::Array(vec![thread; DEFAULT_PAGE_SIZE as usize]).to_string();
    let transport =
        ScriptedTransport::new(vec![reply(StatusCode::OK, &full_page, &[("etag", ETAG)])]);
    let adapter = adapter(&scope, transport);

    let fetched = adapter
        .discussions_if_changed(&repository(&scope), MERGE_REQUEST_NUMBER, PageCursor::First, None)
        .await
        .unwrap();

    let ConditionalFetch::Fresh { validator, .. } = fetched else {
        panic!("expected a fresh page");
    };
    assert_eq!(validator, None);
}

const GITHUB_HEAD: &str = "2a20ba5eda32d793be4a29ea1ca6744865969d92";
const GITHUB_PULL_ETAG: &str = "\"pull-v1\"";
const GITHUB_RUNS_ETAG: &str = "\"runs-v1\"";
const GITHUB_STATUSES_ETAG: &str = "\"statuses-v1\"";
const GITHUB_CURSOR: &str = "2026-12-10T00:00:00Z";
const GITHUB_EDITED_UPDATED_AT: &str = "2026-12-11T00:00:00Z";
const GITHUB_EDITED_AT: &str = "2026-12-10T12:00:00Z";
const GITHUB_SKEWED_UPDATED_AT: &str = "2026-12-11T12:01:00Z";
const GITHUB_FUTURE_UPDATED_AT: &str = "2027-01-01T00:00:00Z";
const GRAPHQL_DATE: &str = "Fri, 11 Dec 2026 12:00:00 GMT";
const GRAPHQL_DATE_SECONDS: i64 = 1_796_990_400;
const SERVER_DATE: &str = "Thu, 01 Jan 1970 00:01:40 GMT";
const SERVER_DATE_SECONDS: i64 = 100;
const GRAPHQL_PATH: &str = "/graphql";
const GITHUB_CLOUD_API_ORIGIN: &str = "https://api.github.com";
const GITHUB_ENTERPRISE_API_ORIGIN: &str = "https://github.com/api/v3";
const REPOSITORY_PATH_SUFFIX: &str = "/repos/group/project";
const PROBE_OPERATION: &str = "PullRequestConversationProbe";
const THREADS_OPERATION: &str = "PullRequestReviewThreads";

struct RecordedRequest {
    path: String,
    if_none_match: Option<String>,
    body: String,
}

struct RoutedTransport {
    probe_updated_at: String,
    edited_thread_comment_at: Option<String>,
    requests: Mutex<Vec<RecordedRequest>>,
}

impl RoutedTransport {
    fn new(probe_updated_at: &str, edited_thread_comment_at: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            probe_updated_at: probe_updated_at.to_owned(),
            edited_thread_comment_at: edited_thread_comment_at.map(str::to_owned),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn count(&self, matches: impl Fn(&RecordedRequest) -> bool) -> usize {
        self.requests.lock().unwrap().iter().filter(|request| matches(request)).count()
    }

    fn conditional_count(&self, suffix: &str) -> usize {
        self.count(|request| request.path.ends_with(suffix) && request.if_none_match.is_some())
    }

    fn thread_node(
        &self,
        id: &str,
        comment_id: &str,
        created_at: &str,
        edited: Option<&str>,
    ) -> Value {
        json!({
            "id": id, "isResolved": false, "isCollapsed": false, "isOutdated": false,
            "subjectType": "LINE", "path": "src/lib.rs", "line": 3, "startLine": null,
            "originalLine": 3, "diffSide": "RIGHT", "resolvedBy": null,
            "viewerCanReply": true, "viewerCanResolve": true, "viewerCanUnresolve": false,
            "comments": {
                "pageInfo": {"hasNextPage": false, "endCursor": null},
                "nodes": [{
                    "id": format!("node-{comment_id}"), "fullDatabaseId": comment_id,
                    "author": {"__typename": "User", "login": "reviewer"},
                    "authorAssociation": "MEMBER", "body": "body", "createdAt": created_at,
                    "lastEditedAt": edited, "diffHunk": "", "originalCommit": null,
                    "pullRequestReview": null, "isMinimized": false, "minimizedReason": null,
                    "reactionGroups": [], "viewerCanUpdate": true, "viewerCanDelete": true,
                    "viewerCanReact": true, "viewerCanMinimize": false,
                    "viewerCanUnminimize": false, "viewerDidAuthor": false
                }]
            }
        })
    }

    fn answer(&self, request: &RecordedRequest) -> TransportResult {
        let not_modified = request.if_none_match.is_some()
            && ["/pulls/7", "/check-runs", "/statuses"]
                .iter()
                .any(|suffix| request.path.ends_with(suffix));
        if not_modified {
            return reply(StatusCode::NOT_MODIFIED, "", &[("date", SERVER_DATE)]);
        }
        let body = if request.path == GRAPHQL_PATH && request.body.contains(PROBE_OPERATION) {
            json!({"data": {"repository": {"databaseId": 42, "pullRequest": {
                "number": 7, "updatedAt": self.probe_updated_at}},
                "rateLimit": {"cost": 1}}})
        } else if request.path == GRAPHQL_PATH && request.body.contains(THREADS_OPERATION) {
            let untouched = self.thread_node("thread-1", "101", "2026-12-01T00:00:00Z", None);
            let edited = self.thread_node(
                "thread-2",
                "102",
                "2026-12-02T00:00:00Z",
                self.edited_thread_comment_at.as_deref(),
            );
            json!({"data": {"repository": {"databaseId": 42, "pullRequest": {
                "number": 7, "reviewThreads": {
                    "pageInfo": {"hasNextPage": false, "endCursor": null},
                    "nodes": [untouched, edited]}}}, "rateLimit": {"cost": 1}}})
        } else if request.path.ends_with(REPOSITORY_PATH_SUFFIX) {
            json!({"id": 42, "full_name": "group/project", "fork": false,
                "default_branch": "main",
                "permissions": {"pull": true, "push": false, "admin": false},
                "html_url": "https://github.com/group/project"})
        } else {
            json!([])
        };
        reply(StatusCode::OK, &body.to_string(), &[("date", GRAPHQL_DATE)])
    }
}

impl HttpTransport for RoutedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let recorded = RecordedRequest {
                path: request.url().path().to_owned(),
                if_none_match: request
                    .headers()
                    .get(IF_NONE_MATCH)
                    .map(|value| value.to_str().unwrap().to_owned()),
                body: request
                    .body()
                    .and_then(|body| body.as_bytes())
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default(),
            };
            let answer = self.answer(&recorded);
            self.requests.lock().unwrap().push(recorded);
            answer
        })
    }
}

fn github_scope(deployment: Deployment) -> AccountScope {
    let api_origin = match deployment {
        Deployment::Cloud => GITHUB_CLOUD_API_ORIGIN,
        Deployment::SelfHosted => GITHUB_ENTERPRISE_API_ORIGIN,
    };
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        deployment,
        InstanceOrigin::parse(api_origin).unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new("1").unwrap())
}

fn github_adapter(transport: Arc<RoutedTransport>) -> (GithubAdapter, RepositoryIdentity) {
    github_adapter_for(transport, Deployment::Cloud)
}

fn github_adapter_for(
    transport: Arc<RoutedTransport>,
    deployment: Deployment,
) -> (GithubAdapter, RepositoryIdentity) {
    let scope = github_scope(deployment);
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap();
    (GithubAdapter::new(client).unwrap(), repository(&scope))
}

#[tokio::test]
async fn unchanged_github_pr_costs_one_conditional_request_per_resource() {
    let transport = RoutedTransport::new(GITHUB_CURSOR, None);
    let (adapter, identity) = github_adapter(transport.clone());
    let since = Timestamp::parse(GITHUB_CURSOR, "since").unwrap();

    let pull = adapter
        .change_request_if_changed(&identity, MERGE_REQUEST_NUMBER, Some(GITHUB_PULL_ETAG))
        .await
        .unwrap();
    let runs = adapter
        .check_runs_if_changed(&identity, GITHUB_HEAD, Some(GITHUB_RUNS_ETAG))
        .await
        .unwrap();
    let statuses = adapter
        .commit_statuses_if_changed(&identity, GITHUB_HEAD, Some(GITHUB_STATUSES_ETAG))
        .await
        .unwrap();
    let conversation =
        adapter.conversation_since(&identity, MERGE_REQUEST_NUMBER, Some(&since)).await.unwrap();

    assert!(matches!(pull, ConditionalFetch::NotModified { server_at: Some(SERVER_DATE_SECONDS) }));
    assert!(matches!(runs, ConditionalFetch::NotModified { server_at: Some(SERVER_DATE_SECONDS) }));
    assert!(matches!(
        statuses,
        ConditionalFetch::NotModified { server_at: Some(SERVER_DATE_SECONDS) }
    ));
    assert_eq!(
        conversation,
        GithubConversationChange::Unchanged { server_at: GRAPHQL_DATE_SECONDS }
    );
    assert_eq!(transport.conditional_count("/pulls/7"), 1);
    assert_eq!(transport.conditional_count("/check-runs"), 1);
    assert_eq!(transport.conditional_count("/statuses"), 1);
    assert_eq!(transport.count(|request| request.path == GRAPHQL_PATH), 1);
    assert_eq!(transport.count(|request| request.body.contains(THREADS_OPERATION)), 0);
}

#[tokio::test]
async fn an_edited_github_comment_returns_the_whole_conversation_with_the_server_time() {
    let transport = RoutedTransport::new(GITHUB_EDITED_UPDATED_AT, Some(GITHUB_EDITED_AT));
    let (adapter, identity) = github_adapter(transport.clone());
    let since = Timestamp::parse(GITHUB_CURSOR, "since").unwrap();

    let change =
        adapter.conversation_since(&identity, MERGE_REQUEST_NUMBER, Some(&since)).await.unwrap();

    let GithubConversationChange::Changed(delta) = change else {
        panic!("an edited comment must produce a delta");
    };
    assert_eq!(delta.conversation.threads.len(), 2);
    assert_eq!(delta.server_at, GRAPHQL_DATE_SECONDS);
}

#[tokio::test]
async fn a_github_thread_state_change_without_a_new_comment_still_returns_every_thread() {
    let transport = RoutedTransport::new(GITHUB_EDITED_UPDATED_AT, None);
    let (adapter, identity) = github_adapter(transport.clone());
    let since = Timestamp::parse(GITHUB_CURSOR, "since").unwrap();

    let change =
        adapter.conversation_since(&identity, MERGE_REQUEST_NUMBER, Some(&since)).await.unwrap();

    let GithubConversationChange::Changed(delta) = change else {
        panic!("a bumped updatedAt must produce a delta");
    };
    assert_eq!(delta.conversation.threads.len(), 2);
}

#[tokio::test]
async fn a_probe_updated_at_after_the_server_date_is_rejected() {
    let transport = RoutedTransport::new(GITHUB_FUTURE_UPDATED_AT, None);
    let (adapter, identity) = github_adapter(transport.clone());
    let since = Timestamp::parse(GITHUB_CURSOR, "since").unwrap();

    let outcome = adapter.conversation_since(&identity, MERGE_REQUEST_NUMBER, Some(&since)).await;

    assert!(matches!(outcome, Err(Error::ProviderClockSkew { .. })));
    assert_eq!(transport.count(|request| request.body.contains(THREADS_OPERATION)), 0);
}

#[tokio::test]
async fn a_probe_updated_at_slightly_after_the_server_date_is_accepted() {
    let transport = RoutedTransport::new(GITHUB_SKEWED_UPDATED_AT, None);
    let (adapter, identity) = github_adapter(transport.clone());
    let since = Timestamp::parse(GITHUB_CURSOR, "since").unwrap();

    let change =
        adapter.conversation_since(&identity, MERGE_REQUEST_NUMBER, Some(&since)).await.unwrap();

    assert!(matches!(change, GithubConversationChange::Changed(_)));
}

#[tokio::test]
async fn github_repository_lookup_is_resolved_once_per_adapter() {
    let transport = RoutedTransport::new(GITHUB_CURSOR, None);
    let (adapter, identity) = github_adapter(transport.clone());

    adapter.list_change_requests(&identity, PageCursor::First).await.unwrap();
    adapter.list_change_requests(&identity, PageCursor::First).await.unwrap();

    assert_eq!(transport.count(|request| request.path.ends_with(REPOSITORY_PATH_SUFFIX)), 1);
}

#[tokio::test]
async fn self_hosted_github_repository_lookup_runs_on_every_call() {
    let transport = RoutedTransport::new(GITHUB_CURSOR, None);
    let (adapter, identity) = github_adapter_for(transport.clone(), Deployment::SelfHosted);

    adapter.list_change_requests(&identity, PageCursor::First).await.unwrap();
    adapter.list_change_requests(&identity, PageCursor::First).await.unwrap();

    assert_eq!(transport.count(|request| request.path.ends_with(REPOSITORY_PATH_SUFFIX)), 2);
}

#[tokio::test]
async fn a_failed_github_repository_lookup_is_not_cached() {
    let transport = RoutedTransport::new(GITHUB_CURSOR, None);
    let (adapter, identity) = github_adapter(transport.clone());
    let reassigned = RepositoryIdentity::new(
        identity.scope().clone(),
        RemoteRepositoryId::from_number(43),
        identity.locator().clone(),
    );

    assert!(adapter.list_change_requests(&reassigned, PageCursor::First).await.is_err());
    assert!(adapter.list_change_requests(&reassigned, PageCursor::First).await.is_err());

    assert_eq!(transport.count(|request| request.path.ends_with(REPOSITORY_PATH_SUFFIX)), 2);
}

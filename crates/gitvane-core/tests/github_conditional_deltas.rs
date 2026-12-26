use std::sync::{Arc, Mutex};

use gitvane_core::ci_insights::head_attempts;
use gitvane_core::provider_adapter::Adapter;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{BranchAnchor, ChangeRequest, ChangeRequestState};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::contract::time::Timestamp;
use providers::transport::conditional::ConditionalFetch;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::PageCursor;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Request, StatusCode};
use serde_json::{Value, json};
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const PULL_NUMBER: u64 = 7;
const HEAD_OID: &str = "2a20ba5eda32d793be4a29ea1ca6744865969d92";
const TIMESTAMP: &str = "2026-12-01T00:00:00Z";
const IF_NONE_MATCH: &str = "if-none-match";
const DATE_HEADER: &str = "date";
const GRAPHQL_PATH: &str = "/graphql";
const PROBE_OPERATION: &str = "PullRequestConversationProbe";
const THREADS_OPERATION: &str = "PullRequestReviewThreads";
const GRAPHQL_DATE: &str = "Fri, 11 Dec 2026 12:00:00 GMT";
const GRAPHQL_DATE_SECONDS: i64 = 1_796_990_400;
const SERVER_DATE: &str = "Thu, 01 Jan 1970 00:01:40 GMT";
const SERVER_DATE_SECONDS: i64 = 100;
const RUNS_AND_STATUSES_VALIDATORS: &str = "\"runs-v1\"\n\"statuses-v1\"";

struct RoutedTransport {
    not_modified_date: Option<&'static str>,
    requests: Mutex<Vec<String>>,
}

impl RoutedTransport {
    fn new(not_modified_date: Option<&'static str>) -> Arc<Self> {
        Arc::new(Self { not_modified_date, requests: Mutex::new(Vec::new()) })
    }

    fn answer(&self, path: &str, conditional: bool, body: &str) -> TransportResult {
        let mut headers = HeaderMap::new();
        let mut put_date = |date: &str| {
            headers
                .append(HeaderName::from_static(DATE_HEADER), HeaderValue::from_str(date).unwrap());
        };
        let conditional_path = path.ends_with("/check-runs") || path.ends_with("/statuses");
        if conditional && conditional_path {
            if let Some(date) = self.not_modified_date {
                put_date(date);
            }
            return Ok(HttpResponse {
                status: StatusCode::NOT_MODIFIED,
                headers,
                body: Vec::new(),
            });
        }
        let payload: Value = if path == GRAPHQL_PATH && body.contains(PROBE_OPERATION) {
            put_date(GRAPHQL_DATE);
            json!({"data": {"repository": {"databaseId": 42, "pullRequest": {
                "number": 7, "updatedAt": TIMESTAMP}}, "rateLimit": {"cost": 1}}})
        } else if path == GRAPHQL_PATH && body.contains(THREADS_OPERATION) {
            put_date(GRAPHQL_DATE);
            json!({"data": {"repository": {"databaseId": 42, "pullRequest": {
                "number": 7, "reviewThreads": {
                    "pageInfo": {"hasNextPage": false, "endCursor": null},
                    "nodes": []}}}, "rateLimit": {"cost": 1}}})
        } else if path == "/repos/group/project" {
            json!({"id": 42, "full_name": "group/project", "fork": false,
                "default_branch": "main",
                "permissions": {"pull": true, "push": false, "admin": false},
                "html_url": "https://github.com/group/project"})
        } else if path == "/repos/outsider/project" {
            json!({"id": 99, "full_name": "outsider/project", "fork": true,
                "default_branch": "main",
                "permissions": {"pull": true, "push": false, "admin": false},
                "html_url": "https://github.com/outsider/project"})
        } else if path.ends_with("/check-runs") {
            json!({"total_count": 0, "check_runs": []})
        } else if path.ends_with("/statuses") {
            let state = if path.starts_with("/repositories/42/") { "failure" } else { "success" };
            json!([{"id": 1, "context": "build", "state": state, "target_url": null,
                "created_at": TIMESTAMP, "updated_at": TIMESTAMP}])
        } else {
            json!([])
        };
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers,
            body: serde_json::to_vec(&payload).unwrap(),
        })
    }
}

impl HttpTransport for RoutedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path().to_owned();
            let conditional = request.headers().contains_key(IF_NONE_MATCH);
            let body = request
                .body()
                .and_then(|body| body.as_bytes())
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                .unwrap_or_default();
            self.requests.lock().unwrap().push(path.clone());
            self.answer(&path, conditional, &body)
        })
    }
}

fn scope() -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new("1").unwrap())
}

fn adapter(transport: Arc<RoutedTransport>) -> (Adapter, RepositoryIdentity) {
    let scope = scope();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap();
    let repository = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    (Adapter::for_kind(ProviderKind::GitHub, client).unwrap(), repository)
}

fn change_request() -> ChangeRequest {
    let anchor = |ref_name: &str| BranchAnchor {
        repository_id: None,
        full_path: None,
        ref_name: ref_name.to_owned(),
        commit_oid: None,
    };
    let timestamp = Timestamp::parse(TIMESTAMP, "timestamp").unwrap();
    ChangeRequest {
        id: "pull-7".to_owned(),
        number: PULL_NUMBER,
        title: "title".to_owned(),
        body: String::new(),
        state: ChangeRequestState::Open,
        draft: false,
        author: "author".to_owned(),
        source: anchor("feature"),
        target: anchor("main"),
        from_fork: false,
        maintainers_can_edit: None,
        head_oid: HEAD_OID.to_owned(),
        base_oid: None,
        changed_files: None,
        commit_count: None,
        web_url: "https://github.com/group/project/pull/7".to_owned(),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        native_stack: None,
        display: Default::default(),
    }
}

#[tokio::test]
async fn a_github_thread_delta_is_one_complete_page_stamped_with_the_server_time() {
    let (adapter, repository) = adapter(RoutedTransport::new(None));

    let fetched = adapter
        .comments_if_changed(&repository, PULL_NUMBER, PageCursor::First, None, None)
        .await
        .unwrap();

    let ConditionalFetch::Fresh { value, validator, server_at } = fetched else {
        panic!("a first fetch must be fresh");
    };
    assert_eq!(value.next_cursor, None);
    assert_eq!(validator, None);
    assert_eq!(server_at, Some(GRAPHQL_DATE_SECONDS));
}

#[tokio::test]
async fn github_checks_not_modified_report_the_date_header_as_server_time() {
    let (adapter, repository) = adapter(RoutedTransport::new(Some(SERVER_DATE)));

    let fetched = adapter
        .checks_if_changed(&repository, &change_request(), Some(RUNS_AND_STATUSES_VALIDATORS))
        .await
        .unwrap();

    assert!(matches!(
        fetched,
        ConditionalFetch::NotModified { server_at: Some(SERVER_DATE_SECONDS) }
    ));
}

#[tokio::test]
async fn checks_of_a_fork_pull_request_come_from_the_receiving_repository() {
    let transport = RoutedTransport::new(None);
    let (adapter, repository) = adapter(transport.clone());
    let mut request = change_request();
    request.from_fork = true;
    request.source.repository_id = Some(RemoteRepositoryId::from_number(99));
    request.source.full_path = Some("outsider/project".to_owned());

    let page = adapter.checks(&repository, &request, PageCursor::First, true).await.unwrap();
    let ConditionalFetch::Fresh { value, .. } =
        adapter.checks_if_changed(&repository, &request, None).await.unwrap()
    else {
        panic!("a first fetch must be fresh");
    };
    let attempts = head_attempts(&adapter, &repository, &request).await.unwrap().attempts;

    let conclusions: Vec<_> = page
        .items
        .iter()
        .chain(&value.statuses.items)
        .map(|check| check.conclusion.as_deref())
        .chain(attempts.iter().map(|attempt| attempt.conclusion.as_deref()))
        .collect();
    assert_eq!(conclusions, [Some("failure"); 3]);
    let requests = transport.requests.lock().unwrap();
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|path| !path.contains("outsider") && !path.contains("99/")));
}

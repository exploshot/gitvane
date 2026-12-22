#[path = "fixtures/repository_issues_page.rs"]
mod repository_issues_page;
use repository_issues_page::{repository_issue_node, repository_issues_page};

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use providers::contract::{
    auth::{
        ApiToken, AuthScheme, AuthenticationMethod, BoundCredential, cloud_oauth_grant,
        supported_authentication_methods,
    },
    capability::{Capability, CapabilityOutcome, ServerVersion},
    dto::*,
    identity::*,
    time::{Clock, SleepFuture, Sleeper, Timestamp},
};
use providers::oauth::config::{OAuthClientConfig, availability};
use providers::transport::backoff::{MAX_CALL_DEADLINE_SECONDS, MAX_RETRY_ATTEMPTS, RetryStop};
use providers::transport::diagnostics::{
    ConnectionFailure, CredentialSource, ErrorSignature, MAX_DIAGNOSTIC_CHAIN_BYTES, WriteDelivery,
    build_diagnostic_chain, classify_status, classify_transport, status_delivery,
};
use providers::transport::jitter::Jitter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{
    MAX_PROVIDER_PAGE_NUMBER, PageCursor, RateLimit, next_page,
};
use providers::transport::rate_limit::{
    MIN_RATE_LIMIT_COOLOFF_SECONDS, RateLimitHeaderFault, RateLimitLedger, RateLimitStatus,
};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, MAX_RESPONSE_BYTES, ReqwestTransport, ResponseFuture,
    SpendCaller, TransportConfig, TransportFault, TransportResult,
};
use providers::{
    github::{self, GithubAdapter},
    gitlab::{self, GitlabAdapter, GitlabDraftNote},
};
use reqwest::{
    Method, Request, StatusCode, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{DispatchPhase, Error, Result};
use shared_types::PrReviewDecision;
use shared_types::provider::{ProviderIssueState, ProviderOAuthGrant};

const GITHUB_WEB_REPOSITORY: &str = "https://github.com/group/project";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECRET: &str = "fixture-token-never-live";
const CREATED: &str = "2026-09-06T12:00:00Z";
const QUOTED_TITLE_NEXT_LINK: &str =
    "<https://gitlab.test/api/v4/projects?page=2>; rel=\"next\"; title=\"older, newer\"";
const REVIEW_CHILD_ROLE_ENV: &str = "GITVANE_REVIEW_LOCK_TEST_ROLE";
const REVIEW_CHILD_DIRECTORY_ENV: &str = "GITVANE_REVIEW_LOCK_TEST_DIRECTORY";
const REVIEW_CHILD_TEST_NAME: &str = "provider_contracts::gitlab_review_submission_process_child";
const REVIEW_CHILD_WAIT: Duration = Duration::from_secs(10);
const REVIEW_SECOND_CHECK_WINDOW: Duration = Duration::from_secs(1);
const REVIEW_FILE_POLL: Duration = Duration::from_millis(10);
const REVIEW_FIRST: &str = "first";
const REVIEW_SECOND: &str = "second";
const REVIEW_FIRST_NOTE_ID: u64 = 1;
const REVIEW_SECOND_NOTE_ID: u64 = 2;
const REVIEW_ACCOUNT_ID: &str = "1";
const REVIEW_REQUEST_NUMBER: u64 = 7;
const REVIEW_MOCK_LOCK_FILE: &str = "mock-stage.lock";
const REVIEW_STAGED_FILE: &str = "staged";
const REVIEW_STORE_LOCK_PREFIX: &str = "gitlab-review-";
const REVIEW_STORE_LOCK_SUFFIX: &str = ".lock";

fn review_lock_dir() -> &'static Path {
    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIRECTORY.get_or_init(|| tempfile::tempdir().unwrap()).path()
}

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
        assert!(!requests.is_empty());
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
fn response_with(status: StatusCode, pairs: &[(&str, &str)]) -> TransportResult {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(HttpResponse { status, headers, body: serde_json::to_vec(&json!({})).unwrap() })
}
const RETRY_NOW_SECONDS: i64 = 1_700_000_000;
const RETRY_AFTER_DATE: &str = "Tue, 14 Nov 2023 22:15:20 GMT";
const PRE_SEND_CLOCK_READS: usize = 3;
fn retry_now() -> Timestamp {
    Timestamp::from_epoch_seconds(RETRY_NOW_SECONDS).unwrap()
}
struct RetryTestClock(AtomicI64);
impl RetryTestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(RETRY_NOW_SECONDS)))
    }
}
impl Clock for RetryTestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}
struct StillSleeper;
impl Sleeper for StillSleeper {
    fn sleep(&self, _duration: Duration) -> SleepFuture<'_> {
        Box::pin(async {})
    }
}
struct AdvancingSleeper {
    clock: Arc<RetryTestClock>,
}
impl Sleeper for AdvancingSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.clock.0.fetch_add(duration.as_secs() as i64, Ordering::SeqCst);
        Box::pin(async {})
    }
}
struct ZeroJitter;
impl Jitter for ZeroJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}
const STEPPING_CLOCK_EXHAUSTED: &str = "stepping clock has no more scripted readings";
struct SteppingClock(Mutex<VecDeque<i64>>);
impl SteppingClock {
    fn new(steps: Vec<i64>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(steps.into())))
    }
}
impl Clock for SteppingClock {
    fn unix_seconds(&self) -> Result<i64> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| Error::Validation { reason: STEPPING_CLOCK_EXHAUSTED.to_owned() })
    }
}
struct RecordingSleeper(Mutex<Vec<Duration>>);
impl RecordingSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }
    fn waits(&self) -> Vec<Duration> {
        self.0.lock().unwrap().clone()
    }
}
impl Sleeper for RecordingSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.0.lock().unwrap().push(duration);
        Box::pin(async {})
    }
}
fn instance(kind: ProviderKind, deployment: Deployment) -> ProviderInstance {
    let (api, web) = match (kind, deployment) {
        (ProviderKind::GitHub, Deployment::Cloud) => {
            ("https://api.github.com", "https://github.com")
        }
        (ProviderKind::GitHub, Deployment::SelfHosted) => {
            ("https://enterprise.test:8443/api/v3", "https://enterprise.test:8443")
        }
        (ProviderKind::GitLab, Deployment::Cloud) => {
            ("https://gitlab.com/api/v4", "https://gitlab.com")
        }
        (ProviderKind::GitLab, Deployment::SelfHosted) => {
            ("https://gitlab.test:8443/forge/api/v4", "https://gitlab.test:8443/forge")
        }
    };
    ProviderInstance::new(
        kind,
        deployment,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    )
}
fn account_scope(kind: ProviderKind, deployment: Deployment, account: &str) -> AccountScope {
    AccountScope::new(instance(kind, deployment), AccountId::new(account).unwrap())
}
fn client<T: HttpTransport + 'static>(scope: AccountScope, transport: Arc<T>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(SECRET).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}
fn identity(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}
fn github_repository(instance: &ProviderInstance) -> Value {
    json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":false,"admin":false},"html_url":format!("{}/group/project",instance.web_origin().canonical())})
}

#[tokio::test]
async fn single_issue_endpoints_read_closed_issues_and_complete_details() {
    let github_scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let mut github_comment_page = response(json!([{"body":"First reply","user":{"login":"reviewer"},"created_at":"2026-10-07T09:30:00Z"}])).unwrap();
    github_comment_page.headers.insert("link", HeaderValue::from_static("<https://api.github.com/repositories/42/issues/973/comments?per_page=100&page=2>; rel=\"next\""));
    let github_transport = ScriptedTransport::new(vec![
        response(github_repository(github_scope.instance())),
        response(json!({"number": 973, "state": "closed", "title": "Closed GitHub issue",
            "user": {"login": "author"}, "assignee": {"login": "reviewer"},
            "html_url": "https://github.com/group/project/issues/973", "body":"Full issue", "comments":2})),
        Ok(github_comment_page),
        response(
            json!([{"body":"Second reply","user":{"login":"reviewer"},"created_at":"2026-10-07T10:30:00Z"}]),
        ),
        response(
            json!([{"event":"cross-referenced","source":{"type":"issue","issue":{"number":974,"title":"Fix","html_url":"https://github.com/group/project/pull/974","pull_request":{}}}}]),
        ),
    ]);
    let github =
        GithubAdapter::new(client(github_scope.clone(), github_transport.clone())).unwrap();
    let github_issue = github.issue(&identity(&github_scope), 973).await.unwrap();
    assert_eq!(github_issue.state, shared_types::provider::ProviderRequestState::Closed);
    assert_eq!(github_issue.assignee.as_deref(), Some("reviewer"));
    let github_details = github_issue.details.as_ref().unwrap();
    assert_eq!(github_details.comments.as_ref().unwrap().len(), 2);
    assert_eq!(github_details.linked_pull_requests.as_ref().unwrap().len(), 1);
    github_transport.assert_exhausted(5);
    assert_eq!(
        github_transport.requests.lock().unwrap()[1].url().path(),
        "/repositories/42/issues/973"
    );
    assert_eq!(
        github_transport.requests.lock().unwrap()[2].url().path(),
        "/repositories/42/issues/973/comments"
    );
    assert_eq!(
        github_transport.requests.lock().unwrap()[4].url().path(),
        "/repositories/42/issues/973/timeline"
    );
    assert_eq!(
        github_transport.requests.lock().unwrap()[3]
            .url()
            .query_pairs()
            .find(|(key, _)| key == "page")
            .unwrap()
            .1,
        "2"
    );

    let gitlab_scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let gitlab_transport = ScriptedTransport::new(vec![
        response(json!({
            "iid": 973, "state": "closed", "title": "Closed GitLab issue",
            "author": {"username": "author"}, "assignee": {"username": "reviewer"},
            "web_url": "https://gitlab.com/group/project/-/issues/973", "description":"Full issue", "weight":3
        })),
        response(
            json!([{"body":"Reply","author":{"username":"reviewer"},"created_at":"2026-10-07T09:30:00Z"}]),
        ),
        response(
            json!([{"iid":974,"title":"Related","web_url":"https://gitlab.com/group/project/-/issues/974","link_type":"blocks"}]),
        ),
        response(
            json!([{"iid":975,"title":"MR","web_url":"https://gitlab.com/group/project/-/merge_requests/975","references":{"full":"group/project!975"}}]),
        ),
    ]);
    let gitlab =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_transport.clone())).unwrap();
    let gitlab_issue = gitlab.reference_issue(&identity(&gitlab_scope), 973).await.unwrap();
    assert_eq!(gitlab_issue.state, shared_types::provider::ProviderRequestState::Closed);
    assert_eq!(gitlab_issue.assignee.as_deref(), Some("reviewer"));
    let gitlab_details = gitlab_issue.details.as_ref().unwrap();
    assert_eq!(gitlab_details.comments.as_ref().unwrap().len(), 1);
    assert_eq!(gitlab_details.linked_issues.as_ref().unwrap().len(), 1);
    assert_eq!(gitlab_details.linked_pull_requests.as_ref().unwrap()[0].id, "group/project!975");
    gitlab_transport.assert_exhausted(4);
    assert_eq!(
        gitlab_transport.requests.lock().unwrap()[0].url().path(),
        "/api/v4/projects/42/issues/973"
    );
    assert_eq!(
        gitlab_transport.requests.lock().unwrap()[1].url().path(),
        "/api/v4/projects/42/issues/973/notes"
    );
    assert_eq!(
        gitlab_transport.requests.lock().unwrap()[2].url().path(),
        "/api/v4/projects/42/issues/973/links"
    );
    assert_eq!(
        gitlab_transport.requests.lock().unwrap()[3].url().path(),
        "/api/v4/projects/42/issues/973/related_merge_requests"
    );
}

#[tokio::test]
async fn github_number_classifies_a_pull_request_before_reading_its_detail() {
    let cases = [
        json!({"number":7,"pull_request":{"html_url":"https://github.com/group/project/pull/7"},
            "html_url":"https://github.com/group/project/issues/7"}),
        json!({"number":7,"pull_request":{},"html_url":"https://github.com/group/project/pull/7"}),
    ];
    let expected_cases = 2;
    assert_eq!(cases.len(), expected_cases);
    let mut observed = 0;
    for issue_response in cases {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(vec![
            response(github_repository(scope.instance())),
            response(issue_response),
            response(github_pull(scope.instance())),
        ]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let repository = identity(&scope);
        assert!(adapter.reference_issue(&repository, 7).await.unwrap().is_none());
        let pull = adapter.change_request(&repository, 7).await.unwrap();
        assert_eq!(pull.number, 7);
        assert_eq!(pull.source.ref_name, "topic");
        assert_eq!(pull.target.ref_name, "main");
        transport.assert_exhausted(3);
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1].url().path(), "/repositories/42/issues/7");
        assert_eq!(requests[2].url().path(), "/repositories/42/pulls/7");
        observed += 1;
    }
    assert_eq!(observed, expected_cases);
}

#[tokio::test]
async fn github_hover_uses_the_authoritative_review_decision() {
    let cases = [
        (json!("APPROVED"), Some(PrReviewDecision::Approved), false),
        (json!("CHANGES_REQUESTED"), Some(PrReviewDecision::ChangesRequested), false),
        (json!("REVIEW_REQUIRED"), Some(PrReviewDecision::ReviewRequired), false),
        (Value::Null, None, false),
        (json!("unknown"), None, true),
    ];
    let expected_cases = 5;
    assert_eq!(cases.len(), expected_cases);
    let mut observed = 0;
    for (wire_decision, expected, rejected) in cases {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let transport =
            ScriptedTransport::new(vec![response(json!({"data":{"repository":{"databaseId":42,
                "pullRequest":{"number":7,"reviewDecision":wire_decision}}}}))]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let result = adapter.hover_review_decision(&identity(&scope), 7).await;
        if rejected {
            assert!(matches!(result, Err(Error::Validation { .. })));
        } else {
            assert_eq!(result.unwrap(), expected);
        }
        transport.assert_exhausted(1);
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests[0].url().path(), "/graphql");
        let body: Value =
            serde_json::from_slice(requests[0].body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["variables"]["number"], 7);
        assert!(body["query"].as_str().unwrap().contains("reviewDecision"));
        observed += 1;
    }
    assert_eq!(observed, expected_cases);
}

#[tokio::test]
async fn github_number_reads_an_issue_with_complete_details() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!({"number":7,"state":"open","title":"Fix issue","user":{"login":"alice"},
            "html_url":"https://github.com/group/project/issues/7"})),
        response(
            json!([{"body":"Hover comment","user":{"login":"reviewer"},"created_at":"2026-10-07T09:30:00Z"}]),
        ),
        response(json!([])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let issue = adapter.issue(&identity(&scope), 7).await.unwrap();
    assert_eq!(issue.number, 7);
    assert_eq!(issue.title, "Fix issue");
    assert_eq!(issue.details.as_ref().unwrap().comments.as_ref().unwrap()[0].body, "Hover comment");
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[1].url().path(), "/repositories/42/issues/7");
    assert_eq!(requests[2].url().path(), "/repositories/42/issues/7/comments");
    assert_eq!(requests[3].url().path(), "/repositories/42/issues/7/timeline");
}

#[tokio::test]
async fn issue_only_contract_rejects_a_pull_request_with_a_typed_error() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(
            json!({"number":7,"pull_request":{},"html_url":"https://github.com/group/project/pull/7"}),
        ),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.issue(&identity(&scope), 7).await,
        Err(Error::ProviderIssueIsPullRequest { number: 7 })
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_pull_marker_rejects_a_different_number_before_pull_detail() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(
            json!({"number":8,"pull_request":{},"html_url":"https://github.com/group/project/pull/8"}),
        ),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.reference_issue(&identity(&scope), 7).await,
        Err(Error::Validation { .. })
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_pull_marker_rejects_a_mismatched_nested_url_before_pull_detail() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!({"number":7,
            "pull_request":{"html_url":"https://github.com/group/project/pull/8"},
            "html_url":"https://github.com/group/project/pull/7"})),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.reference_issue(&identity(&scope), 7).await,
        Err(Error::Validation { .. })
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_issue_and_merge_request_numbers_use_distinct_endpoints() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!({"iid":7,"state":"opened","title":"Issue","author":{"username":"alice"},
            "web_url":"https://gitlab.com/group/project/-/issues/7"})),
        response(
            json!([{"body":"Hover comment","author":{"username":"reviewer"},"created_at":"2026-10-07T09:30:00Z"}]),
        ),
        response(json!([])),
        response(json!([])),
        response(gitlab_merge(scope.instance())),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    let issue = adapter.reference_issue(&repository, 7).await.unwrap();
    assert_eq!(issue.title, "Issue");
    assert_eq!(issue.details.as_ref().unwrap().comments.as_ref().unwrap()[0].body, "Hover comment");
    assert_eq!(adapter.change_request(&repository, 7).await.unwrap().title, "Review");
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[0].url().path(), "/api/v4/projects/42/issues/7");
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/issues/7/notes");
    assert_eq!(requests[2].url().path(), "/api/v4/projects/42/issues/7/links");
    assert_eq!(requests[3].url().path(), "/api/v4/projects/42/issues/7/related_merge_requests");
    assert_eq!(requests[4].url().path(), "/api/v4/projects/42/merge_requests/7");
}

#[tokio::test]
async fn issue_lists_request_closed_state_from_both_providers() {
    let github_scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let github_transport = ScriptedTransport::new(vec![response(repository_issues_page(
        &[repository_issue_node(GITHUB_WEB_REPOSITORY, 973, "CLOSED", "Issue")],
        None,
    ))]);
    let github =
        GithubAdapter::new(client(github_scope.clone(), github_transport.clone())).unwrap();
    let github_page = github
        .list_issues(&identity(&github_scope), PageCursor::First, ProviderIssueState::Closed)
        .await
        .unwrap();
    assert_eq!(github_page.items.len(), 1);
    assert_eq!(github_page.items[0].state, shared_types::provider::ProviderRequestState::Closed);
    github_transport.assert_exhausted(1);
    assert_eq!(github_issue_variables(&github_transport, 0)["states"], json!(["CLOSED"]));

    let gitlab_scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let gitlab_transport = ScriptedTransport::new(vec![response(json!([{
        "iid": 973, "state": "closed", "title": "Closed GitLab issue",
        "author": {"username": "author"},
        "web_url": "https://gitlab.com/group/project/-/issues/973"
    }]))]);
    let gitlab =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_transport.clone())).unwrap();
    let gitlab_page = gitlab
        .list_issues(&identity(&gitlab_scope), PageCursor::First, ProviderIssueState::Closed)
        .await
        .unwrap();
    assert_eq!(gitlab_page.items.len(), 1);
    assert_eq!(gitlab_page.items[0].state, shared_types::provider::ProviderRequestState::Closed);
    gitlab_transport.assert_exhausted(1);
    let gitlab_requests = gitlab_transport.requests.lock().unwrap();
    assert_eq!(
        gitlab_requests[0].url().query_pairs().find(|(key, _)| key == "state").unwrap().1,
        "closed"
    );
}

#[tokio::test]
async fn github_single_issue_rejects_a_response_for_a_different_number() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!({
            "number": 974,
            "state": "open",
            "title": "Different issue",
            "user": { "login": "author" },
            "html_url": "https://github.com/group/project/issues/974"
        })),
    ]);
    let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    let result = github.issue(&identity(&scope), 973).await;

    assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
    transport.assert_exhausted(2);
}

fn github_issue_variables(transport: &ScriptedTransport, index: usize) -> Value {
    let requests = transport.requests.lock().unwrap();
    let body = requests[index].body().unwrap().as_bytes().unwrap();
    serde_json::from_slice::<Value>(body).unwrap()["variables"].take()
}

#[tokio::test]
async fn github_cloud_issue_pages_follow_the_end_cursor_and_reject_foreign_cursors() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(repository_issues_page(
            &[repository_issue_node(GITHUB_WEB_REPOSITORY, 1, "OPEN", "Issue")],
            Some("page-two"),
        )),
        response(repository_issues_page(
            &[repository_issue_node(GITHUB_WEB_REPOSITORY, 2, "OPEN", "Issue")],
            None,
        )),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    let first = adapter
        .list_issues(&identity(&scope), PageCursor::First, ProviderIssueState::Open)
        .await
        .unwrap();
    assert_eq!(first.items.len(), 1);
    let cursor = first.next.as_ref().expect("the end cursor must produce a next page");
    let second = adapter
        .list_issues(
            &identity(&scope),
            PageCursor::from_next(cursor.as_str()).unwrap(),
            ProviderIssueState::Open,
        )
        .await
        .unwrap();
    assert_eq!(second.items[0].number, 2);
    assert!(second.next.is_none());

    let foreign = cursor.as_str().replace("repository=42", "repository=43");
    let refused = adapter
        .list_issues(
            &identity(&scope),
            PageCursor::from_next(&foreign).unwrap(),
            ProviderIssueState::Open,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason == "pagination cursor changed the provider endpoint"),
        "{refused:?}"
    );
    transport.assert_exhausted(2);
    assert_eq!(github_issue_variables(&transport, 1)["after"], json!("page-two"));
}

#[tokio::test]
async fn github_issue_cursor_is_accepted_and_changed_filters_are_rejected() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let endpoint = "https://api.github.com/graphql?repository=42&state=open";
    let real_shape = format!("{endpoint}&after=Y3Vyc29yOnYyOpLPAAABoeC0mxjPAAAAAX36HDI%3D");
    let accepted = ScriptedTransport::new(vec![response(repository_issues_page(
        &[repository_issue_node(GITHUB_WEB_REPOSITORY, 1, "OPEN", "Issue")],
        None,
    ))]);
    let adapter = GithubAdapter::new(client(scope.clone(), accepted.clone())).unwrap();
    adapter
        .list_issues(
            &identity(&scope),
            PageCursor::from_next(&real_shape).unwrap(),
            ProviderIssueState::Open,
        )
        .await
        .unwrap();
    accepted.assert_exhausted(1);

    let legacy = "https://api.github.com/repositories/42/issues?per_page=100&state=open&page=2";
    let restarted = ScriptedTransport::new(vec![response(repository_issues_page(&[], None))]);
    GithubAdapter::new(client(scope.clone(), restarted.clone()))
        .unwrap()
        .list_issues(
            &identity(&scope),
            PageCursor::from_next(legacy).unwrap(),
            ProviderIssueState::Open,
        )
        .await
        .unwrap();
    restarted.assert_exhausted(1);
    assert_eq!(github_issue_variables(&restarted, 0)["after"], Value::Null);

    let rejected = [
        "https://api.github.com/graphql?repository=42&state=closed&after=abc".to_owned(),
        format!("{endpoint}&labels=bug&after=abc"),
        format!("{endpoint}&after=a&after=b"),
        "https://api.github.com/repositories/42/issues?state=open&after=abc".to_owned(),
        "https://elsewhere.test/graphql?repository=42&state=open&after=abc".to_owned(),
    ];
    let mut refusals = 0;
    for next in &rejected {
        let transport = ScriptedTransport::new(Vec::new());
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let result = adapter
            .list_issues(
                &identity(&scope),
                PageCursor::from_next(next).unwrap(),
                ProviderIssueState::Open,
            )
            .await;
        assert!(matches!(result, Err(Error::Validation { .. })), "{next}: {result:?}");
        assert!(transport.requests.lock().unwrap().is_empty());
        refusals += 1;
    }
    assert_eq!(refusals, rejected.len());
}

#[tokio::test]
async fn github_issue_list_of_a_pull_request_heavy_repository_needs_exactly_one_request() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![response(repository_issues_page(
        &[repository_issue_node(GITHUB_WEB_REPOSITORY, 973, "OPEN", "Issue")],
        None,
    ))]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    let page = adapter
        .list_issues(&identity(&scope), PageCursor::First, ProviderIssueState::Open)
        .await
        .unwrap();

    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].number, 973);
    assert!(page.next.is_none());
    transport.assert_exhausted(1);
    assert_eq!(transport.requests.lock().unwrap()[0].url().path(), "/graphql");
}

#[tokio::test]
async fn github_issue_list_refusals_stay_typed() {
    let graphql_error = |kind: &str| response(json!({"data": null, "errors": [{"type": kind}]}));
    let mut disabled = repository_issues_page(&[], None);
    disabled["data"]["repository"]["hasIssuesEnabled"] = json!(false);
    let cases = [
        (response_with(StatusCode::FORBIDDEN, &[]), Some(403)),
        (graphql_error("FORBIDDEN"), Some(403)),
        (graphql_error("NOT_FOUND"), Some(404)),
        (response(disabled), Some(410)),
        (graphql_error("RATE_LIMITED"), None),
    ];
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let mut checked = 0;
    for (reply, status) in cases {
        let transport = ScriptedTransport::new(vec![reply]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let result = adapter
            .list_issues(&identity(&scope), PageCursor::First, ProviderIssueState::Open)
            .await;
        match status {
            Some(expected) => assert!(
                matches!(&result, Err(Error::ProviderResponse { status_code, .. }) if *status_code == expected),
                "{expected}: {result:?}"
            ),
            None => assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}"),
        }
        transport.assert_exhausted(1);
        checked += 1;
    }
    assert!(checked > 1);
}

fn github_pull(instance: &ProviderInstance) -> Value {
    json!({"id":900,"number":7,"title":"Review","body":"body","state":"open","draft":true,
        "user":{"login":"author"},"head":{"repo":{"id":99,"full_name":"fork/project"},"ref":"topic","sha":HEAD},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":"main","sha":BASE},
        "html_url":format!("{}/group/project/pull/7",instance.web_origin().canonical()),"created_at":CREATED,"updated_at":CREATED})
}

#[tokio::test]
async fn github_convert_to_draft_confirms_only_a_draft_receipt() {
    let mut confirmed = 0;
    for is_draft in [true, false] {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let mut pull = github_pull(scope.instance());
        pull["node_id"] = json!("PR_test");
        let transport = ScriptedTransport::new(vec![
            response(github_repository(scope.instance())),
            response(pull.clone()),
            response(pull),
            response(json!({"data":{"convertPullRequestToDraft":{
                "pullRequest":{"id":"PR_test","isDraft":is_draft}}}})),
        ]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let outcome = adapter
            .pull_request_action(
                &identity(&scope),
                7,
                HEAD,
                &shared_types::provider::ProviderPullRequestAction::ConvertToDraft,
            )
            .await
            .unwrap();
        if is_draft {
            assert!(matches!(outcome, WriteOutcome::Confirmed(())));
            confirmed += 1;
        } else {
            assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
        }
        transport.assert_exhausted(4);
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests[3].url().path(), "/graphql");
        let body: Value =
            serde_json::from_slice(requests[3].body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["variables"]["pullRequestId"], "PR_test");
    }
    assert_eq!(confirmed, 1);
}

#[tokio::test]
async fn github_created_pull_response_confirms_a_real_shaped_201() {
    const REPOSITORY_ID: u64 = 1_356_496_887;
    const PULL_NUMBER: u64 = 16;
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let repository = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(REPOSITORY_ID),
        RepositoryLocator::parse("exploshot/next-git-gui").unwrap(),
    );
    let mut repository_response = github_repository(scope.instance());
    repository_response["id"] = json!(REPOSITORY_ID);
    repository_response["full_name"] = json!("exploshot/next-git-gui");
    repository_response["html_url"] =
        json!(format!("{}/exploshot/next-git-gui", scope.instance().web_origin().canonical()));
    let recorded = include_bytes!("fixtures/github/created_pulls/pull-16.json");
    assert!(recorded.len() < MAX_RESPONSE_BYTES);
    let transport = ScriptedTransport::new(vec![
        response(repository_response),
        Ok(HttpResponse {
            status: StatusCode::CREATED,
            headers: HeaderMap::new(),
            body: recorded.to_vec(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope, Arc::clone(&transport))).unwrap();
    let outcome = adapter
        .create_change_request(
            &repository,
            "p4/ngg-1422-startup-resilience",
            "phase4",
            "p4/ngg-1422-startup-resilience",
            "",
            false,
        )
        .await
        .unwrap();
    let WriteOutcome::Confirmed(request) = outcome else {
        panic!("the recorded creation response must confirm the write");
    };
    assert_eq!(request.number, PULL_NUMBER);
    assert_eq!(request.source.ref_name, "p4/ngg-1422-startup-resilience");
    assert_eq!(request.target.ref_name, "phase4");
    assert_eq!(request.head_oid, "a19f7b3d6a09d84368855879b660eece2ceca819");
    assert_eq!(request.state, ChangeRequestState::Open);
    assert_eq!(request.source.repository_id.as_ref(), Some(repository.remote_id()));
    assert_eq!(request.target.repository_id.as_ref(), Some(repository.remote_id()));
    assert_eq!(request.body, "");
    transport.assert_exhausted(2);
}

#[test]
fn github_merged_at_requires_a_valid_timestamp() {
    let instance = instance(ProviderKind::GitHub, Deployment::Cloud);
    let repository_id = RemoteRepositoryId::from_number(42);
    let mut pull = github_pull(&instance);
    pull["state"] = json!("closed");
    pull["merged"] = json!(true);
    pull["merged_at"] = json!("bogus");
    assert!(matches!(
        github::parse_change_request(&pull, &instance, &repository_id),
        Err(Error::Validation { reason }) if reason.contains("merged_at")
    ));
    pull["merged_at"] = json!(CREATED);
    assert_eq!(
        github::parse_change_request(&pull, &instance, &repository_id).unwrap().state,
        ChangeRequestState::Merged
    );
}

#[test]
fn provider_web_urls_match_repository_and_change_request_identity() {
    let mut rejected = 0;
    for deployment in [Deployment::Cloud, Deployment::SelfHosted] {
        for kind in [ProviderKind::GitHub, ProviderKind::GitLab] {
            let scope = account_scope(kind, deployment, "1");
            let instance = scope.instance();
            let repository = identity(&scope);
            let web = instance.web_origin().canonical();
            match kind {
                ProviderKind::GitHub => {
                    let mut repo = github_repository(instance);
                    assert!(github::parse_repository(&repo, instance).is_ok());
                    repo["html_url"] = json!(format!("{web}/group/other"));
                    assert!(github::parse_repository(&repo, instance).is_err());
                    rejected += 1;

                    let mut pull = github_pull(instance);
                    assert!(
                        github::parse_change_request(&pull, instance, repository.remote_id())
                            .is_ok()
                    );
                    pull["html_url"] = json!(format!("{web}/group/project/pull/8"));
                    assert!(
                        github::parse_change_request(&pull, instance, repository.remote_id())
                            .is_err()
                    );
                    rejected += 1;
                    pull["html_url"] = json!(format!("{web}/group/other/pull/7"));
                    assert!(
                        github::parse_change_request(&pull, instance, repository.remote_id())
                            .is_err()
                    );
                    rejected += 1;
                }
                ProviderKind::GitLab => {
                    let mut repo = json!({"id":42,"path_with_namespace":"group/project",
                        "web_url":format!("{web}/group/project")});
                    assert!(gitlab::parse_repository(&repo, instance).is_ok());
                    repo["web_url"] = json!(format!("{web}/group/other"));
                    assert!(gitlab::parse_repository(&repo, instance).is_err());
                    rejected += 1;

                    let mut merge = gitlab_merge(instance);
                    assert!(gitlab::parse_change_request(&merge, instance, &repository).is_ok());
                    merge["web_url"] = json!(format!("{web}/group/project/-/merge_requests/8"));
                    assert!(gitlab::parse_change_request(&merge, instance, &repository).is_err());
                    rejected += 1;
                    merge["web_url"] = json!(format!("{web}/group/other/-/merge_requests/7"));
                    assert!(gitlab::parse_change_request(&merge, instance, &repository).is_err());
                    rejected += 1;
                }
            }
        }
    }
    assert!(rejected >= 8);
}
fn gitlab_merge(instance: &ProviderInstance) -> Value {
    json!({"id":900,"iid":7,"title":"Review","description":"body","state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":99,"target_project_id":42,"source_branch":"topic","target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":BASE,"start_sha":BASE},"web_url":format!("{}/group/project/-/merge_requests/7",instance.web_origin().canonical()),"created_at":CREATED,"updated_at":CREATED})
}
fn same_project_gitlab_merge(instance: &ProviderInstance) -> Value {
    let mut merge = gitlab_merge(instance);
    merge["source_project_id"] = json!(42);
    merge
}
fn github_review() -> Value {
    json!({"id":25,"user":{"login":"reviewer"},"state":"APPROVED","body":"looks good","commit_id":HEAD,"submitted_at":CREATED})
}
fn note() -> Value {
    json!({"id":1,"author":{"username":"reviewer"},"body":"note","created_at":CREATED,"resolvable":true,"resolved":false,
    "position":{"position_type":"text","head_sha":HEAD,"base_sha":BASE,"start_sha":BASE,"new_path":"src/main.rs","old_path":"src/main.rs","new_line":7,"old_line":null}})
}
fn text_response(status: StatusCode, body: &str) -> TransportResult {
    Ok(HttpResponse { status, headers: HeaderMap::new(), body: body.as_bytes().to_vec() })
}
fn oversized_job_log_body() -> String {
    "log line filler\n".repeat(MAX_JOB_LOG_BODY_BYTES / 8)
}

#[test]
fn job_log_truncation_preserves_content_after_invalid_utf8() {
    let mut raw_bytes = b"before \xff after\n".to_vec();
    raw_bytes.resize(MAX_JOB_LOG_BODY_BYTES + 1, b'x');

    let log = JobLog::build("check".to_owned(), raw_bytes, None).unwrap();

    assert!(log.truncated);
    assert!(log.lines.len() >= 2);
    assert_eq!(log.lines[0].text, "before � after");
    assert_eq!(log.lines[1].text.len(), MAX_JOB_LOG_BODY_BYTES - 15);
}

#[test]
fn job_log_osc_string_terminated_by_st_preserves_following_lines() {
    let log =
        JobLog::build("check".to_owned(), b"before\x1b]0;title\x1b\\after\nlater\n".to_vec(), None)
            .unwrap();

    assert!(log.lines.len() >= 2);
    assert_eq!(log.lines[0].text, "beforeafter");
    assert_eq!(log.lines[1].text, "later");
    assert!(log.ansi_stripped);
}

fn needle_heavy_job_log_body(lines: usize) -> String {
    (0..lines).map(|index| format!("needle occurs on line {index}\n")).collect()
}

#[test]
fn explicit_instances_accounts_and_stable_repository_ids_are_isolated() {
    let scopes: Vec<_> = [ProviderKind::GitHub, ProviderKind::GitLab]
        .into_iter()
        .flat_map(|kind| {
            [Deployment::Cloud, Deployment::SelfHosted].into_iter().flat_map(move |deployment| {
                ["1", "2"].into_iter().map(move |account| account_scope(kind, deployment, account))
            })
        })
        .collect();
    assert_eq!(scopes.len(), 8);
    for (index, left) in scopes.iter().enumerate() {
        let repository = identity(left);
        let renamed = repository.renamed_to(RepositoryLocator::parse("renamed/project").unwrap());
        assert!(repository.is_same_repository(&renamed));
        for (other, right) in scopes.iter().enumerate() {
            assert_eq!(left.isolates(right), index != other);
            assert_eq!(repository.is_same_repository(&identity(right)), index == other);
        }
    }
}

#[test]
fn authentication_methods_are_bound_to_provider_and_deployment() {
    let cases = [
        (
            ProviderKind::GitHub,
            Deployment::Cloud,
            &[AuthenticationMethod::PersonalAccessToken, AuthenticationMethod::OAuthDeviceCode][..],
        ),
        (
            ProviderKind::GitLab,
            Deployment::Cloud,
            &[
                AuthenticationMethod::PersonalAccessToken,
                AuthenticationMethod::OAuthAuthorizationCodePkce,
            ][..],
        ),
        (
            ProviderKind::GitHub,
            Deployment::SelfHosted,
            &[AuthenticationMethod::PersonalAccessToken][..],
        ),
        (
            ProviderKind::GitLab,
            Deployment::SelfHosted,
            &[AuthenticationMethod::PersonalAccessToken][..],
        ),
    ];
    assert_eq!(cases.len(), 4);
    for (kind, deployment, expected) in cases {
        let actual = supported_authentication_methods(kind, deployment);
        assert!(!actual.is_empty());
        assert_eq!(actual, expected);
    }
}

#[test]
fn cloud_oauth_grants_follow_authentication_policy() {
    let providers = availability().providers;
    assert_eq!(providers.len(), 2);
    for provider in providers {
        let kind = provider.kind;
        let (method, grant) = match kind {
            ProviderKind::GitHub => {
                (AuthenticationMethod::OAuthDeviceCode, ProviderOAuthGrant::DeviceCode)
            }
            ProviderKind::GitLab => (
                AuthenticationMethod::OAuthAuthorizationCodePkce,
                ProviderOAuthGrant::AuthorizationCodePkce,
            ),
        };
        let methods = supported_authentication_methods(kind, Deployment::Cloud);
        assert!(!methods.is_empty());
        assert!(methods.contains(&method));
        assert_eq!(provider.grant, grant);
        assert_eq!(cloud_oauth_grant(kind), grant);
        assert_eq!(OAuthClientConfig::new(kind, "fixture-client").unwrap().grant(), grant);
        assert!(!supported_authentication_methods(kind, Deployment::SelfHosted).contains(&method));
    }
}

#[test]
fn cloud_capability_sets_match_supported_adapter_operations() {
    let github_scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let gitlab_scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let github = GithubAdapter::new(client(github_scope, ScriptedTransport::new(vec![]))).unwrap();
    let gitlab = GitlabAdapter::new(client(gitlab_scope, ScriptedTransport::new(vec![]))).unwrap();
    let cases = [
        (
            github.capabilities(),
            &[
                Capability::RepositoryDiscovery,
                Capability::ChangeRequestList,
                Capability::ChangeRequestSync,
                Capability::ChangeRequestDetail,
                Capability::ChangeRequestDiff,
                Capability::ForkRelationship,
                Capability::DraftChangeRequest,
                Capability::ReviewSummaries,
                Capability::ReviewThreads,
                Capability::ReviewSubmission,
                Capability::InlineComment,
                Capability::CheckRuns,
                Capability::CommitStatuses,
                Capability::ServerVersionReport,
                Capability::JobLogs,
                Capability::TeamMembership,
                Capability::NativeStacks,
                Capability::ReviewCommentReply,
                Capability::ReviewThreadResolve,
                Capability::ReviewCommentReaction,
                Capability::ReviewCommentEdit,
                Capability::ReviewCommentDelete,
                Capability::ReviewCommentMinimize,
                Capability::ReviewThreadCreate,
                Capability::IssueCommentCreate,
                Capability::ReviewPendingCreate,
                Capability::ReviewPendingSubmit,
                Capability::ReviewDismiss,
            ][..],
        ),
        (
            gitlab.capabilities(),
            &[
                Capability::RepositoryDiscovery,
                Capability::ChangeRequestList,
                Capability::ChangeRequestSync,
                Capability::ChangeRequestDetail,
                Capability::ChangeRequestDiff,
                Capability::ForkRelationship,
                Capability::DraftChangeRequest,
                Capability::ReviewThreads,
                Capability::ReviewSubmission,
                Capability::InlineComment,
                Capability::Approvals,
                Capability::Pipelines,
                Capability::CommitStatuses,
                Capability::ServerVersionReport,
                Capability::JobLogs,
            ][..],
        ),
    ];
    assert_eq!(cases.len(), 2);
    for (actual, expected) in cases {
        assert!(!actual.is_empty());
        assert_eq!(actual.len(), expected.len());
        for capability in expected {
            assert!(actual.supports(*capability));
            assert!(actual.require(*capability).is_ok());
        }
    }
    assert!(!github.capabilities().supports(Capability::Approvals));
    assert!(!gitlab.capabilities().supports(Capability::CheckRuns));
}

#[tokio::test]
async fn cloud_repository_rename_keeps_remote_identity_across_adapter_resolutions() {
    let github_scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let github_transport = ScriptedTransport::new(vec![
        response(github_repository(github_scope.instance())),
        response(json!({
            "id": 42,
            "full_name": "renamed/project",
            "fork": false,
            "default_branch": "main",
            "html_url": "https://github.com/renamed/project"
        })),
    ]);
    let github =
        GithubAdapter::new(client(github_scope.clone(), github_transport.clone())).unwrap();
    let before =
        github.repository(&RepositoryLocator::parse("group/project").unwrap()).await.unwrap();
    let after =
        github.repository(&RepositoryLocator::parse("renamed/project").unwrap()).await.unwrap();
    let github_before = RepositoryIdentity::new(
        github_scope.clone(),
        before.remote_id,
        RepositoryLocator::parse(&before.full_path).unwrap(),
    );
    let github_after = RepositoryIdentity::new(
        github_scope,
        after.remote_id,
        RepositoryLocator::parse(&after.full_path).unwrap(),
    );
    assert!(github_before.is_same_repository(&github_after));
    assert_ne!(github_before.locator(), github_after.locator());
    github_transport.assert_exhausted(2);
    {
        let github_requests = github_transport.requests.lock().unwrap();
        assert_eq!(github_requests.len(), 2);
        assert!(github_requests[0].url().path().ends_with("/repos/group/project"));
        assert!(github_requests[1].url().path().ends_with("/repos/renamed/project"));
    }

    let gitlab_scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let gitlab_transport = ScriptedTransport::new(vec![
        response(json!({
            "id": 42,
            "path_with_namespace": "group/subgroup/project",
            "web_url": "https://gitlab.com/group/subgroup/project"
        })),
        response(json!({
            "id": 42,
            "path_with_namespace": "group/subgroup/renamed",
            "web_url": "https://gitlab.com/group/subgroup/renamed"
        })),
    ]);
    let gitlab =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_transport.clone())).unwrap();
    let before = gitlab
        .repository(&RepositoryLocator::parse("group/subgroup/project").unwrap())
        .await
        .unwrap();
    let after = gitlab
        .repository(&RepositoryLocator::parse("group/subgroup/renamed").unwrap())
        .await
        .unwrap();
    let gitlab_before = RepositoryIdentity::new(
        gitlab_scope.clone(),
        before.remote_id,
        RepositoryLocator::parse(&before.full_path).unwrap(),
    );
    let gitlab_after = RepositoryIdentity::new(
        gitlab_scope,
        after.remote_id,
        RepositoryLocator::parse(&after.full_path).unwrap(),
    );
    assert!(gitlab_before.is_same_repository(&gitlab_after));
    assert_ne!(gitlab_before.locator(), gitlab_after.locator());
    gitlab_transport.assert_exhausted(2);
    let gitlab_requests = gitlab_transport.requests.lock().unwrap();
    assert_eq!(gitlab_requests.len(), 2);
    assert!(gitlab_requests[0].url().path().ends_with("/projects/group%2Fsubgroup%2Fproject"));
    assert!(gitlab_requests[1].url().path().ends_with("/projects/group%2Fsubgroup%2Frenamed"));
}

#[tokio::test]
async fn ghes_repository_rename_preserves_id_and_fork_parent() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let web = scope.instance().web_origin().canonical();
    let transport = ScriptedTransport::new(vec![
        response(json!({"id":42,"full_name":"group/project","fork":true,
            "parent":{"id":11,"full_name":"upstream/project"},
            "html_url":format!("{web}/group/project")})),
        response(json!({"id":42,"full_name":"renamed/project","fork":true,
            "parent":{"id":11,"full_name":"upstream/project"},
            "html_url":format!("{web}/renamed/project")})),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let before =
        adapter.repository(&RepositoryLocator::parse("group/project").unwrap()).await.unwrap();
    let after =
        adapter.repository(&RepositoryLocator::parse("renamed/project").unwrap()).await.unwrap();
    assert_eq!(before.remote_id, after.remote_id);
    assert!(before.is_fork && after.is_fork);
    assert_eq!(before.upstream, after.upstream);
    let old_identity = RepositoryIdentity::new(
        scope.clone(),
        before.remote_id,
        RepositoryLocator::parse(&before.full_path).unwrap(),
    );
    let new_identity = RepositoryIdentity::new(
        scope,
        after.remote_id,
        RepositoryLocator::parse(&after.full_path).unwrap(),
    );
    assert!(old_identity.is_same_repository(&new_identity));
    assert_ne!(old_identity.locator(), new_identity.locator());
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].url().path(), "/api/v3/repos/group/project");
    assert_eq!(requests[1].url().path(), "/api/v3/repos/renamed/project");
}

#[test]
fn credential_debug_and_authorization_never_cross_instance_boundaries() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let token = ApiToken::new(SECRET).unwrap();
    assert!(!format!("{token:?} {token}").contains(SECRET));
    let bound = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        token,
    )
    .unwrap();
    assert!(!format!("{bound:?}").contains(SECRET));
    let accepted = Url::parse("https://gitlab.test:8443/forge/api/v4/projects/42").unwrap();
    let (_, value) = bound.authorize(&accepted).unwrap();
    assert!(value.is_sensitive());
    let rejected = [
        "https://other.test:8443/forge/api/v4/projects/42",
        "http://gitlab.test:8443/forge/api/v4/projects/42",
        "https://gitlab.test/forge/api/v4/projects/42",
        "https://gitlab.test:8443/another/projects/42",
    ];
    assert!(rejected.len() > 1);
    for url in rejected {
        assert!(bound.authorize(&Url::parse(url).unwrap()).is_err());
    }
}

#[test]
fn encoded_nested_namespaces_preserve_api_prefix_and_reject_traversal() {
    let origin = InstanceOrigin::parse("https://gitlab.test:8443/forge/api/v4/").unwrap();
    let url = origin.resolve(&["projects", "group/subgroup/project"], &[]).unwrap();
    assert_eq!(url.path(), "/forge/api/v4/projects/group%2Fsubgroup%2Fproject");
    let invalid = [
        "http://gitlab.test",
        "https://user:token@gitlab.test",
        "https://gitlab.test/api?secret=x",
        "https://gitlab.test/api#anchor",
    ];
    assert!(invalid.len() > 1);
    for origin in invalid {
        assert!(InstanceOrigin::parse(origin).is_err());
    }
    assert!(origin.resolve(&["..", "outside"], &[]).is_err());
    assert!(origin.resolve(&["project\\outside"], &[]).is_err());
}

#[test]
fn pagination_rejects_cross_origin_duplicate_and_malformed_next_links() {
    let origin = InstanceOrigin::parse("https://gitlab.test/api/v4").unwrap();
    let cases = [
        "<https://evil.test/api/v4/projects?page=2>; rel=\"next\"",
        "not-a-link; rel=\"next\"",
        "<https://gitlab.test/api/v4/projects?page=2>; rel=\"next\", <https://gitlab.test/api/v4/projects?page=3>; rel=\"next\"",
    ];
    assert!(cases.len() > 1);
    for value in cases {
        let mut headers = HeaderMap::new();
        headers.insert("link", HeaderValue::from_str(value).unwrap());
        assert!(next_page(&headers, &origin).is_err());
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        "link",
        HeaderValue::from_static("<https://gitlab.test/api/v4/projects?page=2>; rel=\"next\""),
    );
    assert_eq!(next_page(&headers, &origin).unwrap().unwrap().query(), Some("page=2"));
}

#[test]
fn pagination_rejects_duplicate_relation_parameters() {
    let origin = InstanceOrigin::parse("https://gitlab.test/api/v4").unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        "link",
        HeaderValue::from_static(
            "<https://gitlab.test/api/v4/projects?page=2>; rel=\"next\"; rel=\"prev\"",
        ),
    );

    assert!(next_page(&headers, &origin).is_err());
}

#[test]
fn pagination_accepts_commas_inside_quoted_link_parameters() {
    let origin = InstanceOrigin::parse("https://gitlab.test/api/v4").unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("link", HeaderValue::from_static(QUOTED_TITLE_NEXT_LINK));

    assert_eq!(
        next_page(&headers, &origin).unwrap(),
        Some(Url::parse("https://gitlab.test/api/v4/projects?page=2").unwrap())
    );
}

#[test]
fn permission_rate_limit_and_connection_diagnostics_are_distinct() {
    let cases = [
        (401, ConnectionFailure::Authentication),
        (403, ConnectionFailure::Authorization),
        (407, ConnectionFailure::ProxyAuthentication),
        (429, ConnectionFailure::RateLimited),
        (502, ConnectionFailure::ServerUnavailable),
        (302, ConnectionFailure::Redirect),
        (301, ConnectionFailure::Moved),
        (308, ConnectionFailure::Moved),
        (404, ConnectionFailure::NotFound),
        (409, ConnectionFailure::Protocol),
    ];
    assert!(cases.len() > 1);
    for (status, expected) in cases {
        assert_eq!(
            classify_status(StatusCode::from_u16(status).unwrap(), &HeaderMap::new()),
            Some(expected)
        );
    }
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
    headers.insert("retry-after", HeaderValue::from_static("30"));
    assert_eq!(
        classify_status(StatusCode::FORBIDDEN, &headers),
        Some(ConnectionFailure::RateLimited)
    );
    let rate = RateLimit::from_headers(&headers).unwrap();
    assert!(rate.exhausted());
    let mut malformed = HeaderMap::new();
    malformed.insert("x-ratelimit-remaining", HeaderValue::from_static("not-a-number"));
    assert_eq!(
        classify_status(StatusCode::FORBIDDEN, &malformed),
        Some(ConnectionFailure::Authorization),
        "a malformed budget header must not be read as an exhausted budget"
    );
    let cases = [
        ("certificate has expired", ConnectionFailure::Trust),
        ("dns lookup failed", ConnectionFailure::Dns),
        ("proxy tunnel refused", ConnectionFailure::Proxy),
        ("timeout", ConnectionFailure::Timeout),
        ("connection closed before message completed", ConnectionFailure::Unclassified),
    ];
    assert!(cases.len() > 1);
    for (chain, expected) in cases {
        assert_eq!(
            classify_transport(&ErrorSignature { chain: chain.into(), ..Default::default() }),
            expected
        );
    }
}

#[test]
fn malformed_rate_limit_headers_preserve_numeric_header_errors() {
    let cases = ["x-ratelimit-limit", "x-ratelimit-remaining", "x-ratelimit-reset"];
    assert!(cases.len() >= 3);
    for name in cases {
        let mut headers = HeaderMap::new();
        headers.insert(name, HeaderValue::from_static("invalid"));
        match RateLimit::from_headers(&headers) {
            Err(Error::Validation { reason }) => {
                assert_eq!(reason, "provider numeric header is malformed", "{name}");
            }
            result => panic!("unexpected result for {name}: {result:?}"),
        }
    }
}

#[test]
fn a_structural_timeout_outranks_a_text_marker_carried_by_the_request_url() {
    let signature = ErrorSignature {
        timeout: true,
        chain: "error sending request for url (https://tls-host.example.com/repos/42)"
            .to_ascii_lowercase(),
        ..Default::default()
    };
    assert_eq!(
        classify_transport(&signature),
        ConnectionFailure::Timeout,
        "a timed-out send must classify as Timeout even when the URL contains a trust marker"
    );
}

#[test]
fn text_markers_never_prove_a_request_was_not_sent() {
    let markers = [
        ("tlsv1 alert internal error", ConnectionFailure::Trust),
        ("certificate verify failed", ConnectionFailure::Trust),
        ("proxy tunnel", ConnectionFailure::Proxy),
        ("dns lookup", ConnectionFailure::Dns),
    ];
    for (chain, expected_failure) in markers {
        let signature = ErrorSignature { chain: chain.to_string(), ..Default::default() };
        assert_eq!(classify_transport(&signature), expected_failure);
        assert_eq!(signature.delivery(false), WriteDelivery::Unconfirmed);
        assert_eq!(signature.delivery(true), WriteDelivery::Unconfirmed);
    }
    let connect = ErrorSignature { connect: true, ..Default::default() };
    assert_eq!(connect.delivery(false), WriteDelivery::NeverSent);
    assert_eq!(connect.delivery(true), WriteDelivery::Unconfirmed);
}

#[tokio::test]
async fn a_mid_flight_failure_is_not_classified_from_the_request_url() {
    use std::io::Read;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut request_bytes = [0u8; 1024];
            let _ = stream.read(&mut request_bytes);
            drop(stream);
        }
    });
    let url = format!("http://{addr}/repos/acme/dns-tls-tools/issues");
    let error = reqwest::Client::new()
        .get(&url)
        .send()
        .await
        .expect_err("a socket closed before any response must fail the request");
    let signature = ErrorSignature::from_transport_error(&error);
    assert!(!signature.timeout, "no timeout occurred: {signature:?}");
    assert!(!signature.connect, "the connection was already established: {signature:?}");
    assert!(!signature.decode, "no response body was ever read: {signature:?}");
    assert!(!signature.redirect, "no redirect was issued: {signature:?}");
    assert!(
        !signature.chain.contains("dns") && !signature.chain.contains("tls"),
        "the classifier chain must never carry request-url text: {}",
        signature.chain
    );
    assert_eq!(
        classify_transport(&signature),
        ConnectionFailure::Unclassified,
        "a mid-flight failure must not be classified from marker text embedded in the request url"
    );
}

#[test]
fn an_oversized_diagnostic_segment_is_truncated_not_dropped() {
    const MARKER: &str = "connect_proxy tunnel refused";
    let filler = "x".repeat(MAX_DIAGNOSTIC_CHAIN_BYTES);
    let oversized = format!("{MARKER} {filler}");
    let chain = build_diagnostic_chain(std::iter::once(oversized.as_str()));
    assert!(
        chain.len() <= MAX_DIAGNOSTIC_CHAIN_BYTES,
        "a truncated chain must still respect the byte cap, got {} bytes",
        chain.len()
    );
    assert!(
        chain.starts_with(MARKER),
        "an oversized segment must be truncated, not dropped: {chain}"
    );
    assert_eq!(
        classify_transport(&ErrorSignature { chain: chain.clone(), ..Default::default() }),
        ConnectionFailure::Proxy,
        "the surviving prefix must still carry its classification marker"
    );
}

#[test]
fn timestamps_reject_impossible_calendar_dates() {
    assert_eq!(
        Timestamp::parse("2024-02-29T00:00:00Z", "fixture").unwrap().epoch_seconds(),
        1709164800
    );
    let invalid = ["2025-02-29T00:00:00Z", "2026-04-31T00:00:00Z", "2026-01-01T24:00:00Z"];
    assert!(invalid.len() > 1);
    for date in invalid {
        assert!(Timestamp::parse(date, "fixture").is_err());
    }
}

#[tokio::test]
async fn github_cloud_and_enterprise_mapping_preserve_forks_heads_and_permissions() {
    for deployment in [Deployment::Cloud, Deployment::SelfHosted] {
        let scope = account_scope(ProviderKind::GitHub, deployment, "1");
        let instance = scope.instance();
        let transport = ScriptedTransport::new(vec![
            response(github_repository(instance)),
            response(json!([github_pull(instance)])),
        ]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let page =
            adapter.list_change_requests(&identity(&scope), PageCursor::First).await.unwrap();
        assert_eq!(page.items.len(), 1);
        let pull = &page.items[0];
        assert!(pull.from_fork);
        assert!(pull.draft);
        assert_eq!(pull.head_oid, HEAD);
        assert_eq!(pull.number, 7);
        let repository = github::parse_repository(&github_repository(instance), instance).unwrap();
        assert!(repository.permissions.read);
        assert!(!repository.permissions.write);
        transport.assert_exhausted(2);
        let requests = transport.requests.lock().unwrap();
        assert!(requests.iter().all(|request| instance.origin().contains(request.url())));
    }
}

#[tokio::test]
async fn github_files_follow_canonical_repository_id_links_without_relaxing_scope() {
    let mut checked = 0;
    for deployment in [Deployment::Cloud, Deployment::SelfHosted] {
        for linked_id in [42, 43] {
            checked += 1;
            let scope = account_scope(ProviderKind::GitHub, deployment, "1");
            let file =
                |path| json!({"filename":path,"status":"modified","additions":1,"deletions":0});
            let mut first = response(json!([file("first.rs")])).unwrap();
            let linked_path = match deployment {
                Deployment::Cloud => format!("/repositories/{linked_id}/pulls/7/files"),
                Deployment::SelfHosted if linked_id == 42 => {
                    "/repos/group/project/pulls/7/files".to_owned()
                }
                Deployment::SelfHosted => "/repos/group/other/pulls/7/files".to_owned(),
            };
            first.headers.insert(
                "link",
                HeaderValue::from_str(&format!(
                    "<{}{linked_path}?per_page=100&page=2>; rel=\"next\"",
                    scope.instance().origin().canonical(),
                ))
                .unwrap(),
            );
            let mut replies = vec![response(github_repository(scope.instance())), Ok(first)];
            let (repository_lookups_after_first_page, second_page_index) = match deployment {
                Deployment::Cloud => (0, 2),
                Deployment::SelfHosted => (1, 3),
            };
            if linked_id == 42 {
                for _ in 0..repository_lookups_after_first_page {
                    replies.push(response(github_repository(scope.instance())));
                }
                replies.push(response(json!([file("second.rs")])));
            }
            let transport = ScriptedTransport::new(replies);
            let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
            let first = adapter.changed_files(&identity(&scope), 7, PageCursor::First).await;
            if linked_id == 43 {
                assert!(first.is_err());
                transport.assert_exhausted(2);
                continue;
            }
            let first = first.unwrap();
            assert_eq!(first.items.len(), 1);
            let second =
                adapter.changed_files(&identity(&scope), 7, first.cursor().unwrap()).await.unwrap();
            assert_eq!(second.items.len(), 1);
            assert!(second.next.is_none());
            let paths: Vec<_> =
                first.items.iter().chain(&second.items).map(|file| file.path.as_str()).collect();
            assert_eq!(paths, ["first.rs", "second.rs"]);
            transport.assert_exhausted(second_page_index + 1);
            let requests = transport.requests.lock().unwrap();
            for index in [1, second_page_index] {
                assert!(requests[index].url().path().ends_with(&linked_path));
            }
            assert!(
                requests[second_page_index]
                    .url()
                    .query_pairs()
                    .any(|(key, value)| key == "page" && value == "2")
            );
        }
    }
    assert_eq!(checked, 4);
}

#[tokio::test]
async fn github_changed_locator_identity_is_rejected_before_id_scoped_requests() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let mut changed = github_repository(scope.instance());
    changed["id"] = json!(43);
    let transport = ScriptedTransport::new(vec![response(changed)]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(adapter.changed_files(&identity(&scope), 7, PageCursor::First).await.is_err());
    transport.assert_exhausted(1);
    assert!(transport.requests.lock().unwrap()[0].url().path().ends_with("/repos/group/project"));
}

#[tokio::test]
async fn reopened_github_changed_files_revalidate_the_page_validator() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "reopened-files");
    let file = json!({"filename":"first.rs","status":"modified","additions":1,"deletions":0});
    let mut first = response(json!([file])).unwrap();
    first.headers.insert("etag", HeaderValue::from_static("\"files-v1\""));
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        Ok(first),
        response_with(StatusCode::NOT_MODIFIED, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    let first = adapter.changed_files(&repository, 7, PageCursor::First).await.unwrap();
    let reopened = adapter.changed_files(&repository, 7, PageCursor::First).await.unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(reopened.items.len(), 1);
    assert_eq!(first.items[0].path, reopened.items[0].path);
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert!(requests[0].url().path().ends_with("/repos/group/project"));
    assert!(requests[1].url().path().ends_with("/repositories/42/pulls/7/files"));
    assert_eq!(requests[2].headers().get("if-none-match").unwrap(), "\"files-v1\"");
}

#[tokio::test]
async fn recreated_enterprise_repository_is_rejected_before_cached_file_path_is_used() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "recreated-files");
    let mut recreated = github_repository(scope.instance());
    recreated["id"] = json!(43);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!([])),
        response(recreated),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    assert!(adapter.changed_files(&repository, 7, PageCursor::First).await.is_ok());
    assert!(adapter.changed_files(&repository, 7, PageCursor::First).await.is_err());
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert!(requests[0].url().path().ends_with("/repos/group/project"));
    assert!(requests[1].url().path().ends_with("/repos/group/project/pulls/7/files"));
    assert!(requests[2].url().path().ends_with("/repos/group/project"));
}

#[tokio::test]
async fn renamed_enterprise_repository_uses_the_new_verified_file_path() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "renamed-files");
    let mut renamed = github_repository(scope.instance());
    renamed["full_name"] = json!("group/renamed");
    renamed["html_url"] =
        json!(format!("{}/group/renamed", scope.instance().web_origin().canonical()));
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!([])),
        response(renamed),
        response(json!([])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    assert!(adapter.changed_files(&repository, 7, PageCursor::First).await.is_ok());
    assert!(adapter.changed_files(&repository, 7, PageCursor::First).await.is_ok());
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert!(requests[1].url().path().ends_with("/repos/group/project/pulls/7/files"));
    assert!(requests[3].url().path().ends_with("/repos/group/renamed/pulls/7/files"));
}

#[tokio::test]
async fn gitlab_cloud_and_self_managed_use_project_id_and_local_mr_iid() {
    for deployment in [Deployment::Cloud, Deployment::SelfHosted] {
        let scope = account_scope(ProviderKind::GitLab, deployment, "1");
        let transport = ScriptedTransport::new(vec![response(gitlab_merge(scope.instance()))]);
        let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let merge = adapter.change_request(&identity(&scope), 7).await.unwrap();
        assert_eq!(merge.id, "900");
        assert_eq!(merge.number, 7);
        assert!(merge.from_fork);
        assert_eq!(merge.base_oid.as_deref(), Some(BASE));
        transport.assert_exhausted(1);
        let requests = transport.requests.lock().unwrap();
        assert!(requests[0].url().path().ends_with("/projects/42/merge_requests/7"));
    }
}

#[tokio::test]
async fn foreign_account_repository_is_rejected_before_transport_is_called() {
    let transport = ScriptedTransport::new(Vec::new());
    let own = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let foreign = account_scope(ProviderKind::GitLab, Deployment::Cloud, "2");
    assert_ne!(own, foreign);
    let adapter = GitlabAdapter::new(client(own, transport.clone())).unwrap();
    assert!(adapter.change_request(&identity(&foreign), 7).await.is_err());
    assert_eq!(transport.requests.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn github_review_head_changes_prevent_submission() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance())),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let draft = ReviewDraft {
        body: "review".into(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(BASE.into()),
        comments: Vec::new(),
    };
    assert!(adapter.submit_review(&identity(&scope), 7, BASE, draft).await.is_err());
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert!(requests.iter().all(|request| request.method() == Method::GET));
}

#[tokio::test]
async fn github_review_submission_is_pinned_to_the_inspected_head() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance())),
        response(github_review()),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let draft = ReviewDraft {
        body: "review".into(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(HEAD.into()),
        comments: vec![DraftComment {
            path: "src/main.rs".into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 7,
            body: "note".into(),
        }],
    };
    let result = adapter.submit_review(&identity(&scope), 7, HEAD, draft).await.unwrap();
    assert!(matches!(result, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    let request = &requests[2];
    assert_eq!(request.method(), Method::POST);
    assert_eq!(request.url().path(), "/repositories/42/pulls/7/reviews");
    let payload: Value =
        serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["commit_id"], HEAD);
    assert_eq!(payload["comments"][0]["line"], 7);
    assert_eq!(payload["comments"][0]["side"], "RIGHT");
}

#[tokio::test]
async fn ghes_fork_pr_diff_review_checks_and_submission_use_documented_paths() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let repository = github_repository(scope.instance());
    let pull = github_pull(scope.instance());
    let transport = ScriptedTransport::new(vec![
        response(repository.clone()),
        response(json!([pull.clone()])),
        response(repository.clone()),
        response(pull.clone()),
        response(repository.clone()),
        response(
            json!([{"filename":"src/main.rs","status":"modified","additions":1,"deletions":1,"patch":"@@ -1 +1 @@\n-old\n+new"}]),
        ),
        response(repository.clone()),
        response(json!([github_review()])),
        response(repository.clone()),
        response(
            json!({"total_count":1,"check_runs":[{"id":51,"name":"build","head_sha":HEAD,"status":"completed","conclusion":"success"}]}),
        ),
        response(repository.clone()),
        response(pull),
        response(repository),
        response(github_review()),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let identity = identity(&scope);
    let listed = adapter.list_change_requests(&identity, PageCursor::First).await.unwrap();
    assert_eq!(listed.items.len(), 1);
    assert!(listed.items[0].from_fork);
    assert!(listed.items[0].draft);
    assert_eq!(adapter.change_request(&identity, 7).await.unwrap().head_oid, HEAD);
    assert_eq!(
        adapter.changed_files(&identity, 7, PageCursor::First).await.unwrap().items.len(),
        1
    );
    assert_eq!(adapter.reviews(&identity, 7, PageCursor::First).await.unwrap().items.len(), 1);
    let checks = adapter.check_runs(&identity, HEAD, PageCursor::First).await.unwrap().page;
    assert_eq!(checks.items.len(), 1);
    assert_eq!(checks.items[0].head_oid, HEAD);
    let draft = ReviewDraft {
        body: "review".into(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(HEAD.into()),
        comments: vec![DraftComment {
            path: "src/main.rs".into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 1,
            body: "note".into(),
        }],
    };
    assert!(matches!(
        adapter.submit_review(&identity, 7, HEAD, draft).await.unwrap(),
        WriteOutcome::Confirmed(_)
    ));
    transport.assert_exhausted(14);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 14);
    for index in [1, 3, 5, 7, 11, 13] {
        assert!(
            requests[index].url().path().starts_with("/api/v3/repos/group/project/pulls/7")
                || requests[index].url().path() == "/api/v3/repos/group/project/pulls"
        );
    }
    assert_eq!(
        requests[9].url().path(),
        format!("/api/v3/repos/group/project/commits/{HEAD}/check-runs")
    );
    assert_eq!(requests[13].method(), Method::POST);
    assert_eq!(requests[13].url().path(), "/api/v3/repos/group/project/pulls/7/reviews");
    let payload: Value =
        serde_json::from_slice(requests[13].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["commit_id"], HEAD);
}

#[tokio::test]
async fn ghes_rejects_mismatched_origins_and_unavailable_native_stacks_before_io() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let mismatched = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::SelfHosted,
        InstanceOrigin::parse("https://enterprise.test:8443/other/api/v3").unwrap(),
        scope.instance().web_origin().clone(),
    );
    let transport = ScriptedTransport::new(vec![]);
    let mismatched_scope = AccountScope::new(mismatched, AccountId::new("1").unwrap());
    assert!(GithubAdapter::new(client(mismatched_scope, transport.clone())).is_err());
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(
        adapter
            .capabilities_for_version(&ServerVersion::SelfHosted { release: "3.20.0".into() })
            .is_err()
    );
    assert!(
        adapter
            .capabilities_for_version(&ServerVersion::SelfHosted { release: "3.22.0".into() })
            .is_err()
    );
    assert!(
        adapter
            .capabilities_for_version(&ServerVersion::SelfHosted { release: "3.21.1".into() })
            .is_ok()
    );
    assert!(!adapter.capabilities().supports(Capability::NativeStacks));
    assert!(matches!(
        adapter.list_stacks(&identity(&scope), PageCursor::First).await.unwrap(),
        CapabilityOutcome::Unavailable { capability: Capability::NativeStacks, .. }
    ));
    assert!(adapter.create_stack(&identity(&scope), &[7]).await.is_err());
    assert_eq!(transport.requests.lock().unwrap().len(), 0);
}

#[test]
fn ghes_and_cloud_accounts_keep_credentials_bound_to_their_own_api_origins() {
    let cloud = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let private = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    assert!(cloud.isolates(&private));
    let cloud_credential = BoundCredential::new(
        cloud.clone(),
        cloud.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new("cloud-fixture-token").unwrap(),
    )
    .unwrap();
    let private_credential = BoundCredential::new(
        private.clone(),
        private.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new("private-fixture-token").unwrap(),
    )
    .unwrap();
    let cloud_url = cloud.instance().origin().resolve(&["user"], &[]).unwrap();
    let private_url = private.instance().origin().resolve(&["user"], &[]).unwrap();
    assert!(cloud_credential.authorize(&cloud_url).is_ok());
    assert!(private_credential.authorize(&private_url).is_ok());
    assert!(cloud_credential.authorize(&private_url).is_err());
    assert!(private_credential.authorize(&cloud_url).is_err());
}

#[tokio::test]
async fn ghes_refuses_a_next_link_that_changes_fixed_query_before_following_it() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response_with(
            StatusCode::OK,
            &[(
                "link",
                "<https://enterprise.test:8443/api/v3/repos/group/project/pulls?per_page=1&page=2>; rel=\"next\"",
            )],
        ),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(adapter.list_change_requests(&identity(&scope), PageCursor::First).await.is_err());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_never_sent_write_is_a_definite_error_not_uncertain() {
    let transport = ScriptedTransport::new(vec![Err(TransportFault::with_delivery(
        ConnectionFailure::Trust,
        WriteDelivery::NeverSent,
    ))]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(matches!(
        client
            .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
            .await,
        Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn answered_write_errors_carry_post_send_phase() {
    let statuses = [StatusCode::BAD_REQUEST, StatusCode::REQUEST_TIMEOUT];
    for status in statuses {
        let transport = ScriptedTransport::new(vec![response_with(status, &[])]);
        let client =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let outcome = client
            .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
            .await;
        assert!(matches!(outcome, Err(Error::Dispatch { phase: DispatchPhase::PostSend, .. })));
        transport.assert_exhausted(1);
    }
}

#[tokio::test]
async fn a_rate_limited_write_is_retried_then_surfaces_a_definite_error() {
    let sends = (MAX_CALL_DEADLINE_SECONDS / MIN_RATE_LIMIT_COOLOFF_SECONDS) as usize;
    assert!(sends > 1, "a 429 that the server refused before processing must be retried");
    let replies: Vec<TransportResult> = (0..sends)
        .map(|_| response_with(StatusCode::TOO_MANY_REQUESTS, &[("retry-after", "5")]))
        .collect();
    assert_eq!(replies.len(), sends);
    let transport = ScriptedTransport::new(replies);
    let clock = RetryTestClock::new();
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone())
            .with_retry_environment(
                Arc::new(RateLimitLedger::new().unwrap()),
                clock.clone(),
                Arc::new(AdvancingSleeper { clock: clock.clone() }),
                Arc::new(ZeroJitter),
            );
    let outcome = client
        .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
        .await;
    assert!(outcome.is_err(), "a refused write must be definite, never uncertain");
    transport.assert_exhausted(sends);
}

#[tokio::test]
async fn a_write_refused_before_it_left_the_client_is_retried() {
    let transport = ScriptedTransport::new(vec![
        Err(TransportFault::with_delivery(ConnectionFailure::Routing, WriteDelivery::NeverSent)),
        response(json!({"id": 1})),
    ]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone())
            .with_retry_environment(
                Arc::new(RateLimitLedger::new().unwrap()),
                RetryTestClock::new(),
                Arc::new(StillSleeper),
                Arc::new(ZeroJitter),
            );
    let outcome = client
        .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
        .await
        .unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_timeout_after_connect_failures_stops_the_write_uncertain_without_a_repeat() {
    let never_sent = (2..MAX_RETRY_ATTEMPTS).map(|_| {
        Err(TransportFault::with_delivery(ConnectionFailure::Routing, WriteDelivery::NeverSent))
    });
    let replies: Vec<TransportResult> = never_sent
        .chain(std::iter::once(Err(TransportFault::new(ConnectionFailure::Timeout))))
        .collect();
    let expected_calls = replies.len();
    assert!(expected_calls > 1);
    let transport = ScriptedTransport::new(replies);
    let client = client(
        account_scope(ProviderKind::GitLab, Deployment::Cloud, "retry-delivery"),
        transport.clone(),
    )
    .with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        RetryTestClock::new(),
        Arc::new(StillSleeper),
        Arc::new(ZeroJitter),
    );
    let outcome = client
        .put(&["projects", "42", "merge_requests", "7"], json!({"target_branch":"main"}))
        .await;
    assert!(matches!(outcome, Ok(WriteOutcome::Uncertain { .. })));
    transport.assert_exhausted(expected_calls);
}

#[tokio::test]
async fn a_timeout_after_a_rate_limit_refusal_stops_the_write_uncertain_without_a_repeat() {
    let transport = ScriptedTransport::new(vec![
        response_with(StatusCode::TOO_MANY_REQUESTS, &[]),
        Err(TransportFault::new(ConnectionFailure::Timeout)),
    ]);
    let clock = RetryTestClock::new();
    let client = client(
        account_scope(ProviderKind::GitLab, Deployment::Cloud, "retry-refusal"),
        transport.clone(),
    )
    .with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock.clone(),
        Arc::new(AdvancingSleeper { clock: clock.clone() }),
        Arc::new(ZeroJitter),
    );
    let outcome = client
        .put(&["projects", "42", "merge_requests", "7"], json!({"target_branch":"main"}))
        .await;
    assert!(matches!(outcome, Ok(WriteOutcome::Uncertain { .. })));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_write_that_was_sent_without_a_conclusive_answer_is_uncertain_and_never_repeated() {
    let cases: Vec<(&str, TransportResult)> = vec![
        (
            "timed out after the request was sent",
            Err(TransportFault::new(ConnectionFailure::Timeout)),
        ),
        ("answered with an inconclusive server error", response_with(StatusCode::BAD_GATEWAY, &[])),
        (
            "failed with an unclassified transport error",
            Err(TransportFault::new(ConnectionFailure::Unclassified)),
        ),
        (
            "was answered 503 with a Retry-After the caller cannot safely repeat",
            response_with(StatusCode::SERVICE_UNAVAILABLE, &[("retry-after", "30")]),
        ),
    ];
    let mut labels: Vec<&str> = cases.iter().map(|(label, _)| *label).collect();
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels.len(), cases.len(), "the uncertain-write table repeats a case");
    assert!(!cases.is_empty(), "the uncertain-write table is empty");
    for (label, reply) in cases {
        let transport = ScriptedTransport::new(vec![reply]);
        let client =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone())
                .with_retry_environment(
                    Arc::new(RateLimitLedger::new().unwrap()),
                    RetryTestClock::new(),
                    Arc::new(StillSleeper),
                    Arc::new(ZeroJitter),
                );
        let outcome = client
            .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
            .await;
        assert!(
            matches!(outcome, Ok(WriteOutcome::Uncertain { .. })),
            "a write that {label} must be uncertain, got {outcome:?}"
        );
        transport.assert_exhausted(1);
    }
}

#[tokio::test]
async fn malformed_successful_write_response_is_uncertain() {
    let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
        status: StatusCode::CREATED,
        headers: HeaderMap::new(),
        body: b"not JSON".to_vec(),
    })]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(matches!(
        client
            .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
            .await
            .unwrap(),
        WriteOutcome::Uncertain { .. }
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_successful_write_surfaces_a_post_commit_ledger_fault_without_becoming_uncertain() {
    let transport = ScriptedTransport::new(vec![response_with(StatusCode::CREATED, &[])]);
    let clock = SteppingClock::new(vec![RETRY_NOW_SECONDS; PRE_SEND_CLOCK_READS]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone())
            .with_retry_environment(
                Arc::new(RateLimitLedger::new().unwrap()),
                clock,
                Arc::new(StillSleeper),
                Arc::new(ZeroJitter),
            );
    let outcome = client
        .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
        .await
        .unwrap();
    match outcome {
        WriteOutcome::ConfirmedWithFault { fault, .. } => {
            assert_eq!(
                fault,
                Error::Validation { reason: STEPPING_CLOCK_EXHAUSTED.to_owned() }.to_string()
            );
        }
        other => panic!("a delivered write must still surface as successful, got {other:?}"),
    }
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_successful_read_surfaces_a_post_commit_ledger_fault_as_an_error() {
    let transport = ScriptedTransport::new(vec![response_with(StatusCode::OK, &[])]);
    let clock = SteppingClock::new(vec![RETRY_NOW_SECONDS; PRE_SEND_CLOCK_READS]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone())
            .with_retry_environment(
                Arc::new(RateLimitLedger::new().unwrap()),
                clock,
                Arc::new(StillSleeper),
                Arc::new(ZeroJitter),
            );
    let outcome = client.get(&["projects", "42"]).await;
    match outcome {
        Err(Error::Provider { provider, detail }) => {
            assert_eq!(provider, ProviderKind::GitLab.label());
            assert!(
                detail.contains(
                    &Error::Validation { reason: STEPPING_CLOCK_EXHAUSTED.to_owned() }.to_string()
                ),
                "the read error must carry the ledger fault, got {detail}"
            );
        }
        other => panic!(
            "a 200 read with an unrecordable ledger fault must surface as an error \
             instead of being swallowed, got {other:?}"
        ),
    }
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn next_page_cannot_change_endpoints_or_exfiltrate_credentials() {
    let mut first = response(json!([])).unwrap();
    first.headers.insert(
        "link",
        HeaderValue::from_static("<https://evil.test/projects?page=2>; rel=\"next\""),
    );
    let transport = ScriptedTransport::new(vec![Ok(first)]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(client.page(&["projects"], &[], PageCursor::First).await.is_err());
    assert!(
        client
            .page(
                &["projects"],
                &[],
                PageCursor::Next(Url::parse("https://gitlab.com/api/v4/user").unwrap())
            )
            .await
            .is_err()
    );
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn unavailable_approval_endpoint_is_an_explicit_capability_outcome() {
    let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
        status: StatusCode::NOT_FOUND,
        headers: HeaderMap::new(),
        body: Vec::new(),
    })]);
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.approvals(&identity(&scope), 7).await.unwrap(),
        CapabilityOutcome::Unavailable { capability: Capability::Approvals, .. }
    ));
    transport.assert_exhausted(1);
}

fn gitlab_ce_approval() -> Value {
    serde_json::from_str(include_str!("fixtures/gitlab/approval_ce.json")).unwrap()
}

#[test]
fn gitlab_ce_approval_omits_enterprise_requirement_count() {
    let approval = gitlab::parse_approvals(&gitlab_ce_approval()).unwrap();
    assert_eq!(approval.required, None);
    assert_eq!(approval.granted, 1);
    assert_eq!(approval.approvers.len(), 1);
    assert_eq!(approval.approvers[0].username, "root");
    assert_eq!(approval.approvers[0].approved_at, None);
    assert!(approval.approved);

    let mut enterprise = gitlab_ce_approval();
    enterprise["approvals_required"] = json!(2);
    assert_eq!(gitlab::parse_approvals(&enterprise).unwrap().required, Some(2));
    enterprise["approvals_required"] = json!("invalid");
    assert!(gitlab::parse_approvals(&enterprise).is_err());
}

#[tokio::test]
async fn gitlab_ce_approval_submission_confirms_without_enterprise_fields() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let mut approval = gitlab_ce_approval();
    approval.as_object_mut().unwrap().remove("approved");
    let transport = ScriptedTransport::new(vec![response(approval)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.approve(&identity(&scope), 7, HEAD).await.unwrap(),
        WriteOutcome::Confirmed(_)
    ));
    transport.assert_exhausted(1);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[0].method(), Method::POST);
    assert_eq!(requests[0].url().path(), "/forge/api/v4/projects/42/merge_requests/7/approve");
}

#[tokio::test]
async fn gitlab_approval_requires_the_authenticated_approver_in_response() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let mut approval = gitlab_ce_approval();
    approval["approved_by"][0]["user"]["id"] = json!(2);
    let transport = ScriptedTransport::new(vec![response(approval)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.approve(&identity(&scope), 7, HEAD).await.unwrap(),
        WriteOutcome::Uncertain { .. }
    ));
    transport.assert_exhausted(1);
}

#[test]
fn gitlab_discussions_preserve_diff_version_and_resolution() {
    let value = json!({"id":"discussion","notes":[note()]});
    let thread = gitlab::parse_discussion(&value).unwrap();
    assert_eq!(thread.comments.len(), 1);
    assert!(!thread.resolved);
    assert_eq!(thread.anchor.unwrap().commit_oid.as_deref(), Some(HEAD));
    let mut resolved = value;
    resolved["notes"][0]["resolved"] = json!(true);
    assert!(gitlab::parse_discussion(&resolved).unwrap().resolved);
    assert!(gitlab::parse_discussion(&json!({"id":"empty","notes":[]})).is_err());
}

#[test]
fn provider_checks_reject_stale_heads_and_preserve_native_states() {
    let github =
        json!({"id":1,"name":"tests","head_sha":HEAD,"status":"completed","conclusion":"success"});
    let check = github::parse_check(&github, HEAD).unwrap();
    assert!(check.is_fresh_for(HEAD));
    assert_eq!(check.conclusion, Some(CheckConclusion::Success));
    assert!(github::parse_check(&github, BASE).is_err());
    let pipeline = json!({"id":5,"sha":HEAD,"status":"manual"});
    let check = gitlab::parse_pipeline(&pipeline, HEAD).unwrap();
    assert_eq!(check.status, CheckStatus::Manual);
    assert!(gitlab::parse_pipeline(&pipeline, BASE).is_err());
}

#[tokio::test]
async fn github_check_runs_request_all_reruns() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!({"total_count":2,"check_runs":[
            {"id":1,"name":"build","head_sha":HEAD,"status":"completed","conclusion":"failure"},
            {"id":2,"name":"build","head_sha":HEAD,"status":"completed","conclusion":"success"}
        ]})),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let page =
        adapter.check_run_attempts(&identity(&scope), HEAD, PageCursor::First).await.unwrap().page;
    assert_eq!(page.items.len(), 2);
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].url().query_pairs().any(|(name, value)| name == "filter" && value == "all")
    );
}

#[tokio::test]
async fn gitlab_jobs_request_retried_attempts() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![response(json!([
        {"id":1,"name":"build","status":"failed","commit":{"id":HEAD},
         "started_at":"2026-10-08T10:00:00Z","finished_at":"2026-10-08T10:01:00Z"},
        {"id":2,"name":"build","status":"success","commit":{"id":HEAD},
         "started_at":"2026-10-08T10:02:00Z","finished_at":"2026-10-08T10:03:00Z"}
    ]))]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let page = adapter.job_attempts(&identity(&scope), 7, HEAD, PageCursor::First).await.unwrap();
    assert_eq!(page.items.len(), 2);
    transport.assert_exhausted(1);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .url()
            .query_pairs()
            .any(|(name, value)| name == "include_retried" && value == "true")
    );
}

#[tokio::test]
async fn change_request_commit_history_is_validated_for_both_providers() {
    let github_scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let github_transport = ScriptedTransport::new(vec![
        response(github_repository(github_scope.instance())),
        response(json!([{"sha":BASE},{"sha":HEAD}])),
    ]);
    let github =
        GithubAdapter::new(client(github_scope.clone(), github_transport.clone())).unwrap();
    let github_history = github
        .change_request_commit_oids(&identity(&github_scope), 7, PageCursor::First)
        .await
        .unwrap();
    assert_eq!(github_history.items.len(), 2);
    assert_eq!(github_history.items, vec![BASE.to_owned(), HEAD.to_owned()]);
    github_transport.assert_exhausted(2);
    {
        let github_requests = github_transport.requests.lock().unwrap();
        assert_eq!(github_requests.len(), 2);
        assert_eq!(github_requests[1].url().path(), "/repositories/42/pulls/7/commits");
    }

    let gitlab_scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let gitlab_transport = ScriptedTransport::new(vec![response(json!([{"id":BASE},{"id":HEAD}]))]);
    let gitlab =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_transport.clone())).unwrap();
    let gitlab_history = gitlab
        .change_request_commit_oids(&identity(&gitlab_scope), 7, PageCursor::First)
        .await
        .unwrap();
    assert_eq!(gitlab_history.items.len(), 2);
    assert_eq!(gitlab_history.items, vec![BASE.to_owned(), HEAD.to_owned()]);
    gitlab_transport.assert_exhausted(1);
    let gitlab_requests = gitlab_transport.requests.lock().unwrap();
    assert_eq!(gitlab_requests.len(), 1);
    assert_eq!(gitlab_requests[0].url().path(), "/api/v4/projects/42/merge_requests/7/commits");
}

#[tokio::test]
async fn gitlab_pipeline_history_keeps_current_head_across_pages() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let next =
        "https://gitlab.com/api/v4/projects/42/merge_requests/7/pipelines?page=2&per_page=100";
    let mut first = response(json!([
        {"id":5,"sha":BASE,"status":"success"},
        {"id":6,"sha":HEAD,"status":"running"}
    ]))
    .unwrap();
    first
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![
        Ok(first),
        response(json!([{"id":4,"sha":BASE,"status":"failed"}])),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let first_page = adapter
        .merge_request_pipelines(&identity(&scope), 7, HEAD, PageCursor::First)
        .await
        .unwrap();
    assert_eq!(first_page.items.len(), 1);
    assert_eq!(first_page.items[0].id, "6");
    assert_eq!(first_page.items[0].head_oid, HEAD);
    let second_page = adapter
        .merge_request_pipelines(&identity(&scope), 7, HEAD, first_page.cursor().unwrap())
        .await
        .unwrap();
    assert_eq!(second_page.items.len(), 0);
    assert!(second_page.next.is_none());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_pipeline_history_rejects_invalid_sha_and_head_before_transport() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![response(json!([
        {"id":5,"sha":"invalid","status":"success"}
    ]))]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(
        adapter
            .merge_request_pipelines(&identity(&scope), 7, HEAD, PageCursor::First)
            .await
            .is_err()
    );
    transport.assert_exhausted(1);

    let transport = ScriptedTransport::new(Vec::new());
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(
        adapter
            .merge_request_pipelines(&identity(&scope), 7, "invalid", PageCursor::First)
            .await
            .is_err()
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 0);
}

#[test]
fn diff_metadata_does_not_invent_binary_flags_or_missing_line_counts() {
    let github = github::parse_changed_file(
        &json!({"filename":"image.png","status":"added","additions":0,"deletions":0}),
    )
    .unwrap();
    assert_eq!(github.binary, None);
    assert_eq!(github.patch, None);
    let gitlab=gitlab::parse_changed_file(&json!({"new_path":"src/main.rs","old_path":"src/main.rs","new_file":false,"renamed_file":false,"deleted_file":false,"diff":"@@ -1 +1 @@\n-old\n+new\n"})).unwrap();
    assert_eq!(gitlab.additions, Some(1));
    assert_eq!(gitlab.deletions, Some(1));
    assert_eq!(gitlab.binary, None);
    let gitlab_binary=gitlab::parse_changed_file(&json!({"new_path":"x.png","old_path":"x.png","new_file":false,"renamed_file":false,"deleted_file":false,"diff":"Binary files a/x.png and b/x.png differ\n"})).unwrap();
    assert_eq!(gitlab_binary.binary, Some(true));
    assert_eq!(gitlab_binary.patch, None);
    assert_eq!(gitlab_binary.additions, None);
    assert!(
        github::parse_changed_file(
            &json!({"filename":"../../etc/passwd","status":"added","additions":0,"deletions":0})
        )
        .is_err()
    );
}

#[tokio::test]
async fn bounded_response_and_invalid_tls_or_proxy_configuration_fail_explicitly() {
    let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: vec![b' '; MAX_RESPONSE_BYTES + 1],
    })]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(client.get(&["user"]).await.is_err());
    transport.assert_exhausted(1);
    assert!(
        ReqwestTransport::new(TransportConfig { timeout: Duration::ZERO, ..Default::default() })
            .is_err()
    );
    assert!(
        ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![b"invalid CA".to_vec()],
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        ReqwestTransport::new(TransportConfig {
            proxy: Some("http://user:password@proxy.test".into()),
            ..Default::default()
        })
        .is_err()
    );
}

#[tokio::test]
async fn account_verification_and_server_version_policy_are_fail_visible() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!({"id":1})),
        response(json!({"installed_version":"3.21.0"})),
    ]);
    let adapter = GithubAdapter::new(client(scope, transport.clone())).unwrap();
    assert!(matches!(adapter.verify_connection().await.unwrap(), ServerVersion::SelfHosted { .. }));
    transport.assert_exhausted(2);
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let transport = ScriptedTransport::new(vec![response(json!({"id":2}))]);
    let adapter = GitlabAdapter::new(client(scope, transport.clone())).unwrap();
    assert!(adapter.verify_connection().await.is_err());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn self_hosted_version_failure_has_a_distinct_secret_free_diagnostic() {
    let github_scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let github_transport = ScriptedTransport::new(vec![
        response(json!({"id":1})),
        response(json!({"installed_version":"3.20.0"})),
    ]);
    let github = GithubAdapter::new(client(github_scope, github_transport.clone())).unwrap();
    let github_error = github.verify_connection().await.unwrap_err();
    assert!(!github_error.to_string().contains(SECRET));
    assert!(matches!(github_error, Error::Provider { provider, detail }
        if provider == "github" && detail == ConnectionFailure::UnsupportedVersion.detail()));
    github_transport.assert_exhausted(2);

    let gitlab_scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "2");
    let gitlab_transport = ScriptedTransport::new(vec![
        response(json!({"id":2})),
        response(json!({"version":"17.0.0"})),
    ]);
    let gitlab = GitlabAdapter::new(client(gitlab_scope, gitlab_transport.clone())).unwrap();
    let gitlab_error = gitlab.verify_connection().await.unwrap_err();
    assert!(!gitlab_error.to_string().contains(SECRET));
    assert!(
        matches!(gitlab_error, Error::ProviderVersionBelowMinimum { provider, release, minimum }
        if provider == "gitlab" && release == "17.0.0" && minimum == "18.0")
    );
    gitlab_transport.assert_exhausted(2);
}

#[tokio::test]
async fn expired_or_scope_denied_credentials_do_not_expose_response_bodies() {
    for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
            status,
            headers: HeaderMap::new(),
            body: SECRET.as_bytes().to_vec(),
        })]);
        let client =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let error = client.get(&["user"]).await.unwrap_err();
        assert!(!error.to_string().contains(SECRET));
        let Error::ProviderResponse { provider, status_code, detail } = error else {
            panic!("expected a typed provider response error, got {error:?}");
        };
        assert_eq!(provider, "gitlab");
        assert_eq!(status_code, status.as_u16());
        let expected_failure = if status == StatusCode::UNAUTHORIZED {
            ConnectionFailure::Authentication
        } else {
            ConnectionFailure::Authorization
        };
        assert_eq!(detail, expected_failure.detail_for(CredentialSource::Supplied, None));
        transport.assert_exhausted(1);
    }
}

#[tokio::test]
async fn pagination_fetches_each_page_with_bound_credentials() {
    let mut first = response(json!([{"id":1}])).unwrap();
    first.headers.insert(
        "link",
        HeaderValue::from_static("<https://gitlab.com/api/v4/projects?page=2>; rel=\"next\""),
    );
    let transport = ScriptedTransport::new(vec![Ok(first), response(json!([{"id":2}]))]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let first = client.page(&["projects"], &[], PageCursor::First).await.unwrap();
    assert_eq!(first.items.len(), 1);
    let second = client.page(&["projects"], &[], first.cursor().unwrap()).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(second.next.is_none());
    assert_ne!(first.items[0]["id"], second.items[0]["id"]);
    transport.assert_exhausted(2);
    for request in transport.requests.lock().unwrap().iter() {
        assert_eq!(request.headers().get("private-token").unwrap(), SECRET);
        assert!(request.headers().get("private-token").unwrap().is_sensitive());
    }
}

#[tokio::test]
async fn pagination_keeps_a_successful_page_with_an_http_date_retry_after() {
    let mut reply = response(json!([{"id": 1}])).unwrap();
    reply.headers.insert("retry-after", HeaderValue::from_static(RETRY_AFTER_DATE));
    let transport = ScriptedTransport::new(vec![Ok(reply)]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let page = client.page(&["projects"], &[], PageCursor::First).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0]["id"], 1);
    transport.assert_exhausted(1);
}

fn gitlab_branch(tip: &str) -> Value {
    json!({"name":"topic","commit":{"id":tip}})
}

fn gitlab_renamed_inline_note() -> GitlabDraftNote {
    let version = DiffVersion {
        head_oid: HEAD.into(),
        base_oid: Some(BASE.into()),
        start_oid: Some(BASE.into()),
    };
    let comment = DraftComment {
        path: "src/new.rs".into(),
        side: DiffSide::Modified,
        start_line: None,
        line: 7,
        body: "note".into(),
    };
    GitlabDraftNote::inline(
        &version,
        comment,
        Some("src/old.rs"),
        Some("@@ -1,0 +7,1 @@\n+added\n"),
    )
    .unwrap()
}

#[tokio::test]
async fn gitlab_inline_draft_note_keeps_the_diff_version_and_renamed_paths_through_a_204_publish() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(same_project_gitlab_merge(scope.instance())),
        response(gitlab_branch(HEAD)),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter
        .publish_review_notes(
            review_lock_dir(),
            &identity(&scope),
            7,
            HEAD,
            vec![gitlab_renamed_inline_note()],
        )
        .await
        .unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(())));
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].method(), Method::POST);
    let payload: Value =
        serde_json::from_slice(requests[1].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["position"]["head_sha"], HEAD);
    assert_eq!(payload["position"]["base_sha"], BASE);
    assert_eq!(payload["position"]["new_path"], "src/new.rs");
    assert_eq!(payload["position"]["old_path"], "src/old.rs");
    assert!(requests[3].url().path().ends_with("/projects/42/repository/branches/topic"));
    assert!(requests[4].url().path().ends_with("/merge_requests/7/draft_notes/bulk_publish"));
}

struct ConcurrentReviewTransport {
    merge: Value,
    first_stage_entered: Notify,
    release_first_stage: Notify,
    second_draft_read: Notify,
    draft_reads: AtomicUsize,
    staged: AtomicUsize,
    published: AtomicUsize,
}

impl HttpTransport for ConcurrentReviewTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            if request.method() == Method::GET && path.ends_with("/draft_notes") {
                if self.draft_reads.fetch_add(1, Ordering::SeqCst) > 0 {
                    self.second_draft_read.notify_one();
                }
                return response(json!([]));
            }
            if request.method() == Method::POST && path.ends_with("/draft_notes") {
                let stage = self.staged.fetch_add(1, Ordering::SeqCst);
                if stage == 0 {
                    self.first_stage_entered.notify_one();
                    self.release_first_stage.notified().await;
                }
                return response(json!({"id": stage + 1}));
            }
            if request.method() == Method::GET && path.ends_with("/merge_requests/7") {
                return response(self.merge.clone());
            }
            if request.method() == Method::GET && path.ends_with("/repository/branches/topic") {
                return response(gitlab_branch(HEAD));
            }
            if request.method() == Method::POST && path.ends_with("/bulk_publish") {
                self.published.fetch_add(1, Ordering::SeqCst);
                return text_response(StatusCode::NO_CONTENT, "");
            }
            panic!("unexpected review request: {} {path}", request.method());
        })
    }
}

#[tokio::test]
async fn same_account_review_submissions_serialize_before_the_draft_check() {
    const SECOND_READ_TIMEOUT: Duration = Duration::from_millis(50);
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = Arc::new(ConcurrentReviewTransport {
        merge: same_project_gitlab_merge(scope.instance()),
        first_stage_entered: Notify::new(),
        release_first_stage: Notify::new(),
        second_draft_read: Notify::new(),
        draft_reads: AtomicUsize::new(0),
        staged: AtomicUsize::new(0),
        published: AtomicUsize::new(0),
    });
    let first = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let second = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let first_repository = identity(&scope);
    let second_repository = identity(&scope);
    let first_task = tokio::spawn(async move {
        first
            .publish_review_notes(
                review_lock_dir(),
                &first_repository,
                7,
                HEAD,
                vec![GitlabDraftNote::body("first")?],
            )
            .await
    });
    transport.first_stage_entered.notified().await;
    let second_task = tokio::spawn(async move {
        second
            .publish_review_notes(
                review_lock_dir(),
                &second_repository,
                7,
                HEAD,
                vec![GitlabDraftNote::body("second")?],
            )
            .await
    });
    let raced =
        tokio::time::timeout(SECOND_READ_TIMEOUT, transport.second_draft_read.notified()).await;
    transport.release_first_stage.notify_one();
    assert!(raced.is_err(), "a second draft check ran while the first batch was staged");
    assert!(matches!(first_task.await.unwrap(), Ok(WriteOutcome::Confirmed(()))));
    assert!(matches!(second_task.await.unwrap(), Ok(WriteOutcome::Confirmed(()))));
    assert_eq!(transport.draft_reads.load(Ordering::SeqCst), 2);
    assert_eq!(transport.staged.load(Ordering::SeqCst), 2);
    assert_eq!(transport.published.load(Ordering::SeqCst), 2);
}

fn review_event_path(directory: &Path, event: &str, role: &str) -> PathBuf {
    directory.join(format!("{event}-{role}"))
}

fn wait_for_review_file(path: &Path, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        thread::sleep(REVIEW_FILE_POLL);
    }
    path.exists()
}

fn with_review_stage_state<T>(directory: &Path, action: impl FnOnce(&Path) -> T) -> T {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(REVIEW_MOCK_LOCK_FILE))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    action(&directory.join(REVIEW_STAGED_FILE))
}

fn assert_review_store_lock_contended(directory: &Path) {
    let locks = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                name.starts_with(REVIEW_STORE_LOCK_PREFIX)
                    && name.ends_with(REVIEW_STORE_LOCK_SUFFIX)
            })
        })
        .collect::<Vec<_>>();
    assert!(!locks.is_empty());
    assert_eq!(locks.len(), 1);
    let lock = OpenOptions::new().read(true).write(true).open(&locks[0]).unwrap();
    assert_eq!(
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive),
        Err(rustix::io::Errno::WOULDBLOCK),
    );
}

struct ProcessReviewTransport {
    directory: PathBuf,
    role: String,
    merge: Value,
}

impl HttpTransport for ProcessReviewTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            if request.method() == Method::GET && path.ends_with("/draft_notes") {
                fs::write(review_event_path(&self.directory, "checked", &self.role), "").unwrap();
                if self.role == REVIEW_FIRST {
                    assert!(wait_for_review_file(
                        &review_event_path(&self.directory, "release", REVIEW_FIRST),
                        REVIEW_CHILD_WAIT,
                    ));
                }
                return response(json!([]));
            }
            if request.method() == Method::POST && path.ends_with("/draft_notes") {
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body["note"], self.role);
                with_review_stage_state(&self.directory, |staged_path| {
                    let mut staged = fs::read_to_string(staged_path).unwrap_or_default();
                    staged.push_str(&self.role);
                    staged.push('\n');
                    fs::write(staged_path, staged).unwrap();
                });
                fs::write(review_event_path(&self.directory, "staged", &self.role), "").unwrap();
                if self.role == REVIEW_FIRST
                    && review_event_path(&self.directory, "checked", REVIEW_SECOND).exists()
                {
                    assert!(wait_for_review_file(
                        &review_event_path(&self.directory, "staged", REVIEW_SECOND),
                        REVIEW_CHILD_WAIT,
                    ));
                }
                if self.role == REVIEW_SECOND {
                    assert!(wait_for_review_file(
                        &review_event_path(&self.directory, "staged", REVIEW_FIRST),
                        REVIEW_CHILD_WAIT,
                    ));
                }
                let id = if self.role == REVIEW_FIRST {
                    REVIEW_FIRST_NOTE_ID
                } else {
                    REVIEW_SECOND_NOTE_ID
                };
                return response(json!({"id": id}));
            }
            if request.method() == Method::GET && path.ends_with("/merge_requests/7") {
                return response(self.merge.clone());
            }
            if request.method() == Method::GET && path.ends_with("/repository/branches/topic") {
                return response(gitlab_branch(HEAD));
            }
            if request.method() == Method::POST && path.ends_with("/bulk_publish") {
                with_review_stage_state(&self.directory, |staged_path| {
                    let staged = fs::read_to_string(staged_path).unwrap_or_default();
                    fs::write(staged_path, "").unwrap();
                    fs::write(review_event_path(&self.directory, "published", &self.role), staged)
                        .unwrap();
                });
                return text_response(StatusCode::NO_CONTENT, "");
            }
            panic!("unexpected review request: {} {path}", request.method());
        })
    }
}

#[tokio::test]
async fn gitlab_review_submission_process_child() {
    let Ok(role) = std::env::var(REVIEW_CHILD_ROLE_ENV) else {
        return;
    };
    let directory = PathBuf::from(std::env::var(REVIEW_CHILD_DIRECTORY_ENV).unwrap());
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, REVIEW_ACCOUNT_ID);
    let transport = Arc::new(ProcessReviewTransport {
        directory: directory.clone(),
        role: role.clone(),
        merge: same_project_gitlab_merge(scope.instance()),
    });
    let adapter = GitlabAdapter::new(client(scope.clone(), transport)).unwrap();
    if role == REVIEW_SECOND {
        assert_review_store_lock_contended(&directory);
        fs::write(review_event_path(&directory, "lock-contended", &role), "").unwrap();
    }
    let repository = identity(&scope);
    let outcome = adapter
        .publish_review_notes(
            &directory,
            &repository,
            REVIEW_REQUEST_NUMBER,
            HEAD,
            vec![GitlabDraftNote::body(&role).unwrap()],
        )
        .await
        .unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(())));
    assert_eq!(
        fs::read_to_string(review_event_path(&directory, "published", &role)).unwrap(),
        format!("{role}\n")
    );
}

#[test]
fn separate_process_review_submissions_publish_only_their_own_batches() {
    let directory = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    let first = Command::new(&executable)
        .args(["--exact", REVIEW_CHILD_TEST_NAME, "--nocapture"])
        .env(REVIEW_CHILD_ROLE_ENV, REVIEW_FIRST)
        .env(REVIEW_CHILD_DIRECTORY_ENV, directory.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(wait_for_review_file(
        &review_event_path(directory.path(), "checked", REVIEW_FIRST),
        REVIEW_CHILD_WAIT,
    ));
    let second = Command::new(&executable)
        .args(["--exact", REVIEW_CHILD_TEST_NAME, "--nocapture"])
        .env(REVIEW_CHILD_ROLE_ENV, REVIEW_SECOND)
        .env(REVIEW_CHILD_DIRECTORY_ENV, directory.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let lock_contended = wait_for_review_file(
        &review_event_path(directory.path(), "lock-contended", REVIEW_SECOND),
        REVIEW_CHILD_WAIT,
    );
    let second_checked_early = lock_contended
        && wait_for_review_file(
            &review_event_path(directory.path(), "checked", REVIEW_SECOND),
            REVIEW_SECOND_CHECK_WINDOW,
        );
    fs::write(review_event_path(directory.path(), "release", REVIEW_FIRST), "").unwrap();
    let first_output = first.wait_with_output().unwrap();
    let second_output = second.wait_with_output().unwrap();
    assert!(
        lock_contended,
        "second process did not observe lock contention: {}",
        String::from_utf8_lossy(&second_output.stderr)
    );
    assert!(!second_checked_early, "second process checked drafts before the first published");
    assert!(first_output.status.success(), "{}", String::from_utf8_lossy(&first_output.stdout));
    assert!(second_output.status.success(), "{}", String::from_utf8_lossy(&second_output.stdout));
    assert_eq!(
        fs::read_to_string(review_event_path(directory.path(), "published", REVIEW_FIRST)).unwrap(),
        format!("{REVIEW_FIRST}\n")
    );
    assert_eq!(
        fs::read_to_string(review_event_path(directory.path(), "published", REVIEW_SECOND))
            .unwrap(),
        format!("{REVIEW_SECOND}\n")
    );
}

#[tokio::test]
async fn gitlab_review_submission_refuses_an_unavailable_lock_path_before_provider_requests() {
    let directory = tempfile::tempdir().unwrap();
    let unavailable = directory.path().join("unavailable");
    fs::write(&unavailable, "not a directory").unwrap();
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, REVIEW_ACCOUNT_ID);
    let transport = ScriptedTransport::new(vec![]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let result = adapter
        .publish_review_notes(
            &unavailable,
            &identity(&scope),
            REVIEW_REQUEST_NUMBER,
            HEAD,
            vec![GitlabDraftNote::body(REVIEW_FIRST).unwrap()],
        )
        .await;
    assert!(matches!(result, Err(Error::Store { .. })), "{result:?}");
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn gitlab_fork_review_head_comes_from_the_merge_request_not_the_unreadable_fork() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(gitlab_merge(scope.instance())),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter
        .publish_review_notes(
            review_lock_dir(),
            &identity(&scope),
            7,
            HEAD,
            vec![gitlab_renamed_inline_note()],
        )
        .await
        .unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(())));
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert!(requests.len() >= 4);
    assert!(requests.iter().all(|request| !request.url().path().contains("/repository/branches")));
}

#[tokio::test]
async fn gitlab_fork_review_refuses_a_merge_request_head_that_moved() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let mut moved = gitlab_merge(scope.instance());
    moved["sha"] = json!(BASE);
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(moved),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let refused = adapter
        .publish_review_notes(
            review_lock_dir(),
            &identity(&scope),
            7,
            HEAD,
            vec![gitlab_renamed_inline_note()],
        )
        .await;
    assert!(matches!(refused, Err(Error::Validation { .. })), "{refused:?}");
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert!(requests.iter().all(|request| !request.url().path().ends_with("bulk_publish")));
    assert!(requests.iter().all(|request| !request.url().path().contains("/repository/branches")));
}

#[tokio::test]
async fn gitlab_failed_stage_deletes_its_created_draft_through_a_204_response() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(same_project_gitlab_merge(scope.instance())),
        response(gitlab_branch(BASE)),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let refused = adapter
        .publish_review_notes(
            review_lock_dir(),
            &identity(&scope),
            7,
            HEAD,
            vec![gitlab_renamed_inline_note()],
        )
        .await;
    assert!(matches!(refused, Err(Error::Validation { .. })), "{refused:?}");
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    let deletions: Vec<&Request> =
        requests.iter().filter(|request| request.method() == Method::DELETE).collect();
    assert_eq!(deletions.len(), 1);
    assert!(deletions[0].url().path().ends_with("/draft_notes/5"));
    assert!(requests.iter().all(|request| !request.url().path().ends_with("bulk_publish")));
}

#[tokio::test]
async fn failed_review_cleanup_ignores_a_second_clients_pending_note() {
    const OWN_DRAFT_ID: u64 = 5;
    const OTHER_CLIENT_DRAFT_ID: u64 = 99;
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id": OWN_DRAFT_ID})),
        response(same_project_gitlab_merge(scope.instance())),
        response(gitlab_branch(BASE)),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let refused = adapter
        .publish_review_notes(
            review_lock_dir(),
            &identity(&scope),
            7,
            HEAD,
            vec![gitlab_renamed_inline_note()],
        )
        .await;
    assert!(matches!(refused, Err(Error::Validation { .. })), "{refused:?}");
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert!(!requests.is_empty());
    let deletions: Vec<&Request> =
        requests.iter().filter(|request| request.method() == Method::DELETE).collect();
    assert_eq!(deletions.len(), 1);
    assert!(deletions[0].url().path().ends_with(&format!("/draft_notes/{OWN_DRAFT_ID}")));
    assert!(requests.iter().all(|request| {
        !request.url().path().ends_with(&format!("/draft_notes/{OTHER_CLIENT_DRAFT_ID}"))
    }));
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method() == Method::GET
                && request.url().path().ends_with("/draft_notes"))
            .count(),
        1
    );
}

#[tokio::test]
async fn unattributed_created_note_returns_typed_partial_cleanup_and_deletes_only_known_ids() {
    const OWN_DRAFT_ID: u64 = 5;
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id": OWN_DRAFT_ID})),
        response(json!({})),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let notes = vec![gitlab_renamed_inline_note(), gitlab_renamed_inline_note()];
    let refused =
        adapter.publish_review_notes(review_lock_dir(), &identity(&scope), 7, HEAD, notes).await;
    assert!(matches!(refused, Err(Error::ReviewDraftCleanupIncomplete { .. })), "{refused:?}");
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert!(!requests.is_empty());
    let deletions: Vec<&Request> =
        requests.iter().filter(|request| request.method() == Method::DELETE).collect();
    assert_eq!(deletions.len(), 1);
    assert!(deletions[0].url().path().ends_with(&format!("/draft_notes/{OWN_DRAFT_ID}")));
}

#[test]
fn foreign_repository_response_ids_and_unsafe_check_urls_are_rejected() {
    let instance = instance(ProviderKind::GitHub, Deployment::Cloud);
    let pull = github_pull(&instance);
    assert!(
        github::parse_change_request(&pull, &instance, &RemoteRepositoryId::from_number(999))
            .is_err()
    );
    let check = json!({"id":1,"name":"tests","head_sha":HEAD,"status":"completed","conclusion":"success","html_url":"javascript:alert(1)"});
    assert!(github::parse_check(&check, HEAD).is_err());
    assert!(
        ServerVersion::SelfHosted { release: "garbage3.21".into() }.at_least(&[3, 21]).is_err()
    );
}

#[test]
fn server_version_prereleases_sort_below_the_matching_stable_minimum() {
    let version = ServerVersion::SelfHosted { release: "18.0.0-rc1".into() };
    assert!(!version.at_least(&[18, 0]).unwrap());
    assert!(ServerVersion::SelfHosted { release: "18.0.0-ee".into() }.at_least(&[18, 0]).unwrap());
    assert!(
        ServerVersion::SelfHosted { release: "18.0.1-rc1".into() }.at_least(&[18, 0, 0]).unwrap()
    );
}

#[test]
fn malformed_server_version_components_return_validation_errors() {
    let malformed = ["", "18..0", "18.x.0", "18.0.4294967296"];
    for release in malformed {
        let version = ServerVersion::SelfHosted { release: release.into() };
        assert!(version.numeric().is_err());
        assert!(version.at_least(&[18, 0, 0]).is_err());
    }
}

#[tokio::test]
async fn github_bodyless_approval_is_submitted_with_the_inspected_head() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance())),
        response(github_review()),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let draft = ReviewDraft {
        body: String::new(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(HEAD.into()),
        comments: Vec::new(),
    };
    assert!(matches!(
        adapter.submit_review(&identity(&scope), 7, HEAD, draft).await.unwrap(),
        WriteOutcome::Confirmed(_)
    ));
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    let payload: Value =
        serde_json::from_slice(requests[2].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["event"], "APPROVE");
    assert_eq!(payload["commit_id"], HEAD);
    assert_eq!(payload["body"], "");
}

#[tokio::test]
async fn forge_listings_return_rows_and_load_the_second_page() {
    use shared_types::forge_repository::ForgeRepositoryQuery;

    let mut checked = 0;
    for (kind, search, owner, path, filters) in [
        (ProviderKind::GitHub, None, None, "user/repos", "sort=pushed"),
        (ProviderKind::GitHub, Some("tool"), None, "search/repositories", "q=tool+user%3Amine"),
        (ProviderKind::GitHub, None, Some("mine"), "search/repositories", "q=user%3Amine"),
        (ProviderKind::GitLab, None, None, "projects", "order_by=last_activity_at&membership=true"),
        (
            ProviderKind::GitLab,
            Some("tool"),
            None,
            "projects",
            "order_by=last_activity_at&search=tool&membership=true",
        ),
        (
            ProviderKind::GitLab,
            Some("tool"),
            Some("mine"),
            "groups/mine/projects",
            "order_by=last_activity_at&search=tool&include_subgroups=true",
        ),
        (
            ProviderKind::GitLab,
            None,
            Some("gitlab-org"),
            "groups/gitlab-org/projects",
            "order_by=last_activity_at&include_subgroups=true",
        ),
    ] {
        let scope = account_scope(kind, Deployment::Cloud, "1");
        let row = match kind {
            ProviderKind::GitHub => json!({"id":42,"full_name":"mine/tool","fork":false,
                "private":false,"stargazers_count":0,"html_url":"https://github.com/mine/tool"}),
            ProviderKind::GitLab => json!({"id":42,"path_with_namespace":"mine/tool",
                "visibility":"public","star_count":0,"web_url":"https://gitlab.com/mine/tool"}),
        };
        let mut next_row = row.clone();
        next_row["id"] = json!(43);
        let body = |row| {
            if kind == ProviderKind::GitHub && path == "search/repositories" {
                json!({"items":[row]})
            } else {
                json!([row])
            }
        };
        let mut first = response(body(row)).unwrap();
        let next = format!(
            "{}/{path}?per_page=100&{filters}&page=2",
            scope.instance().origin().canonical()
        );
        let linked = if kind == ProviderKind::GitLab && owner == Some("gitlab-org") {
            format!(
                "{next}&id=gitlab-org&include_ancestor_groups=false&owned=false&simple=false&sort=desc&starred=false&with_custom_attributes=false&with_issues_enabled=false&with_merge_requests_enabled=false&with_security_reports=false&with_shared=true"
            )
        } else {
            next.clone()
        };
        first
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{linked}>; rel=\"next\"")).unwrap());
        let needs_login = kind == ProviderKind::GitHub && search.is_some() && owner.is_none();
        let mut replies = Vec::new();
        if needs_login {
            replies.push(response(json!({"login":"mine"})));
        }
        replies.push(Ok(first));
        if needs_login {
            replies.push(response(json!({"login":"mine"})));
        }
        replies.push(response(body(next_row)));
        let transport = ScriptedTransport::new(replies);
        for page in 1..=2 {
            let query = ForgeRepositoryQuery::new(
                search.map(str::to_owned),
                owner.map(str::to_owned),
                page,
            )
            .unwrap();
            let api = client(scope.clone(), transport.clone());
            let listing = match kind {
                ProviderKind::GitHub => {
                    GithubAdapter::new(api).unwrap().forge_repositories(&query).await
                }
                ProviderKind::GitLab => {
                    GitlabAdapter::new(api).unwrap().forge_repositories(&query).await
                }
            }
            .unwrap();
            assert_eq!(listing.items.len(), 1, "{kind:?} {path} page {page}");
            assert_eq!(
                listing.items[0].summary.remote_id,
                RemoteRepositoryId::from_number(41 + u64::from(page))
            );
            assert_eq!(listing.has_more, page == 1);
        }
        transport.assert_exhausted(if needs_login { 4 } else { 2 });
        let requests = transport.requests.lock().unwrap();
        let listing_requests: Vec<_> =
            requests.iter().filter(|request| request.url().path().ends_with(path)).collect();
        assert_eq!(listing_requests.len(), 2);
        for (request, page) in listing_requests.iter().zip(1..=2) {
            let expected = Url::parse(&next.replace("page=2", &format!("page={page}"))).unwrap();
            let mut expected: Vec<_> = expected.query_pairs().collect();
            let mut actual: Vec<_> = request.url().query_pairs().collect();
            expected.sort();
            actual.sort();
            assert_eq!(actual, expected);
        }
        checked += 1;
    }
    assert_eq!(checked, 7);
    let mut refused = 0;
    for next in [
        "https://gitlab.com/api/v4/projects?per_page=100&membership=false&page=2",
        "https://gitlab.com/api/v4/projects?per_page=100&page=2",
        "https://gitlab.com/api/v4/projects?per_page=100&membership=true&membership=true&page=2",
        "https://gitlab.com/api/v4/projects?per_page=50&membership=true&page=2",
        "https://other.test/api/v4/projects?per_page=100&membership=true&page=2",
        "https://gitlab.com/api/v4/other?per_page=100&membership=true&page=2",
        "https://gitlab.com/api/v4/projects?per_page=100&membership=true&page=2&page=2",
        "https://gitlab.com/api/v4/projects?per_page=100&membership=true&page=2&after=a&after=b",
        "https://gitlab.com/api/v4/projects?per_page=100&membership=true&page=3",
    ] {
        let mut reply = response(json!([{"id":1}])).unwrap();
        reply
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
        let transport = ScriptedTransport::new(vec![Ok(reply)]);
        let api =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let query = [
            ("per_page", "100".to_owned()),
            ("membership", "true".to_owned()),
            ("page", "1".to_owned()),
        ];
        assert!(api.page(&["projects"], &query, PageCursor::First).await.is_err(), "{next}");
        transport.assert_exhausted(1);
        refused += 1;
    }
    assert_eq!(refused, 9);
}

#[tokio::test]
async fn pagination_rejects_changed_or_missing_fixed_filters_in_cursors_and_links() {
    let mut checked = 0;
    for (key, value) in [("membership", "true"), ("state", "opened"), ("sha", HEAD)] {
        let query = [(key, value.to_owned()), ("per_page", "100".into())];
        for changed_query in
            [format!("{key}=changed&per_page=100&page=2"), "per_page=100&page=2".to_owned()]
        {
            let url =
                Url::parse(&format!("https://gitlab.com/api/v4/projects?{changed_query}")).unwrap();
            let transport = ScriptedTransport::new(Vec::new());
            let api = client(
                account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"),
                transport.clone(),
            );
            assert!(api.page(&["projects"], &query, PageCursor::Next(url.clone())).await.is_err());
            assert_eq!(transport.requests.lock().unwrap().len(), 0);
            let mut reply = response(json!([{"id":1}])).unwrap();
            reply
                .headers
                .insert("link", HeaderValue::from_str(&format!("<{url}>; rel=\"next\"")).unwrap());
            let transport = ScriptedTransport::new(vec![Ok(reply)]);
            let api = client(
                account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"),
                transport.clone(),
            );
            assert!(api.page(&["projects"], &query, PageCursor::First).await.is_err());
            transport.assert_exhausted(1);
            checked += 2;
        }
    }
    assert_eq!(checked, 12);
}

#[tokio::test]
async fn gitlab_real_next_links_discard_endpoint_ids_and_defaults_before_page_two() {
    let mut checked = 0;
    for (segments, sent, next) in [
        (
            vec!["groups", "gitlab-org", "projects"],
            "per_page=2&page=1&order_by=last_activity_at&include_subgroups=true",
            "https://gitlab.com/api/v4/groups/gitlab-org/projects?id=gitlab-org&include_ancestor_groups=false&include_subgroups=true&order_by=last_activity_at&owned=false&page=2&per_page=2&simple=false&sort=desc&starred=false&with_custom_attributes=false&with_issues_enabled=false&with_merge_requests_enabled=false&with_security_reports=false&with_shared=true",
        ),
        (
            vec!["projects", "gitlab-org/gitlab-runner", "merge_requests"],
            "per_page=2&state=opened",
            "https://gitlab.com/api/v4/projects/gitlab-org%2Fgitlab-runner/merge_requests?id=gitlab-org%2Fgitlab-runner&order_by=created_at&page=2&per_page=2&sort=desc&state=opened&with_labels_details=false&with_merge_status_recheck=false",
        ),
        (
            vec!["projects", "gitlab-org/gitlab-runner", "repository", "branches"],
            "per_page=2",
            "https://gitlab.com/api/v4/projects/gitlab-org%2Fgitlab-runner/repository/branches?id=gitlab-org%2Fgitlab-runner&page=2&per_page=2",
        ),
    ] {
        let mut reply = response(json!([{"id":1}])).unwrap();
        reply
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
        let transport = ScriptedTransport::new(vec![Ok(reply), response(json!([{"id":2}]))]);
        let api =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let endpoint = Url::parse(&format!("https://gitlab.com/?{sent}")).unwrap();
        let query: Vec<_> = endpoint.query_pairs().into_owned().collect();
        let query: Vec<_> =
            query.iter().map(|(key, value)| (key.as_str(), value.clone())).collect();
        let first = api.page(&segments, &query, PageCursor::First).await.unwrap();
        let second = api.page(&segments, &query, first.cursor().unwrap()).await.unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0]["id"], 2);
        transport.assert_exhausted(2);
        let requests = transport.requests.lock().unwrap();
        let mut expected = requests[0].url().clone();
        let mut pairs: Vec<_> =
            expected.query_pairs().into_owned().filter(|(key, _)| key != "page").collect();
        pairs.push(("page".to_owned(), "2".to_owned()));
        expected.set_query(None);
        expected.query_pairs_mut().extend_pairs(pairs);
        assert_eq!(first.next.as_ref(), Some(&expected));
        assert_eq!(requests[1].url(), &expected);
        checked += 1;
    }
    assert_eq!(checked, 3);
}

#[tokio::test]
async fn gitlab_merge_request_listing_walks_sanitized_next_links() {
    let mut first = response(json!([])).unwrap();
    first.headers.insert("link", HeaderValue::from_static("<https://gitlab.com/api/v4/projects/42/merge_requests?id=42&page=2&per_page=100&state=opened&order_by=created_at&sort=asc&with_merge_status_recheck=true&with_labels_details=true>; rel=\"next\""));
    let transport = ScriptedTransport::new(vec![Ok(first), response(json!([]))]);
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let first = adapter.list_change_requests(&identity(&scope), PageCursor::First).await.unwrap();
    let second =
        adapter.list_change_requests(&identity(&scope), first.cursor().unwrap()).await.unwrap();
    assert!(second.next.is_none());
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    let mut expected = requests[0].url().clone();
    expected.query_pairs_mut().append_pair("page", "2");
    assert_eq!(first.next.as_ref(), Some(&expected));
    assert_eq!(requests[1].url(), &expected);
}

#[tokio::test]
async fn pagination_refuses_added_github_link_parameters_and_added_cursor_parameters() {
    let mut checked = 0;
    for kind in [ProviderKind::GitHub, ProviderKind::GitLab] {
        let scope = account_scope(kind, Deployment::Cloud, "1");
        let next = scope
            .instance()
            .origin()
            .resolve(
                &["projects"],
                &[("per_page", "2".into()), ("page", "2".into()), ("extra", "true".into())],
            )
            .unwrap();
        let transport = ScriptedTransport::new(Vec::new());
        let api = client(scope.clone(), transport.clone());
        let query = [("per_page", "2".into())];
        assert!(api.page(&["projects"], &query, PageCursor::Next(next.clone())).await.is_err());
        assert_eq!(transport.requests.lock().unwrap().len(), 0);
        if kind == ProviderKind::GitHub {
            let mut reply = response(json!([])).unwrap();
            reply
                .headers
                .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
            let transport = ScriptedTransport::new(vec![Ok(reply)]);
            let api = client(scope, transport.clone());
            assert!(api.page(&["projects"], &query, PageCursor::First).await.is_err());
            transport.assert_exhausted(1);
        }
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[tokio::test]
async fn pagination_preserves_filters_and_page_size_when_advancing() {
    let mut checked = 0;
    for kind in [ProviderKind::GitHub, ProviderKind::GitLab] {
        let scope = account_scope(kind, Deployment::Cloud, "1");
        let next = format!(
            "{}/projects?page=2&per_page=100&membership=true&after=new",
            scope.instance().origin().canonical()
        );
        let mut reply = response(json!([{"id":1}])).unwrap();
        reply
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
        let transport = ScriptedTransport::new(vec![Ok(reply), response(json!([{"id":2}]))]);
        let api = client(scope, transport.clone());
        let query = [
            ("membership", "true".into()),
            ("per_page", "100".into()),
            ("page", "1".into()),
            ("after", "old".into()),
        ];
        let first = api.page(&["projects"], &query, PageCursor::First).await.unwrap();
        let second = api.page(&["projects"], &query, first.cursor().unwrap()).await.unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(second.items.len(), 1);
        assert_ne!(first.items[0]["id"], second.items[0]["id"]);
        transport.assert_exhausted(2);
        let requests = transport.requests.lock().unwrap();
        let mut expected = requests[0].url().clone();
        expected.set_query(Some("membership=true&per_page=100&page=2&after=new"));
        assert_eq!(requests[1].url(), &expected);
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[tokio::test]
async fn pagination_rejects_a_link_to_an_earlier_page_before_refetching_it() {
    let first_url = "https://gitlab.com/api/v4/projects?per_page=100";
    let second_url = format!("{first_url}&page=2");
    let earlier_url = format!("{first_url}&page=1");
    let mut first_reply = response(json!([])).unwrap();
    first_reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{second_url}>; rel=\"next\"")).unwrap());
    let mut second_reply = response(json!([])).unwrap();
    second_reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{earlier_url}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![Ok(first_reply), Ok(second_reply)]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let query = [("per_page", "100".to_owned())];
    let first = api.page(&["projects"], &query, PageCursor::First).await.unwrap();
    let error = api.page(&["projects"], &query, first.cursor().unwrap()).await.unwrap_err();

    assert!(matches!(error, Error::ProviderPageRepeated));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn pagination_rejects_a_link_that_skips_a_page() {
    let skipped_url = "https://gitlab.com/api/v4/projects?per_page=100&page=3";
    let mut reply = response(json!([])).unwrap();
    reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{skipped_url}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![Ok(reply)]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let query = [("per_page", "100".to_owned())];
    let result = api.page(&["projects"], &query, PageCursor::First).await;

    assert!(matches!(result, Err(Error::Validation { .. })));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn pagination_rejects_a_cycle_after_reconstructing_the_review_cursor() {
    let first_url = "https://gitlab.com/api/v4/projects?per_page=100";
    let second_url = format!("{first_url}&page=2");
    let earlier_url = format!("{first_url}&page=1");
    let mut first_reply = response(json!([])).unwrap();
    first_reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{second_url}>; rel=\"next\"")).unwrap());
    let mut second_reply = response(json!([])).unwrap();
    second_reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{earlier_url}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![Ok(first_reply), Ok(second_reply)]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let query = [("per_page", "100".to_owned())];
    let first = api.page(&["projects"], &query, PageCursor::First).await.unwrap();
    let serialized = first.next.as_ref().unwrap().as_str();
    let cursor = PageCursor::from_next(serialized).unwrap();
    let error = api.page(&["projects"], &query, cursor).await.unwrap_err();

    assert!(matches!(error, Error::ProviderPageRepeated));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn pagination_accepts_gitlab_sync_pages_through_the_provider_cap() {
    const HIGH_SYNC_PAGE: u32 = 2_001;
    let query = [("per_page", "100".to_owned())];
    let accepted_pages = [HIGH_SYNC_PAGE, MAX_PROVIDER_PAGE_NUMBER];

    for page_number in accepted_pages {
        let previous =
            format!("https://gitlab.com/api/v4/projects?per_page=100&page={}", page_number - 1);
        let next = format!("https://gitlab.com/api/v4/projects?per_page=100&page={page_number}");
        let mut reply = response(json!([])).unwrap();
        reply
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
        let transport = ScriptedTransport::new(vec![Ok(reply), response(json!([]))]);
        let api =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());

        let first = api
            .page(&["projects"], &query, PageCursor::Next(Url::parse(&previous).unwrap()))
            .await
            .unwrap();
        let second = api.page(&["projects"], &query, first.cursor().unwrap()).await.unwrap();

        assert!(second.next.is_none());
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].url().as_str(), previous.as_str());
        assert_eq!(requests[1].url().as_str(), next.as_str());
        drop(requests);
        transport.assert_exhausted(2);
    }

    let beyond = MAX_PROVIDER_PAGE_NUMBER + 1;
    let next = format!("https://gitlab.com/api/v4/projects?per_page=100&page={beyond}");
    let mut reply = response(json!([])).unwrap();
    reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![Ok(reply)]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());

    assert!(matches!(
        api.page(&["projects"], &query, PageCursor::First).await,
        Err(Error::Validation { .. })
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn pagination_rejects_a_page_number_above_the_transport_cap() {
    let next = format!("https://gitlab.com/api/v4/projects?per_page=100&page={}", u32::MAX);
    let mut reply = response(json!([])).unwrap();
    reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![Ok(reply)]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let query = [("per_page", "100".to_owned())];

    assert!(matches!(
        api.page(&["projects"], &query, PageCursor::First).await,
        Err(Error::Validation { .. })
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_sustained_429_stops_at_the_call_deadline_because_every_cool_off_is_floored() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "retry-bounded");
    let sends = (MAX_CALL_DEADLINE_SECONDS / MIN_RATE_LIMIT_COOLOFF_SECONDS) as usize;
    let replies: Vec<TransportResult> = (0..sends)
        .map(|_| response_with(StatusCode::TOO_MANY_REQUESTS, &[("retry-after", "2")]))
        .collect();
    assert!(sends > 1, "the floored cool-off must allow more than one send per deadline");
    assert_eq!(replies.len(), sends);
    let transport = ScriptedTransport::new(replies);
    let clock = RetryTestClock::new();
    let api = client(scope, transport.clone()).with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock.clone(),
        Arc::new(AdvancingSleeper { clock: clock.clone() }),
        Arc::new(ZeroJitter),
    );
    let outcome = api.get(&["user"]).await;
    assert!(outcome.is_err(), "a sustained 429 must surface a typed error, not a value");
    let Err(error) = outcome else { unreachable!() };
    let detail = error.to_string();
    assert!(
        detail.contains(RetryStop::DeadlineExhausted.detail()),
        "expected a deadline-exhausted detail, got: {detail}"
    );
    transport.assert_exhausted(sends);
    assert_eq!(
        clock.unix_seconds().unwrap() - RETRY_NOW_SECONDS,
        MAX_CALL_DEADLINE_SECONDS as i64,
        "the waits must fill the deadline exactly, never overrun it"
    );
}

#[tokio::test]
async fn a_retryable_failure_without_a_wait_stops_at_the_attempt_ceiling() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "retry-attempts");
    let replies: Vec<TransportResult> = (0..MAX_RETRY_ATTEMPTS)
        .map(|_| response_with(StatusCode::SERVICE_UNAVAILABLE, &[]))
        .collect();
    assert_eq!(replies.len(), MAX_RETRY_ATTEMPTS as usize);
    let transport = ScriptedTransport::new(replies);
    let clock = RetryTestClock::new();
    let api = client(scope, transport.clone()).with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock.clone(),
        Arc::new(AdvancingSleeper { clock: clock.clone() }),
        Arc::new(ZeroJitter),
    );
    let outcome = api.get(&["user"]).await;
    let Err(error) = outcome else { panic!("an exhausted attempt budget must surface an error") };
    let detail = error.to_string();
    assert!(
        detail.contains(RetryStop::AttemptsExhausted.detail()),
        "expected an attempts-exhausted detail, got: {detail}"
    );
    transport.assert_exhausted(MAX_RETRY_ATTEMPTS as usize);
    assert_eq!(
        clock.unix_seconds().unwrap(),
        RETRY_NOW_SECONDS,
        "an unadvised retry must not consume the deadline"
    );
}

#[tokio::test]
async fn a_retry_after_of_zero_is_floored_to_the_minimum_cooloff() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "retry-floor");
    let transport = ScriptedTransport::new(vec![response_with(
        StatusCode::TOO_MANY_REQUESTS,
        &[("retry-after", "0")],
    )]);
    let ledger = Arc::new(RateLimitLedger::new().unwrap());
    let api = client(scope.clone(), transport.clone()).with_retry_environment(
        ledger.clone(),
        RetryTestClock::new(),
        Arc::new(StillSleeper),
        Arc::new(ZeroJitter),
    );
    assert!(api.get(&["user"]).await.is_err());
    transport.assert_exhausted(1);
    let RateLimitStatus::Limited { until, retry_in_seconds, .. } =
        ledger.verdict(&scope, &retry_now()).unwrap().status
    else {
        panic!("a Retry-After: 0 must still record a cool-off");
    };
    assert_eq!(
        until.seconds_since_epoch() - retry_now().seconds_since_epoch(),
        MIN_RATE_LIMIT_COOLOFF_SECONDS,
        "a Retry-After: 0 cool-off must be floored, not treated as already expired"
    );
    assert_eq!(retry_in_seconds, MIN_RATE_LIMIT_COOLOFF_SECONDS);
}

#[tokio::test]
async fn a_malformed_remaining_header_records_a_diagnostic_without_failing_the_response() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "retry-malformed");
    let transport = ScriptedTransport::new(vec![response_with(
        StatusCode::OK,
        &[("x-ratelimit-remaining", "not-a-number")],
    )]);
    let ledger = Arc::new(RateLimitLedger::new().unwrap());
    let api = client(scope.clone(), transport.clone()).with_retry_environment(
        ledger.clone(),
        RetryTestClock::new(),
        Arc::new(StillSleeper),
        Arc::new(ZeroJitter),
    );
    assert!(
        api.get(&["user"]).await.is_ok(),
        "a malformed remaining header must be a diagnostic, not a failed response"
    );
    transport.assert_exhausted(1);
    let verdict = ledger.verdict(&scope, &retry_now()).unwrap();
    assert_eq!(verdict.header_faults, vec![RateLimitHeaderFault::Remaining]);
    assert_eq!(verdict.status, RateLimitStatus::Available { remaining: None });
}

#[tokio::test]
async fn a_transport_level_timeout_is_retried_on_a_safe_method() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "transport-timeout");
    let transport = ScriptedTransport::new(vec![
        Err(TransportFault::new(ConnectionFailure::Timeout)),
        response(json!({"id":1})),
    ]);
    let clock = RetryTestClock::new();
    let api = client(scope, transport.clone()).with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock.clone(),
        Arc::new(AdvancingSleeper { clock: clock.clone() }),
        Arc::new(ZeroJitter),
    );
    assert!(api.get(&["user"]).await.is_ok());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_call_exceeding_its_total_deadline_gives_up_before_the_wait_ceiling() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "call-deadline");
    let wait_seconds = MAX_CALL_DEADLINE_SECONDS / 2 + 10;
    let replies: Vec<TransportResult> = (0..2)
        .map(|_| {
            response_with(
                StatusCode::SERVICE_UNAVAILABLE,
                &[("retry-after", &wait_seconds.to_string())],
            )
        })
        .collect();
    let transport = ScriptedTransport::new(replies);
    let clock = RetryTestClock::new();
    let api = client(scope, transport.clone()).with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock.clone(),
        Arc::new(AdvancingSleeper { clock: clock.clone() }),
        Arc::new(ZeroJitter),
    );
    let outcome = api.get(&["user"]).await;
    assert!(outcome.is_err(), "a call exceeding its deadline must give up, not keep waiting");
    let Err(error) = outcome else { unreachable!() };
    assert!(error.to_string().contains(RetryStop::DeadlineExhausted.detail()));
    transport.assert_exhausted(2);
    assert_eq!(
        clock.unix_seconds().unwrap() - RETRY_NOW_SECONDS,
        MAX_CALL_DEADLINE_SECONDS as i64,
        "a single wait must be clamped to the remaining deadline"
    );
}

#[tokio::test]
async fn a_service_unavailable_retry_after_is_honoured_like_a_rate_limit() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "service-unavailable");
    let transport = ScriptedTransport::new(vec![
        response_with(StatusCode::SERVICE_UNAVAILABLE, &[("retry-after", "45")]),
        response(json!({"id":1})),
    ]);
    let clock = RetryTestClock::new();
    let api = client(scope, transport.clone()).with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock.clone(),
        Arc::new(AdvancingSleeper { clock: clock.clone() }),
        Arc::new(ZeroJitter),
    );
    assert!(api.get(&["user"]).await.is_ok());
    transport.assert_exhausted(2);
    assert_eq!(clock.unix_seconds().unwrap(), RETRY_NOW_SECONDS + 45);
}

#[tokio::test]
async fn a_live_cooloff_is_consulted_before_any_request_is_sent() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "retry-preblocked");
    let ledger = Arc::new(RateLimitLedger::new().unwrap());
    let mut seed_headers = HeaderMap::new();
    seed_headers.insert("retry-after", HeaderValue::from_static("120"));
    ledger.observe(&scope, StatusCode::TOO_MANY_REQUESTS, &seed_headers, &retry_now()).unwrap();
    let transport = ScriptedTransport::new(Vec::new());
    let api = client(scope, transport.clone()).with_retry_environment(
        ledger,
        RetryTestClock::new(),
        Arc::new(StillSleeper),
        Arc::new(ZeroJitter),
    );
    assert!(api.get(&["user"]).await.is_err());
    assert!(
        transport.requests.lock().unwrap().is_empty(),
        "a pre-existing cool-off must block the send, not merely react to a failed one"
    );
}

#[tokio::test]
async fn a_rate_limit_cooloff_reports_which_header_was_malformed() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "malformed-limit-header");
    let ledger = Arc::new(RateLimitLedger::new().unwrap());
    let mut seed_headers = HeaderMap::new();
    seed_headers.insert("retry-after", HeaderValue::from_static("30"));
    seed_headers.insert("x-ratelimit-limit", HeaderValue::from_static("not-a-number"));
    let seeded =
        ledger.observe(&scope, StatusCode::TOO_MANY_REQUESTS, &seed_headers, &retry_now()).unwrap();
    assert_eq!(seeded.header_faults, vec![RateLimitHeaderFault::Limit]);
    let transport = ScriptedTransport::new(Vec::new());
    let api = client(scope, transport.clone()).with_retry_environment(
        ledger,
        RetryTestClock::new(),
        Arc::new(StillSleeper),
        Arc::new(ZeroJitter),
    );
    let Err(error) = api.get(&["user"]).await else {
        panic!("an active cool-off must refuse the call before it is sent");
    };
    assert!(
        error.to_string().contains(RateLimitHeaderFault::Limit.label()),
        "the refusal must surface which rate-limit header was malformed, got: {error}"
    );
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_backward_clock_step_never_extends_the_retry_budget() {
    const RETRY_WAIT_SECONDS: u64 = 10;
    const FORWARD_SECONDS: i64 = MAX_CALL_DEADLINE_SECONDS as i64 - RETRY_WAIT_SECONDS as i64;
    const BACKWARD_SECONDS: i64 = 20;
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "clock-step");
    let transport = ScriptedTransport::new(vec![
        response_with(StatusCode::SERVICE_UNAVAILABLE, &[("retry-after", "250")]),
        response_with(StatusCode::SERVICE_UNAVAILABLE, &[("retry-after", "250")]),
        response(json!({"id": 1})),
    ]);
    let first_attempt = [0, FORWARD_SECONDS, FORWARD_SECONDS, BACKWARD_SECONDS];
    let retry_attempt = [BACKWARD_SECONDS; PRE_SEND_CLOCK_READS];
    let readings =
        [first_attempt.as_slice(), retry_attempt.as_slice(), retry_attempt.as_slice()].concat();
    let clock = SteppingClock::new(readings);
    let sleeper = RecordingSleeper::new();
    let api = client(scope, transport.clone()).with_retry_environment(
        Arc::new(RateLimitLedger::new().unwrap()),
        clock,
        sleeper.clone(),
        Arc::new(ZeroJitter),
    );
    assert!(api.get(&["user"]).await.is_ok());
    let waits = sleeper.waits();
    assert_eq!(waits.len(), 2, "expected exactly two retry waits, got {waits:?}");
    assert_eq!(waits[0], Duration::from_secs(RETRY_WAIT_SECONDS));
    assert_eq!(
        waits[1],
        Duration::from_secs(RETRY_WAIT_SECONDS),
        "a backward clock step must not restore retry budget the elapsed watermark already spent"
    );
    transport.assert_exhausted(3);
}

#[test]
fn a_response_status_classifies_whether_the_provider_could_have_processed_the_write() {
    let cases: Vec<(StatusCode, WriteDelivery)> = vec![
        (StatusCode::TOO_MANY_REQUESTS, WriteDelivery::Rejected),
        (StatusCode::SERVICE_UNAVAILABLE, WriteDelivery::Unconfirmed),
        (StatusCode::INTERNAL_SERVER_ERROR, WriteDelivery::Unconfirmed),
        (StatusCode::BAD_GATEWAY, WriteDelivery::Unconfirmed),
        (StatusCode::CREATED, WriteDelivery::Answered),
        (StatusCode::CONFLICT, WriteDelivery::Answered),
        (StatusCode::UNAUTHORIZED, WriteDelivery::Answered),
    ];
    for class in [WriteDelivery::Unconfirmed, WriteDelivery::Answered, WriteDelivery::Rejected] {
        assert!(
            cases.iter().any(|(_, delivery)| *delivery == class),
            "the status delivery table never exercises {class:?}"
        );
    }
    for (status, expected) in &cases {
        assert_eq!(status_delivery(*status), *expected, "status {status}");
    }
}

#[tokio::test]
async fn github_job_log_success_follows_redirect_and_strips_ansi_escapes() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let instance = scope.instance();
    let signed = "https://productionresultssa.blob.core.windows.net/logs/42.txt?sig=abc";
    let transport = ScriptedTransport::new(vec![
        response(github_repository(instance)),
        response_with(StatusCode::FOUND, &[("location", signed)]),
        text_response(StatusCode::OK, "\x1b[31mline one\x1b[0m\nline two\n"),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.lines.is_empty());
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.lines[0].text, "\x1b[31mline one\x1b[0m");
    assert_eq!(log.lines[1].text, "line two");
    assert!(!log.ansi_stripped);
    assert!(!log.truncated);
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[2].url().as_str(), signed);
    assert!(requests[2].headers().get(reqwest::header::AUTHORIZATION).is_none());
}

#[tokio::test]
async fn github_job_log_over_cap_body_is_truncated() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let instance = scope.instance();
    let oversized = oversized_job_log_body();
    assert!(oversized.len() > MAX_JOB_LOG_BODY_BYTES);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(instance)),
        text_response(StatusCode::OK, &oversized),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.lines.is_empty());
    assert!(log.truncated);
    assert_eq!(log.byte_length, oversized.len() as u64);
    let rebuilt_bytes: usize = log.lines.iter().map(|line| line.text.len() + 1).sum();
    assert!(rebuilt_bytes <= MAX_JOB_LOG_BODY_BYTES);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_job_log_auth_rejected_surfaces_provider_error() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let instance = scope.instance();
    let transport = ScriptedTransport::new(vec![
        response(github_repository(instance)),
        response_with(StatusCode::UNAUTHORIZED, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await;
    assert!(outcome.is_err());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_job_log_search_hits_are_bounded() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let instance = scope.instance();
    let body = needle_heavy_job_log_body(MAX_JOB_LOG_SEARCH_HITS + 50);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(instance)),
        text_response(StatusCode::OK, &body),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", Some("needle")).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.search_hits.is_empty());
    assert_eq!(log.search_hits.len(), MAX_JOB_LOG_SEARCH_HITS);
    assert!(log.search_hits_truncated);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_job_log_success_reads_trace_and_keeps_sgr_colour() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![text_response(
        StatusCode::OK,
        "\x1b[31mline one\x1b[0m\nline two\n",
    )]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.lines.is_empty());
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.lines[0].text, "\x1b[31mline one\x1b[0m");
    assert!(!log.ansi_stripped);
    assert!(!log.truncated);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_job_log_of_a_job_without_output_is_an_empty_available_log() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![text_response(StatusCode::OK, "")]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(log.lines.is_empty());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_job_log_over_cap_body_is_truncated() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let oversized = oversized_job_log_body();
    assert!(oversized.len() > MAX_JOB_LOG_BODY_BYTES);
    let transport = ScriptedTransport::new(vec![text_response(StatusCode::OK, &oversized)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.lines.is_empty());
    assert!(log.truncated);
    assert_eq!(log.byte_length, oversized.len() as u64);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_job_log_auth_rejected_surfaces_provider_error() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![response_with(StatusCode::UNAUTHORIZED, &[])]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await;
    assert!(outcome.is_err());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_job_log_search_hits_are_bounded() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let body = needle_heavy_job_log_body(MAX_JOB_LOG_SEARCH_HITS + 50);
    let transport = ScriptedTransport::new(vec![text_response(StatusCode::OK, &body)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", Some("needle")).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.search_hits.is_empty());
    assert_eq!(log.search_hits.len(), MAX_JOB_LOG_SEARCH_HITS);
    assert!(log.search_hits_truncated);
    transport.assert_exhausted(1);
}

fn gitlab_diff_response(path: &str, link: &str) -> TransportResult {
    let mut reply = response(json!([{
        "old_path":path,"new_path":path,"a_mode":"100644","b_mode":"100644",
        "diff":"@@ -1 +1 @@\n-old\n+new\n","collapsed":false,"too_large":false,
        "new_file":false,"renamed_file":false,"deleted_file":false,"generated_file":false
    }]))?;
    reply.headers.insert("link", HeaderValue::from_str(link).unwrap());
    Ok(reply)
}

// NGG-57: GitLab repeats path identity and the unidiff default in Link headers.
#[tokio::test]
async fn gitlab_diff_pages_preserve_provider_identity_and_default_query() {
    let deployments = [Deployment::Cloud, Deployment::SelfHosted];
    let expected = deployments.len();
    let mut checked = 0;
    for deployment in deployments {
        let scope = account_scope(ProviderKind::GitLab, deployment, "1");
        let endpoint =
            format!("{}/projects/42/merge_requests/7/diffs", scope.instance().origin().canonical());
        let page = |number| {
            format!("{endpoint}?id=42&merge_request_iid=7&page={number}&per_page=100&unidiff=false")
        };
        let transport = ScriptedTransport::new(vec![
            gitlab_diff_response(
                "first.rs",
                &format!(
                    "<{}>; rel=\"next\", <{}>; rel=\"first\", <{}>; rel=\"last\"",
                    page(2),
                    page(1),
                    page(2)
                ),
            ),
            gitlab_diff_response(
                "second.rs",
                &format!(
                    "<{}>; rel=\"prev\", <{}>; rel=\"first\", <{}>; rel=\"last\"",
                    page(1),
                    page(1),
                    page(2)
                ),
            ),
        ]);
        let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let first = adapter.changed_files(&identity(&scope), 7, PageCursor::First).await.unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.items[0].path, "first.rs");
        let second =
            adapter.changed_files(&identity(&scope), 7, first.cursor().unwrap()).await.unwrap();
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].path, "second.rs");
        assert!(second.next.is_none());
        transport.assert_exhausted(2);
        let requests = transport.requests.lock().unwrap();
        let first_query: std::collections::BTreeMap<_, _> =
            requests[0].url().query_pairs().into_owned().collect();
        let expected_query =
            [("id", "42"), ("merge_request_iid", "7"), ("per_page", "100"), ("unidiff", "false")]
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .into_iter()
                .collect();
        assert_eq!(first_query, expected_query);
        assert_eq!(requests[0].url().path(), Url::parse(&endpoint).unwrap().path());
        let expected = Url::parse(&page(2)).unwrap();
        assert_eq!(requests[1].url().path(), expected.path());
        let second_query: std::collections::BTreeMap<_, _> =
            requests[1].url().query_pairs().collect();
        assert_eq!(second_query, expected.query_pairs().collect());
        checked += 1;
    }
    assert_eq!(checked, expected);
}

#[tokio::test]
async fn gitlab_diff_pages_reject_changed_identity_defaults_and_endpoint() {
    let endpoint = "https://gitlab.com/api/v4/projects/42/merge_requests/7/diffs";
    let valid = format!("{endpoint}?id=42&merge_request_iid=7&page=2&per_page=100&unidiff=false");
    let mutations = [
        ("id=42", "id=43"),
        ("merge_request_iid=7", "merge_request_iid=8"),
        ("unidiff=false", "unidiff=true"),
        ("per_page=100", "per_page=1"),
        ("id=42&", ""),
        ("merge_request_iid=7&", ""),
        ("&unidiff=false", ""),
        ("per_page=100&", ""),
        ("/diffs?", "/versions?"),
        ("gitlab.com", "foreign.test"),
        ("id=42&", "id=42&id=42&"),
    ];
    let expected = mutations.len() * 2;
    let mut checked = 0;
    for (before, after) in mutations {
        let changed = valid.replace(before, after);
        assert_ne!(changed, valid);
        let url = Url::parse(&changed).unwrap();
        let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(Vec::new());
        let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        assert!(adapter.changed_files(&identity(&scope), 7, PageCursor::Next(url)).await.is_err());
        assert_eq!(transport.requests.lock().unwrap().len(), 0);
        assert!(transport.replies.lock().unwrap().is_empty());
        checked += 1;
        let transport = ScriptedTransport::new(vec![gitlab_diff_response(
            "first.rs",
            &format!("<{changed}>; rel=\"next\""),
        )]);
        let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        assert!(adapter.changed_files(&identity(&scope), 7, PageCursor::First).await.is_err());
        transport.assert_exhausted(1);
        checked += 1;
    }
    assert_eq!(checked, expected);
}

#[tokio::test]
async fn gitlab_renamed_project_is_found_by_id_after_a_permanent_redirect_that_is_not_followed() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let redirect_target = "https://evil.test/api/v4/projects/stolen";
    let transport = ScriptedTransport::new(vec![
        response_with(StatusCode::MOVED_PERMANENTLY, &[("location", redirect_target)]),
        response(json!({
            "id": 42,
            "path_with_namespace": "group/subgroup/renamed",
            "web_url": "https://gitlab.com/group/subgroup/renamed"
        })),
    ]);
    let gitlab = GitlabAdapter::new(client(scope, transport.clone())).unwrap();
    let stale = gitlab
        .repository(&RepositoryLocator::parse("group/subgroup/project").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(stale, Error::ProviderResponse { status_code: 301, .. }));
    let found = gitlab.repository_by_remote_id(&RemoteRepositoryId::from_number(42)).await.unwrap();
    assert_eq!(found.full_path, "group/subgroup/renamed");
    assert_eq!(found.remote_id, RemoteRepositoryId::from_number(42));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    let paths: Vec<&str> = requests.iter().map(|request| request.url().path()).collect();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].ends_with("/projects/group%2Fsubgroup%2Fproject"));
    assert!(paths[1].ends_with("/projects/42"));
    assert!(requests.iter().all(|request| request.url().host_str() == Some("gitlab.com")));
}

#[tokio::test]
async fn gitlab_lookup_by_id_rejects_a_project_with_another_numeric_id() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![response(json!({
        "id": 43,
        "path_with_namespace": "group/subgroup/renamed",
        "web_url": "https://gitlab.com/group/subgroup/renamed"
    }))]);
    let gitlab = GitlabAdapter::new(client(scope, transport.clone())).unwrap();
    let outcome = gitlab.repository_by_remote_id(&RemoteRepositoryId::from_number(42)).await;
    assert!(matches!(outcome, Err(Error::ProviderResponseField { .. })));
    transport.assert_exhausted(1);
}

#[test]
fn gitlab_account_compatibility_reports_the_verdict_and_the_unavailable_capabilities() {
    use shared_types::provider::{
        ProviderCapability, ProviderCompatibilityVerdict, ProviderDeployment,
    };
    let cases = [
        (ProviderDeployment::Cloud, None, ProviderCompatibilityVerdict::Compatible),
        (
            ProviderDeployment::SelfHosted,
            Some("18.0.0-ee"),
            ProviderCompatibilityVerdict::Compatible,
        ),
        (
            ProviderDeployment::SelfHosted,
            Some("17.11.2"),
            ProviderCompatibilityVerdict::BelowMinimum,
        ),
        (ProviderDeployment::SelfHosted, None, ProviderCompatibilityVerdict::Unverified),
    ];
    let mut checked = 0;
    for (deployment, release, expected) in cases {
        let report = gitlab::account_compatibility(deployment, release).unwrap();
        assert_eq!(report.verdict, expected);
        assert_eq!(report.minimum_version, "18.0");
        assert_eq!(report.server_version.as_deref(), release);
        let unavailable: std::collections::BTreeSet<_> =
            report.unavailable_capabilities.iter().copied().collect();
        let expected: std::collections::BTreeSet<_> = [
            ProviderCapability::ReviewSummaries,
            ProviderCapability::CheckRuns,
            ProviderCapability::TeamMembership,
            ProviderCapability::NativeStacks,
        ]
        .into_iter()
        .collect();
        assert_eq!(unavailable.len(), report.unavailable_capabilities.len());
        assert_eq!(
            report.unavailable_capabilities.len(),
            gitlab::GITLAB_UNAVAILABLE_CAPABILITIES.len()
        );
        assert!(!unavailable.is_empty());
        assert_eq!(unavailable, expected);
        checked += 1;
    }
    assert_eq!(checked, cases.len());
}

#[test]
fn gitlab_assess_and_account_compatibility_agree_on_every_server_version() {
    use providers::contract::capability::ServerVersion;
    use shared_types::provider::{ProviderCompatibilityVerdict, ProviderDeployment};
    let cases = [
        (ServerVersion::Cloud, ProviderDeployment::Cloud, None),
        (
            ServerVersion::SelfHosted { release: "18.0.0-ee".to_owned() },
            ProviderDeployment::SelfHosted,
            Some("18.0.0-ee"),
        ),
        (ServerVersion::Undisclosed, ProviderDeployment::SelfHosted, None),
    ];
    let case_count = cases.len();
    let mut checked = 0;
    for (version, deployment, release) in cases {
        let expected = gitlab::account_compatibility(deployment, release).unwrap();
        let assessed = gitlab::GitlabCompatibility::assess(version).unwrap();
        assert_eq!(assessed.verdict, expected.verdict);
        assert_eq!(assessed.report(), expected);
        checked += 1;
    }
    assert_eq!(checked, case_count);
    let undisclosed = gitlab::GitlabCompatibility::assess(ServerVersion::Undisclosed).unwrap();
    assert_eq!(undisclosed.verdict, ProviderCompatibilityVerdict::Unverified);
}

#[test]
fn gitlab_assess_refuses_only_a_release_below_the_minimum() {
    use providers::contract::capability::ServerVersion;
    let below = gitlab::GitlabCompatibility::assess(ServerVersion::SelfHosted {
        release: "17.11.2".to_owned(),
    });
    assert!(matches!(below, Err(Error::ProviderVersionBelowMinimum { .. })));
}

mod github_merge_controls {
    use super::*;
    use shared_types::provider::{
        ProviderMergeMethod as MergeMethod, ProviderMergeMode as Mode,
        ProviderPullRequestAction as Action,
    };

    fn probe() -> Value {
        json!({"data":{
            "viewer":{"databaseId":1},
            "repository":{
                "databaseId":42,"viewerPermission":"WRITE","autoMergeAllowed":true,
                "mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":true,
                "pullRequest":{
                    "number":7,"id":"PR_test","headRefOid":HEAD,"state":"OPEN","isDraft":false,
                    "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE","isInMergeQueue":false,
                    "isMergeQueueEnabled":false,"viewerCanEnableAutoMerge":true,
                    "viewerCanDisableAutoMerge":false,"viewerCanMergeAsAdmin":false,
                    "autoMergeRequest":null,
                    "baseRef":{"rules":{"pageInfo":{"hasNextPage":false},"nodes":[
                        {"kind":"PULL_REQUEST","parameters":{"__typename":"PullRequestParameters",
                            "allowedMergeMethods":["SQUASH","MERGE"]}}
                    ]},"refUpdateRule":{"requiresLinearHistory":true}}
                }
            }
        }})
    }

    fn adapter(replies: Vec<Value>) -> (GithubAdapter, RepositoryIdentity, Arc<ScriptedTransport>) {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(replies.into_iter().map(response).collect());
        let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        (github, identity(&scope), transport)
    }

    #[tokio::test]
    async fn queue_and_auto_merge_take_precedence_over_direct_merge() {
        let mut current = probe();
        let mut responses = vec![current.clone()];
        current["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["viewerCanEnableAutoMerge"] = json!(false);
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
            json!({"mergeMethod":"SQUASH"});
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["viewerCanDisableAutoMerge"] = json!(true);
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["isInMergeQueue"] = json!(true);
        responses.push(current.clone());
        current["data"]["repository"]["viewerPermission"] = json!("READ");
        responses.push(current);
        let (github, repo, transport) = adapter(responses);
        let expected = [
            Mode::Direct,
            Mode::Enqueue,
            Mode::EnableAutoQueue,
            Mode::Blocked,
            Mode::Blocked,
            Mode::DisableAuto,
            Mode::Dequeue,
            Mode::Blocked,
        ];
        for mode in expected {
            let options = github.merge_options(&repo, 7, HEAD).await.unwrap();
            assert_eq!(options.mode, mode);
            if matches!(mode, Mode::Direct | Mode::EnableAuto) {
                assert_eq!(options.methods, [MergeMethod::Squash]);
            }
        }
        transport.assert_exhausted(expected.len());
    }

    #[tokio::test]
    async fn blocked_branch_offers_admin_direct_merge_only_to_viewers_who_can_merge_as_admin() {
        let mut blocked = probe();
        blocked["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        blocked["data"]["repository"]["pullRequest"]["viewerCanEnableAutoMerge"] = json!(false);
        let mut admin = blocked.clone();
        admin["data"]["repository"]["pullRequest"]["viewerCanMergeAsAdmin"] = json!(true);
        blocked["data"]["repository"]["pullRequest"]["viewerCanMergeAsAdmin"] = json!(false);
        let (github, repo, transport) = adapter(vec![admin, blocked]);
        let granted = github.merge_options(&repo, 7, HEAD).await.unwrap();
        assert!(granted.admin_direct);
        assert_eq!(granted.mode, Mode::Blocked);
        assert_eq!(granted.methods, [MergeMethod::Squash]);
        let denied = github.merge_options(&repo, 7, HEAD).await.unwrap();
        assert!(!denied.admin_direct);
        assert_eq!(denied.mode, Mode::Blocked);
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn auto_merge_and_queue_keep_their_mode_and_carry_admin_direct() {
        let mut auto = probe();
        auto["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        auto["data"]["repository"]["pullRequest"]["viewerCanMergeAsAdmin"] = json!(true);
        let mut queue = auto.clone();
        queue["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        let (github, repo, transport) = adapter(vec![auto, queue]);
        let enable_auto = github.merge_options(&repo, 7, HEAD).await.unwrap();
        assert_eq!(enable_auto.mode, Mode::EnableAuto);
        assert!(enable_auto.admin_direct);
        let enable_queue = github.merge_options(&repo, 7, HEAD).await.unwrap();
        assert_eq!(enable_queue.mode, Mode::EnableAutoQueue);
        assert!(enable_queue.admin_direct);
        assert_eq!(enable_queue.methods, [MergeMethod::Squash]);
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn incomplete_rules_never_offer_a_direct_merge() {
        let mut missing = probe();
        missing["data"]["repository"]["pullRequest"]["baseRef"]["rules"] = Value::Null;
        let mut truncated = probe();
        truncated["data"]["repository"]["pullRequest"]["baseRef"]["rules"]["pageInfo"]["hasNextPage"] =
            json!(true);
        let (github, repo, transport) = adapter(vec![missing, truncated]);
        for _ in 0..2 {
            assert!(github.merge_options(&repo, 7, HEAD).await.is_err());
        }
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn github_merge_actions_recheck_the_authenticated_target_and_validate_receipts() {
        let enable = Action::EnableAutoMerge { method: Some(MergeMethod::Squash) };
        let mut blocked = probe();
        blocked["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        let mut enabled = blocked.clone();
        enabled["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
            json!({"mergeMethod":"SQUASH"});
        enabled["data"]["repository"]["pullRequest"]["viewerCanDisableAutoMerge"] = json!(true);
        let mut ready = probe();
        ready["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        let mut queued = ready.clone();
        queued["data"]["repository"]["pullRequest"]["isInMergeQueue"] = json!(true);
        let mut waiting = blocked.clone();
        waiting["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        let cases = [
            (
                Action::EnableAutoMerge { method: None },
                waiting,
                "enablePullRequestAutoMerge",
                json!({"pullRequest":{"id":"PR_test","headRefOid":HEAD,"autoMergeRequest":{"mergeMethod":"REBASE"}}}),
            ),
            (
                enable,
                blocked.clone(),
                "enablePullRequestAutoMerge",
                json!({"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"autoMergeRequest":{"mergeMethod":"SQUASH"}}}),
            ),
            (
                Action::DisableAutoMerge,
                enabled,
                "disablePullRequestAutoMerge",
                json!({"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"autoMergeRequest":null,"viewerCanDisableAutoMerge":false}}),
            ),
            (
                Action::Enqueue,
                ready,
                "enqueuePullRequest",
                json!({"mergeQueueEntry":{"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"isInMergeQueue":true}}}),
            ),
            (
                Action::Dequeue,
                queued,
                "dequeuePullRequest",
                json!({"mergeQueueEntry":{"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"isInMergeQueue":false}}}),
            ),
        ];
        for (action, state, operation, receipt) in cases {
            let (github, repo, transport) =
                adapter(vec![state, json!({"data":{(operation):receipt}})]);
            let outcome = github.pull_request_action(&repo, 7, HEAD, &action).await.unwrap();
            assert!(matches!(outcome, WriteOutcome::Confirmed(())));
            transport.assert_exhausted(2);
            let requests = transport.requests.lock().unwrap();
            assert!(requests.iter().all(|request| request.url().path() == "/graphql"));
            let body: Value =
                serde_json::from_slice(requests[1].body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body["variables"]["pullRequestId"], "PR_test");
            if matches!(action, Action::EnableAutoMerge { .. } | Action::Enqueue) {
                assert_eq!(body["variables"]["expectedHeadOid"], HEAD);
            }
            if let Action::EnableAutoMerge { method } = action {
                assert_eq!(body["variables"]["mergeMethod"], json!(method.map(|_| "SQUASH")));
            }
        }
        let (github, repo, transport) = adapter(vec![
            blocked,
            json!({"data":{"enablePullRequestAutoMerge":{"pullRequest":{
            "id":"PR_other","headRefOid":HEAD,"autoMergeRequest":{"mergeMethod":"SQUASH"}}}}}),
        ]);
        let result = github
            .pull_request_action(
                &repo,
                7,
                HEAD,
                &Action::EnableAutoMerge { method: Some(MergeMethod::Squash) },
            )
            .await
            .unwrap();
        assert!(matches!(result, WriteOutcome::Uncertain { .. }));
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn stale_or_disallowed_actions_never_dispatch_a_mutation() {
        let mut state = probe();
        state["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        let mut wrong_viewer = state.clone();
        wrong_viewer["data"]["viewer"]["databaseId"] = json!(2);
        let mut wrong_repo = state.clone();
        wrong_repo["data"]["repository"]["databaseId"] = json!(43);
        for (data, head, method) in [
            (wrong_viewer, HEAD, MergeMethod::Squash),
            (wrong_repo, HEAD, MergeMethod::Squash),
            (state.clone(), BASE, MergeMethod::Squash),
            (state, HEAD, MergeMethod::Merge),
            (probe(), HEAD, MergeMethod::Squash),
        ] {
            let (github, repo, transport) = adapter(vec![data]);
            let result = github
                .pull_request_action(
                    &repo,
                    7,
                    head,
                    &Action::EnableAutoMerge { method: Some(method) },
                )
                .await;
            assert!(matches!(result, Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })));
            transport.assert_exhausted(1);
        }
        let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(Vec::new());
        let gitlab = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        assert!(
            gitlab.pull_request_action(&identity(&scope), 7, HEAD, &Action::Enqueue).await.is_err()
        );
        assert_eq!(transport.requests.lock().unwrap().len(), 0);
    }
}

#[tokio::test]
async fn github_description_images_keep_their_full_resolution() {
    use providers::github_blob::{BlobImage, DescriptionImage};

    const WIDTH: u32 = 2_400;
    const HEIGHT: u32 = 1_800;
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let mut buffer = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(WIDTH, HEIGHT)
        .write_to(&mut buffer, image::ImageFormat::Png)
        .unwrap();
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: buffer.into_inner(),
        }),
    ]);
    let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let source = DescriptionImage::Blob(
        BlobImage::parse("https://github.com/group/project/blob/main/big.png", None).unwrap(),
    );
    let bytes = github.description_image(&identity(&scope), &source).await.unwrap();
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (WIDTH, HEIGHT));
}

#[tokio::test]
async fn github_description_blobs_use_scoped_raw_bytes_and_never_forward_credentials() {
    use providers::github_blob::{BlobImage, DescriptionImage};

    let invalid = [
        "https://github.com.invalid/group/project/blob/main/file.png",
        "https://github.com@other.example/group/project/blob/main/file.png",
        "https://github.com/group/project/blob/main/%2e%2e/secret.png",
        "https://github.com/group/project/blob/main/a%2F..%2Fsecret.png",
        "https://github.com/group/project/blob/main/%5cfile.png",
        "https://github.com/group/project/tree/main/file.png",
        "https://github.com/group/project/blob/main",
        "http://github.com/group/project/blob/main/file.png",
    ];
    assert_eq!(invalid.len(), 8);
    for url in invalid {
        assert!(BlobImage::parse(url, None).is_none(), "{url}");
    }
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let repository = identity(&scope);
    let mut buffer = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(3, 2).write_to(&mut buffer, image::ImageFormat::Png).unwrap();
    let png = buffer.into_inner();
    let image_response = || {
        Ok(HttpResponse { status: StatusCode::OK, headers: HeaderMap::new(), body: png.clone() })
    };
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        image_response(),
        image_response(),
        response_with(StatusCode::FOUND, &[("location", "https://external.example/file.png")]),
        response(json!({"error":"not an image"})),
    ]);
    let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert_eq!(
        BlobImage::parse("https://github.com/group/project/blob/release%2Fv1/p.png", Some("main"))
            .expect("encoded slash in ref"),
        BlobImage::parse(
            "https://github.com/group/project/blob/release/v1/p.png",
            Some("release/v1")
        )
        .expect("known head branch")
    );
    assert_ne!(
        BlobImage::parse("https://github.com/group/project/blob/release%2Fv1/p.png", None),
        BlobImage::parse("https://github.com/group/project/blob/release/v1/p.png", None)
    );
    let private = BlobImage::parse(
        "https://github.com/Group/project/blob/feature/one/docs/my%20screen.png?raw=1#view",
        Some("feature/one"),
    )
    .unwrap();
    let public =
        BlobImage::parse("https://github.com/other/assets/blob/main/logo.png?token=redacted", None)
            .unwrap();
    let private = DescriptionImage::Blob(private);
    let public = DescriptionImage::Blob(public);
    for source in [&private, &public] {
        let bytes = github.description_image(&repository, source).await.unwrap();
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((image.width(), image.height()), (3, 2));
    }
    assert!(github.description_image(&repository, &public).await.is_err());
    assert!(github.description_image(&repository, &public).await.is_err());
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(
        requests[1].url().as_str(),
        "https://api.github.com/repositories/42/contents/docs/my%20screen.png?ref=feature%2Fone"
    );
    assert_eq!(requests[1].headers()["accept"], "application/vnd.github.raw+json");
    assert!(requests[1].headers().contains_key("authorization"));
    for request in &requests[2..] {
        assert_eq!(
            request.url().as_str(),
            "https://raw.githubusercontent.com/other/assets/main/logo.png"
        );
        assert!(!request.headers().contains_key("authorization"));
    }
}

#[test]
fn job_log_searches_only_displayed_body() {
    use providers::contract::dto::JobLog;
    let raw = "2026-12-22T10:00:00Z ##[warning] \x1b[38:2::255:0:0mvisible\x1b[0m\n##[endgroup]";
    let log = JobLog::build("job".into(), raw.as_bytes().to_vec(), Some("visible")).unwrap();
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.search_hits.len(), 1);
    assert_eq!(log.search_hits[0].column, 1);
    for query in ["2026", "warning", "endgroup"] {
        let hidden = JobLog::build("job".into(), raw.as_bytes().to_vec(), Some(query)).unwrap();
        assert_eq!(hidden.lines.len(), 2);
        assert!(hidden.search_hits.is_empty(), "{query}");
    }
}

#[test]
fn job_log_preserves_colon_rgb() {
    let raw = "\x1b[38:2::255:0:0mvisible\x1b[0m";
    let log = JobLog::build("job".into(), raw.as_bytes().to_vec(), None).unwrap();
    assert_eq!(log.lines.len(), 1);
    assert_eq!(log.lines[0].text, raw);
    assert!(!log.ansi_stripped);
}

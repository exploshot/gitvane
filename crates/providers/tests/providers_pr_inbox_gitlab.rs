use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
    inbox::{PullRequestInboxCursor, PullRequestInboxPage},
    sync::PullRequestSyncState,
    time::{Clock, SleepFuture, Sleeper},
};
use providers::gitlab::GitlabAdapter;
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
use shared_types::{MAX_PR_INBOX_PAGES_PER_BUCKET, PrInboxBucket, PrInboxStateScope};

const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NOW_SECONDS: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const ACCOUNT: &str = "12345";
const ACCOUNT_ID: u64 = 12_345;
const CLOUD_API: &str = "https://gitlab.com/api/v4";
const CLOUD_WEB: &str = "https://gitlab.com";
const SELF_MANAGED_API: &str = "https://git.internal.example/gitlab/api/v4";
const SELF_MANAGED_WEB: &str = "https://git.internal.example/gitlab";
const AUTHORED_URL: &str = "https://gitlab.com/api/v4/merge_requests?per_page=100&state=opened&scope=created_by_me&non_archived=true&order_by=created_at&sort=desc";
const REVIEW_REQUESTED_URL: &str = "https://gitlab.com/api/v4/merge_requests?per_page=100&state=opened&scope=all&reviewer_id=12345&non_archived=true&order_by=created_at&sort=desc";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().iter().map(|request| request.url().to_string()).collect()
    }

    fn assert_exhausted(&self, expected_requests: usize) {
        let population = self.requests.lock().unwrap().len();
        assert!(population >= 1);
        assert_eq!(population, expected_requests);
        assert!(self.replies.lock().unwrap().is_empty());
    }

    fn assert_zero_requests(&self) {
        assert_eq!(self.requests.lock().unwrap().len(), 0);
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

struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct AdvancingSleeper {
    clock: Arc<TestClock>,
}

impl Sleeper for AdvancingSleeper {
    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        self.clock.0.fetch_add(duration.as_secs() as i64, Ordering::SeqCst);
        Box::pin(async {})
    }
}

struct TestJitter;

impl Jitter for TestJitter {
    fn millis_upto(&self, _ceiling_millis: u64) -> Result<u64> {
        Ok(0)
    }
}

fn scope_at(api: &str, web: &str, deployment: Deployment) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        deployment,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    );
    AccountScope::new(instance, AccountId::new(ACCOUNT).unwrap())
}

fn cloud_scope() -> AccountScope {
    scope_at(CLOUD_API, CLOUD_WEB, Deployment::Cloud)
}

fn adapter(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> GitlabAdapter {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(NOW_SECONDS)));
    let sleeper = Arc::new(AdvancingSleeper { clock: clock.clone() });
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh)
        .unwrap()
        .with_retry_environment(
            Arc::new(RateLimitLedger::new().unwrap()),
            clock,
            sleeper,
            Arc::new(TestJitter),
        );
    GitlabAdapter::new(client).unwrap()
}

fn reply(status: StatusCode, body: Value, headers: &[(&str, &str)]) -> TransportResult {
    let mut header_map = HeaderMap::new();
    for (name, value) in headers {
        header_map.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(HttpResponse { status, headers: header_map, body: serde_json::to_vec(&body).unwrap() })
}

fn ok(items: Value) -> TransportResult {
    reply(StatusCode::OK, items, &[])
}

fn ok_with_next(items: Value, next: &str) -> TransportResult {
    let link = format!("<{next}>; rel=\"next\"");
    reply(StatusCode::OK, items, &[("link", &link)])
}

fn merge_request(id: i64, iid: u32, project_id: u64, full_path: &str, draft: bool) -> Value {
    json!({
        "id": id,
        "iid": iid,
        "project_id": project_id,
        "target_project_id": project_id,
        "source_project_id": project_id,
        "title": format!("MR {iid}"),
        "state": "opened",
        "draft": draft,
        "sha": OID_A,
        "author": { "id": ACCOUNT_ID, "username": "marc" },
        "reviewers": [{ "id": ACCOUNT_ID, "username": "marc" }],
        "labels": [],
        "references": {
            "short": format!("!{iid}"),
            "relative": format!("!{iid}"),
            "full": format!("{full_path}!{iid}"),
        },
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z",
    })
}

async fn fetch(
    adapter: &GitlabAdapter,
    bucket: PrInboxBucket,
    cursor: PullRequestInboxCursor,
) -> Result<PullRequestInboxPage> {
    adapter
        .list_pull_request_inbox_page(bucket, cursor)
        .await
        .and_then(|outcome| outcome.into_available())
}

async fn fetch_first(
    adapter: &GitlabAdapter,
    bucket: PrInboxBucket,
) -> Result<PullRequestInboxPage> {
    fetch(
        adapter,
        bucket,
        PullRequestInboxCursor::first(adapter.scope(), bucket, PrInboxStateScope::Open),
    )
    .await
}

fn assert_validation(result: Result<PullRequestInboxPage>) {
    assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
}

#[tokio::test]
async fn the_authored_bucket_requests_open_non_archived_merge_requests_created_by_me() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![ok(json!([]))]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    assert_eq!(page.items().len(), 0);
    assert!(page.next().is_none());
    assert_eq!(transport.urls(), vec![AUTHORED_URL.to_owned()]);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn the_review_requested_bucket_filters_by_the_account_reviewer_id() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![ok(json!([]))]);
    let adapter = adapter(&scope, transport.clone());

    fetch_first(&adapter, PrInboxBucket::ReviewRequested).await.unwrap();

    assert_eq!(transport.urls(), vec![REVIEW_REQUESTED_URL.to_owned()]);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn merge_requests_in_two_projects_map_to_two_inbox_items() {
    let scope = cloud_scope();
    let items = json!([
        merge_request(900, 7, 42, "group/project", false),
        merge_request(901, 3, 43, "group/sub/tool", true),
    ]);
    let transport = ScriptedTransport::new(vec![ok(items)]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();

    assert_eq!(page.items().len(), 2);
    let repositories: BTreeSet<(String, String)> = page
        .items()
        .iter()
        .map(|inbox| {
            (
                inbox.repository.remote_id().as_str().to_owned(),
                inbox.repository.locator().full_path(),
            )
        })
        .collect();
    assert_eq!(repositories.len(), 2);
    assert!(repositories.contains(&("42".to_owned(), "group/project".to_owned())));
    assert!(repositories.contains(&("43".to_owned(), "group/sub/tool".to_owned())));
    let drafts = page.items().iter().filter(|inbox| inbox.is_draft).count();
    assert_eq!(drafts, 1);
    let first = &page.items()[0];
    assert_eq!(first.item.number, 7);
    assert_eq!(first.item.state, PullRequestSyncState::Open);
    assert_eq!(first.item.head_oid, OID_A);
    assert_eq!(first.item.base_oid, None);
    assert!(page.next().is_none());
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_link_header_yields_a_page_cursor_and_the_walk_ends_without_one() {
    let scope = cloud_scope();
    let next = format!("{AUTHORED_URL}&page=2");
    let transport = ScriptedTransport::new(vec![
        ok_with_next(json!([merge_request(900, 1, 42, "group/project", false)]), &next),
        ok(json!([merge_request(901, 2, 42, "group/project", false)])),
    ]);
    let adapter = adapter(&scope, transport.clone());

    let first = fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();
    let cursor = first.next().cloned().unwrap();
    assert_eq!(cursor.checkpoint(), Some("2"));
    assert_eq!(cursor.bucket(), PrInboxBucket::Authored);

    let second = fetch(&adapter, PrInboxBucket::Authored, cursor).await.unwrap();

    assert_eq!(second.items().len(), 1);
    assert!(second.next().is_none());
    let urls = transport.urls();
    assert_eq!(urls.len(), 2);
    assert_eq!(urls[1], format!("{AUTHORED_URL}&page=2"));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn the_page_after_the_cap_is_emitted_as_a_truncation_cursor() {
    let scope = cloud_scope();
    let after_cap = (MAX_PR_INBOX_PAGES_PER_BUCKET + 1).to_string();
    let next = format!("{AUTHORED_URL}&page={after_cap}");
    let transport = ScriptedTransport::new(vec![ok_with_next(
        json!([merge_request(900, 1, 42, "group/project", false)]),
        &next,
    )]);
    let adapter = adapter(&scope, transport.clone());
    let cursor = PullRequestInboxCursor::next(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        &MAX_PR_INBOX_PAGES_PER_BUCKET.to_string(),
    )
    .unwrap();

    let page = fetch(&adapter, PrInboxBucket::Authored, cursor).await.unwrap();

    assert_eq!(page.items().len(), 1);
    let next_cursor = page.next().expect("page 10 must expose the truncation cursor");
    assert_eq!(next_cursor.checkpoint(), Some(after_cap.as_str()));
    let urls = transport.urls();
    assert!(!urls.is_empty());
    assert_eq!(urls, vec![format!("{AUTHORED_URL}&page={MAX_PR_INBOX_PAGES_PER_BUCKET}")]);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_cursor_for_another_bucket_is_refused_without_a_request() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![]);
    let adapter = adapter(&scope, transport.clone());
    let cursor = PullRequestInboxCursor::first(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
    );

    assert_validation(fetch(&adapter, PrInboxBucket::ReviewRequested, cursor).await);
    transport.assert_zero_requests();
}

#[tokio::test]
async fn a_self_managed_instance_keeps_its_base_path_across_pages() {
    let scope = scope_at(SELF_MANAGED_API, SELF_MANAGED_WEB, Deployment::SelfHosted);
    let first_url = "https://git.internal.example/gitlab/api/v4/merge_requests?per_page=100&state=opened&scope=all&reviewer_id=12345&non_archived=true&order_by=created_at&sort=desc";
    let next = format!("{first_url}&page=2");
    let transport = ScriptedTransport::new(vec![
        ok_with_next(json!([merge_request(900, 1, 42, "platform/api", false)]), &next),
        ok(json!([])),
    ]);
    let adapter = adapter(&scope, transport.clone());

    let first = fetch_first(&adapter, PrInboxBucket::ReviewRequested).await.unwrap();
    let cursor = first.next().cloned().unwrap();
    fetch(&adapter, PrInboxBucket::ReviewRequested, cursor).await.unwrap();

    assert_eq!(first.items().len(), 1);
    assert_eq!(transport.urls(), vec![first_url.to_owned(), next]);
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_next_link_leaving_the_self_managed_base_path_is_rejected() {
    let scope = scope_at(SELF_MANAGED_API, SELF_MANAGED_WEB, Deployment::SelfHosted);
    let escaped = "https://git.internal.example/api/v4/merge_requests?per_page=100&state=opened&scope=created_by_me&non_archived=true&order_by=created_at&sort=desc&page=2";
    let transport = ScriptedTransport::new(vec![ok_with_next(
        json!([merge_request(900, 1, 42, "platform/api", false)]),
        escaped,
    )]);
    let adapter = adapter(&scope, transport.clone());

    assert_validation(fetch_first(&adapter, PrInboxBucket::Authored).await);
    transport.assert_exhausted(1);
}

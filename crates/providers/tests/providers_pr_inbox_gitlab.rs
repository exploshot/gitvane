use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    },
    inbox::{PullRequestInboxCursor, PullRequestInboxPage},
    sync::{PullRequestSyncCursor, PullRequestSyncState},
    time::{Clock, SleepFuture, Sleeper},
};
use providers::gitlab::{GitlabAdapter, parse_change_request};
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
const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const NOW_SECONDS: i64 = 1_700_000_000;
const FIXTURE_TOKEN: &str = "fixture-token-never-live";
const ACCOUNT: &str = "12345";
const ACCOUNT_ID: u64 = 12_345;
const OTHER_USER_ID: u64 = 777;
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
async fn both_buckets_exclude_archived_projects_and_keep_drafts() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![ok(json!([])), ok(json!([]))]);
    let adapter = adapter(&scope, transport.clone());

    fetch_first(&adapter, PrInboxBucket::Authored).await.unwrap();
    fetch_first(&adapter, PrInboxBucket::ReviewRequested).await.unwrap();

    let urls = transport.urls();
    assert_eq!(urls.len(), 2);
    let archived_filtered = urls.iter().filter(|url| url.contains("non_archived=true")).count();
    let draft_filtered =
        urls.iter().filter(|url| url.contains("draft=") || url.contains("wip=")).count();
    assert_eq!(archived_filtered, 2);
    assert_eq!(draft_filtered, 0);
    transport.assert_exhausted(2);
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
async fn a_review_requested_page_maps_items_that_name_the_account_as_reviewer() {
    let scope = cloud_scope();
    let mut node = merge_request(900, 7, 42, "group/project", false);
    node["author"] = json!({ "id": OTHER_USER_ID, "username": "someone" });
    node["diff_refs"] = json!({ "head_sha": OID_A, "base_sha": OID_B, "start_sha": OID_B });
    let transport = ScriptedTransport::new(vec![ok(json!([node]))]);
    let adapter = adapter(&scope, transport.clone());

    let page = fetch_first(&adapter, PrInboxBucket::ReviewRequested).await.unwrap();

    assert_eq!(page.items().len(), 1);
    assert_eq!(page.items()[0].item.author.as_deref(), Some("someone"));
    assert_eq!(page.items()[0].item.base_oid.as_deref(), Some(OID_B));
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
async fn a_cursor_beyond_the_page_cap_is_refused_without_a_request() {
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![]);
    let adapter = adapter(&scope, transport.clone());
    let beyond = (MAX_PR_INBOX_PAGES_PER_BUCKET + 1).to_string();
    let cursors = ["1", "0", "02", beyond.as_str(), "x"];

    for checkpoint in cursors {
        let cursor = PullRequestInboxCursor::next(
            adapter.scope(),
            PrInboxBucket::Authored,
            PrInboxStateScope::Open,
            checkpoint,
        )
        .unwrap();
        assert_validation(fetch(&adapter, PrInboxBucket::Authored, cursor).await);
    }

    assert_eq!(cursors.len(), 5);
    transport.assert_zero_requests();
}

#[tokio::test]
async fn a_next_link_beyond_the_page_cap_is_refused_before_emitting_a_cursor() {
    let scope = cloud_scope();
    let beyond = MAX_PR_INBOX_PAGES_PER_BUCKET + 1;
    let next = format!("{AUTHORED_URL}&page={beyond}");
    let transport = ScriptedTransport::new(vec![ok_with_next(json!([]), &next)]);
    let adapter = adapter(&scope, transport.clone());

    assert_validation(fetch_first(&adapter, PrInboxBucket::Authored).await);
    transport.assert_exhausted(1);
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
async fn a_link_header_repeating_the_current_page_is_rejected() {
    let scope = cloud_scope();
    let repeated = format!("{AUTHORED_URL}&page=2");
    let transport = ScriptedTransport::new(vec![ok_with_next(
        json!([merge_request(900, 1, 42, "group/project", false)]),
        &repeated,
    )]);
    let adapter = adapter(&scope, transport.clone());
    let cursor = PullRequestInboxCursor::next(
        adapter.scope(),
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        "2",
    )
    .unwrap();

    assert_validation(fetch(&adapter, PrInboxBucket::Authored, cursor).await);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn malformed_merge_request_payloads_are_rejected() {
    let base = merge_request(900, 7, 42, "group/project", false);
    let mut missing_suffix = base.clone();
    missing_suffix["references"]["full"] = json!("group/project");
    let mut wrong_suffix = base.clone();
    wrong_suffix["references"]["full"] = json!("group/project!8");
    let mut traversal = base.clone();
    traversal["references"]["full"] = json!("group/../secrets!7");
    let mut missing_references = base.clone();
    missing_references.as_object_mut().unwrap().remove("references");
    let mut missing_draft = base.clone();
    missing_draft.as_object_mut().unwrap().remove("draft");
    let mut foreign_target = base.clone();
    foreign_target["target_project_id"] = json!(99);
    let mut zero_project = base.clone();
    zero_project["project_id"] = json!(0);
    zero_project["target_project_id"] = json!(0);
    let mut merged = base.clone();
    merged["state"] = json!("merged");
    let mut foreign_author = base.clone();
    foreign_author["author"] = json!({ "id": OTHER_USER_ID, "username": "someone" });
    let mut bad_sha = base.clone();
    bad_sha["sha"] = json!("not-a-sha");
    let duplicate = json!([base.clone(), base.clone()]);
    let cases = vec![
        json!([missing_suffix]),
        json!([wrong_suffix]),
        json!([traversal]),
        json!([missing_references]),
        json!([missing_draft]),
        json!([foreign_target]),
        json!([zero_project]),
        json!([merged]),
        json!([foreign_author]),
        json!([bad_sha]),
        json!(["not an object"]),
        json!({ "message": "not a list" }),
        duplicate,
    ];
    let expected_cases = 13;
    assert_eq!(cases.len(), expected_cases);

    let scope = cloud_scope();
    let transport = ScriptedTransport::new(cases.into_iter().map(ok).collect());
    let adapter = adapter(&scope, transport.clone());
    for _ in 0..expected_cases {
        assert_validation(fetch_first(&adapter, PrInboxBucket::Authored).await);
    }
    transport.assert_exhausted(expected_cases);

    let repository = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").expect("repository locator"),
    );
    let change_request = |changes_count: Option<&str>| {
        let mut value = merge_request(900, 7, 42, "group/project", false);
        value["source_branch"] = json!("topic");
        value["target_branch"] = json!("main");
        value["web_url"] = json!("https://gitlab.com/group/project/-/merge_requests/7");
        if let Some(changes_count) = changes_count {
            value["changes_count"] = json!(changes_count);
        }
        value
    };
    assert_eq!(
        parse_change_request(&change_request(Some("37")), scope.instance(), &repository)
            .unwrap()
            .changed_files,
        Some(37),
    );
    assert_eq!(
        parse_change_request(&change_request(Some("1000+")), scope.instance(), &repository)
            .unwrap()
            .changed_files,
        None,
    );
    assert_eq!(
        parse_change_request(&change_request(None), scope.instance(), &repository)
            .unwrap()
            .changed_files,
        None,
    );
    assert!(matches!(
        parse_change_request(&change_request(Some("abc")), scope.instance(), &repository),
        Err(Error::Validation { .. }),
    ));
    assert!(matches!(
        parse_change_request(&change_request(Some("abc+")), scope.instance(), &repository),
        Err(Error::Validation { .. }),
    ));
}

#[tokio::test]
async fn a_review_requested_item_without_the_account_as_reviewer_is_rejected() {
    let base = merge_request(900, 7, 42, "group/project", false);
    let mut other_reviewer = base.clone();
    other_reviewer["reviewers"] = json!([{ "id": OTHER_USER_ID, "username": "someone" }]);
    let mut no_reviewers = base.clone();
    no_reviewers.as_object_mut().unwrap().remove("reviewers");
    let cases = vec![json!([other_reviewer]), json!([no_reviewers])];
    let expected_cases = 2;
    assert_eq!(cases.len(), expected_cases);

    let scope = cloud_scope();
    let transport = ScriptedTransport::new(cases.into_iter().map(ok).collect());
    let adapter = adapter(&scope, transport.clone());
    for _ in 0..expected_cases {
        assert_validation(fetch_first(&adapter, PrInboxBucket::ReviewRequested).await);
    }
    transport.assert_exhausted(expected_cases);
}

#[tokio::test]
async fn a_page_over_the_item_bound_is_rejected() {
    let nodes: Vec<Value> = (1..=101)
        .map(|iid| merge_request(1_000 + i64::from(iid), iid, 42, "group/project", false))
        .collect();
    assert_eq!(nodes.len(), 101);
    let scope = cloud_scope();
    let transport = ScriptedTransport::new(vec![ok(Value::Array(nodes))]);
    let adapter = adapter(&scope, transport.clone());

    assert_validation(fetch_first(&adapter, PrInboxBucket::Authored).await);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_rate_limit_is_classified_as_rate_limited() {
    let scope = cloud_scope();
    let limited = || {
        reply(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "message": "rate limited" }),
            &[("retry-after", "60")],
        )
    };
    let transport = ScriptedTransport::new(vec![limited(), limited(), limited()]);
    let adapter = adapter(&scope, transport.clone());

    let result = fetch_first(&adapter, PrInboxBucket::Authored).await;

    assert!(matches!(result, Err(Error::RateLimited { .. })), "{result:?}");
    transport.assert_exhausted(3);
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

#[tokio::test]
async fn per_repository_sync_still_rejects_a_foreign_target_project() {
    let scope = cloud_scope();
    let transport =
        ScriptedTransport::new(vec![ok(json!([merge_request(900, 1, 999, "group/other", false)]))]);
    let adapter = adapter(&scope, transport.clone());
    let repository = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    let cursor = PullRequestSyncCursor::first(adapter.scope(), repository.remote_id());

    let result = adapter.sync_pull_requests(&repository, cursor).await;

    assert!(matches!(result, Err(Error::Validation { .. })));
    transport.assert_exhausted(1);
}

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitvane_core::pr_fact_refresh::{
    FactRefreshConnection, FactRefreshEmitter, FactRefreshQueue, MAX_FAILURE_REASON_CHARS,
    PrFactRefreshOutcome, TARGET_LISTING_RETRY_SECONDS, validation_reason,
};
use gitvane_core::provider_adapter::{
    Adapter, CONFLICT_DETAIL_RETRY_SECONDS, sync_pull_requests_for_adapter,
    sync_pull_requests_for_adapter_with_progress,
};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::contract::time::{Clock, SystemClock};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::PrQuery;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind as SharedProviderKind, ProviderRepository,
};
use shared_types::pull_request_ipc::{PrSyncStatus, PrSyncSummary};
use store::SqlStore;

const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const TEST_TIMESTAMP: i64 = 1_700_000_000;
const TEST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TEST_BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TEST_OTHER_OID: &str = "cccccccccccccccccccccccccccccccccccccccc";
const RETRY_DUE_OFFSET_SECONDS: i64 = 1;
const SCHEDULED_RETRY_SECONDS: i64 = 2;
const SCHEDULED_EVENT_TIMEOUT: Duration = Duration::from_secs(10);

async fn sync_pull_requests_for_adapter_refreshing_facts(
    store: &SqlStore,
    adapter: &Adapter,
    account: &ProviderAccount,
    repository: &ProviderRepository,
    clock: &dyn Clock,
) -> Result<PrSyncSummary, Error> {
    sync_pull_requests_for_adapter_with_progress(
        store, adapter, account, repository, clock, None, true,
    )
    .await
}

async fn set_conflict_retry_after(sql: &SqlStore, deadline: i64) {
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    let mut records =
        sql.list_pull_requests(targets.targets[0].provider_repository_id.clone()).await.unwrap();
    assert_eq!(records.len(), 1);
    let mut record = records.remove(0);
    record.facts.presence.has_conflict = record.facts.has_conflict.is_some();
    record.facts.conflict_retry_after = Some(deadline);
    sql.upsert_pull_request(record).await.unwrap();
    let stored =
        sql.list_pull_requests(targets.targets[0].provider_repository_id.clone()).await.unwrap();
    assert_eq!(stored[0].facts.conflict_retry_after, Some(deadline));
}

async fn expire_conflict_retry(sql: &SqlStore) {
    set_conflict_retry_after(sql, SystemClock.unix_seconds().unwrap() - RETRY_DUE_OFFSET_SECONDS)
        .await;
}

struct FixedClock;

impl Clock for FixedClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        Ok(TEST_TIMESTAMP)
    }
}

struct FailAfterSetupClock {
    calls: AtomicUsize,
}

impl Clock for FailAfterSetupClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        if self.calls.fetch_add(1, Ordering::SeqCst) < 2 {
            Ok(TEST_TIMESTAMP)
        } else {
            Err(Error::Validation { reason: "clock unavailable".to_owned() })
        }
    }
}

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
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

fn failed_response() -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::BAD_REQUEST,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&json!({"message": "temporary detail failure"})).unwrap(),
    })
}

fn github_response(value: Value) -> TransportResult {
    response(json!({"data": value}))
}

fn github_pull_request_with_base(mergeable: Value, base_oid: &str) -> Value {
    json!({
        "fullDatabaseId": "900",
        "number": 7,
        "title": "Pending pull request",
        "state": "OPEN",
        "headRefOid": TEST_HEAD,
        "baseRefOid": base_oid,
        "isDraft": false,
        "body": "",
        "changedFiles": 0,
        "headRefName": "feature",
        "isCrossRepository": false,
        "baseRefName": "main",
        "createdAt": "2026-09-12T11:00:00Z",
        "author": {"__typename": "User", "login": "author"},
        "reviewDecision": null,
        "updatedAt": "2026-09-12T12:00:00Z",
        "reviewRequests": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "latestReviews": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "assignees": {"nodes": [], "pageInfo": {"hasNextPage": false}},
        "statusCheckRollup": null,
        "mergeable": mergeable,
        "stackEntry": null,
        "additions": 1,
        "deletions": 1,
        "labels": {"nodes": [], "pageInfo": {"hasNextPage": false}}
    })
}

fn github_page(mergeable: Value) -> TransportResult {
    github_page_with_base(mergeable, TEST_BASE)
}

fn github_page_with_base(mergeable: Value, base_oid: &str) -> TransportResult {
    github_response(json!({
        "repository": {
            "databaseId": 42,
            "pullRequests": {
                "nodes": [github_pull_request_with_base(mergeable, base_oid)],
                "pageInfo": {"hasNextPage": false, "endCursor": null}
            }
        }
    }))
}

#[tokio::test]
async fn github_base_change_resets_pending_conflict_retry_deadline() {
    let changed_base = TEST_OTHER_OID;
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page_with_base(json!("UNKNOWN"), changed_base),
                github_page_with_base(json!("UNKNOWN"), changed_base),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = github_connection_with_transport(transport);
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_owned(),
        full_path: "example/project".to_owned(),
        web_url: "https://github.com/example/project".to_owned(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = targets.targets.len();
    assert!(population >= 1);
    assert_eq!(population, 1);
    let stale_deadline = TEST_TIMESTAMP + CONFLICT_DETAIL_RETRY_SECONDS * 10;
    set_conflict_retry_after(&sql, stale_deadline).await;

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let changed = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pull request after base change");
    assert_eq!(changed.base_oid.as_ref().map(store::CommitOid::as_str), Some(changed_base));
    assert_eq!(
        changed.facts.conflict_retry_after,
        Some(TEST_TIMESTAMP + CONFLICT_DETAIL_RETRY_SECONDS)
    );
}

#[tokio::test]
async fn gitlab_target_change_resets_pending_conflict_retry_deadline() {
    let mut pending = gitlab_merge_request("checking", "checking", false);
    pending.as_object_mut().unwrap().remove("has_conflicts");
    let mut retargeted = pending.clone();
    retargeted["diff_refs"]["start_sha"] = json!(TEST_OTHER_OID);
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([pending.clone()])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([pending.clone()])),
                response(pending),
                response(json!([retargeted.clone()])),
                response(retargeted),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_owned(),
        full_path: "example/project".to_owned(),
        web_url: "https://gitlab.com/example/project".to_owned(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = targets.targets.len();
    assert!(population >= 1);
    assert_eq!(population, 1);
    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let stale_deadline = TEST_TIMESTAMP + CONFLICT_DETAIL_RETRY_SECONDS * 10;
    set_conflict_retry_after(&sql, stale_deadline).await;

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let changed = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("merge request after target change");
    assert_eq!(
        changed.facts.conflict_target_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_OTHER_OID)
    );
    assert_eq!(
        changed.facts.conflict_retry_after,
        Some(TEST_TIMESTAMP + CONFLICT_DETAIL_RETRY_SECONDS)
    );
    assert_eq!(transport.requests.lock().unwrap().len(), 7);
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pull_request_sync_clock_failure_records_failed_state_at_last_valid_time() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(vec![response(json!([])), github_page(json!("MERGEABLE"))].into()),
        requests: Mutex::new(Vec::new()),
    });
    let connected = github_connection_with_transport(transport);
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_owned(),
        full_path: "example/project".to_owned(),
        web_url: "https://github.com/example/project".to_owned(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();
    let clock = FailAfterSetupClock { calls: AtomicUsize::new(0) };

    let result = sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &clock,
    )
    .await;

    assert!(matches!(result, Err(Error::Validation { reason }) if reason == "clock unavailable"));
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = targets.targets.len();
    assert!(population >= 1);
    assert_eq!(population, 1);
    let scope = store::PullRequestSyncScope {
        provider_account_id: targets.targets[0].provider_account_id.clone(),
        provider_repository_id: targets.targets[0].provider_repository_id.clone(),
    };
    let sync = sql.find_pull_request_sync_state(scope).await.unwrap().expect("sync state");
    assert_eq!(sync.status, store::PullRequestSyncStatus::Failed);
    assert!(sync.failure.is_some());
    assert_eq!(sync.last_attempt_at, TEST_TIMESTAMP);
}

fn gitlab_complete_changes() -> Value {
    json!({
        "changes_count": "1",
        "changes": [{}],
        "overflow": false,
        "sha": TEST_HEAD,
        "diff_refs": { "base_sha": TEST_BASE },
    })
}

fn gitlab_merge_request(merge_status: &str, detailed_status: &str, has_conflicts: bool) -> Value {
    json!({
        "id": 900,
        "iid": 7,
        "title": "Pending merge request",
        "state": "opened",
        "target_project_id": 42,
        "source_project_id": 42,
        "sha": TEST_HEAD,
        "diff_refs": {"head_sha": TEST_HEAD, "base_sha": TEST_BASE, "start_sha": TEST_BASE},
        "author": {"username": "author"},
        "labels": [],
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z",
        "merge_status": merge_status,
        "detailed_merge_status": detailed_status,
        "has_conflicts": has_conflicts,
    })
}

struct UnusedTransport;

impl HttpTransport for UnusedTransport {
    fn send(&self, _: reqwest::Request) -> ResponseFuture<'_> {
        Box::pin(async {
            Ok(HttpResponse {
                status: reqwest::StatusCode::OK,
                headers: reqwest::header::HeaderMap::new(),
                body: Vec::new(),
            })
        })
    }
}

struct BlockingTransport {
    requests: AtomicUsize,
    entered: tokio::sync::Notify,
    dropped: AtomicUsize,
    released: tokio::sync::Notify,
}

struct BlockingRequest<'a>(&'a BlockingTransport);

impl Drop for BlockingRequest<'_> {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
        self.0.released.notify_one();
    }
}

impl HttpTransport for BlockingTransport {
    fn send(&self, _: reqwest::Request) -> ResponseFuture<'_> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let _request = BlockingRequest(self);
            self.entered.notify_one();
            std::future::pending::<TransportResult>().await
        })
    }
}

struct RefreshConnection {
    account: ProviderAccount,
    adapter: Adapter,
}

impl FactRefreshConnection for RefreshConnection {
    fn account(&self) -> &ProviderAccount {
        &self.account
    }

    fn adapter(&self) -> &Adapter {
        &self.adapter
    }
}

fn connection_with_transport(transport: Arc<dyn HttpTransport>) -> RefreshConnection {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitLab),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    RefreshConnection {
        account: ProviderAccount {
            connection_id: scope.id().to_string(),
            kind: SharedProviderKind::GitLab,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_string(),
            login: "viewer".to_string(),
            api_origin: "https://gitlab.com/api/v4".to_string(),
            web_origin: "https://gitlab.com".to_string(),
            server_version: None,
        },
        adapter: Adapter::for_kind(
            ProviderKind::GitLab,
            ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
        )
        .unwrap(),
    }
}

fn connection() -> RefreshConnection {
    connection_with_transport(Arc::new(UnusedTransport))
}

async fn closed_store(directory: &tempfile::TempDir) -> Arc<SqlStore> {
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    sql.close().await.unwrap();
    assert!(sql.list_pull_request_cache_targets(None).await.is_err());
    sql
}

fn github_connection_with_transport(transport: Arc<dyn HttpTransport>) -> RefreshConnection {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    RefreshConnection {
        account: ProviderAccount {
            connection_id: scope.id().to_string(),
            kind: SharedProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_string(),
            login: "viewer".to_string(),
            api_origin: "https://api.github.com".to_string(),
            web_origin: "https://github.com".to_string(),
            server_version: None,
        },
        adapter: Adapter::for_kind(
            ProviderKind::GitHub,
            ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
        )
        .unwrap(),
    }
}

#[tokio::test]
async fn pending_gitlab_conflict_refreshes_from_the_single_merge_request_and_drives_the_view() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([gitlab_merge_request("checking", "checking", false)])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([gitlab_merge_request("checking", "checking", false)])),
                response(gitlab_merge_request("cannot_be_merged", "conflict", true)),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let pending = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = pending.targets.len();
    assert_eq!(population, 1);
    assert!(pending.targets[0].needs_fact_refresh);
    let before = sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert!(before.pull_requests.is_empty());

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let after = sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert_eq!(after.pull_requests.len(), 1);
    assert_eq!(after.pull_requests[0].facts.has_conflict, Some(true));
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), population);
    assert!(!settled.targets[0].needs_fact_refresh);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[4].url().path(), "/api/v4/projects/42/merge_requests/7");
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pending_gitlab_list_invalidates_a_cached_conflict_when_the_target_changes() {
    let settled = gitlab_merge_request("cannot_be_merged", "conflict", true);
    let mut retargeted = gitlab_merge_request("checking", "checking", false);
    retargeted["diff_refs"]["start_sha"] = json!(TEST_OTHER_OID);
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([settled])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([retargeted.clone()])),
                response(json!([retargeted.clone()])),
                response(retargeted),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let before = sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert_eq!(before.pull_requests.len(), 1);

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let after = sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert!(after.pull_requests.is_empty());
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("retargeted merge request");
    assert_eq!(cached.base_oid.as_ref().map(store::CommitOid::as_str), Some(TEST_BASE));
    assert_eq!(
        cached.facts.conflict_target_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_OTHER_OID)
    );
    assert_eq!(cached.facts.has_conflict, None);
    assert_eq!(cached.facts.conflict_retry_after, None);
    assert!(targets.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let pending = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pending merge request");
    assert_eq!(pending.facts.has_conflict, None);
    assert_eq!(pending.base_oid.as_ref().map(store::CommitOid::as_str), Some(TEST_BASE));
    assert!(pending.facts.conflict_retry_after.is_some());
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[5].url().path(), "/api/v4/projects/42/merge_requests/7");
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn gitlab_detail_for_a_new_head_leaves_the_list_head_pending_for_retry() {
    let pending = gitlab_merge_request("checking", "checking", false);
    let mut advanced = gitlab_merge_request("cannot_be_merged", "conflict", true);
    advanced["sha"] = json!(TEST_OTHER_OID);
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([pending.clone()])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([pending])),
                response(advanced),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pending merge request");
    assert_eq!(cached.head_oid.as_str(), TEST_HEAD);
    assert_eq!(cached.facts.has_conflict, None);
    assert!(cached.facts.conflict_retry_after.is_some());
    let matching =
        sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert!(matching.pull_requests.is_empty());
    assert_eq!(transport.requests.lock().unwrap().len(), 5);
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn capped_gitlab_change_size_stays_settled_for_the_same_head() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([gitlab_merge_request("can_be_merged", "mergeable", false)])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n", "too_large": true}])),
                response(json!([gitlab_merge_request("can_be_merged", "mergeable", false)])),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let first = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(first.targets.len(), 1);
    assert!(!first.targets[0].needs_fact_refresh);
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            first.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("capped merge request");
    assert_eq!(cached.facts.additions, None);
    assert_eq!(cached.facts.deletions, None);
    assert_eq!(
        cached.facts.change_size_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert_eq!(
        cached.facts.change_size_base_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_BASE)
    );

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), first.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/merge_requests/7/diffs");
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pending_gitlab_conflict_detail_waits_for_retry_interval() {
    let mut mr = gitlab_merge_request("checking", "checking", false);
    mr.as_object_mut().unwrap().remove("has_conflicts");
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([mr.clone()])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([mr.clone()])),
                response(mr.clone()),
                response(json!([mr])),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let pending = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(pending.targets.len(), 1);
    assert!(pending.targets[0].needs_fact_refresh);

    let attempted_at = SystemClock.unix_seconds().unwrap();
    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            pending.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("merge request");
    assert_eq!(cached.facts.has_conflict, None);
    assert_eq!(
        cached.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert!(cached.facts.conflict_retry_after.is_some_and(|retry_after| {
        retry_after >= attempted_at + CONFLICT_DETAIL_RETRY_SECONDS
    }));
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), pending.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let still_settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(still_settled.targets.len(), pending.targets.len());
    assert!(!still_settled.targets[0].needs_fact_refresh);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[4].url().path(), "/api/v4/projects/42/merge_requests/7");
    assert_eq!(requests[5].url().path(), "/api/v4/projects/42/merge_requests");
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pending_gitlab_conflict_resolves_on_the_same_head_after_retry_and_stays_settled() {
    let pending = gitlab_merge_request("checking", "checking", false);
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([pending.clone()])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([pending.clone()])),
                response(pending.clone()),
                response(json!([pending.clone()])),
                response(gitlab_merge_request("cannot_be_merged", "conflict", true)),
                response(json!([pending])),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let waiting = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(waiting.targets.len(), 1);
    assert!(!waiting.targets[0].needs_fact_refresh);
    expire_conflict_retry(&sql).await;
    let due = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(due.targets.len(), waiting.targets.len());
    assert!(due.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let matching =
        sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert_eq!(matching.pull_requests.len(), 1);
    assert_eq!(matching.pull_requests[0].facts.has_conflict, Some(true));
    assert_eq!(matching.pull_requests[0].facts.conflict_retry_after, None);
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), due.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let retained =
        sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert_eq!(retained.pull_requests.len(), matching.pull_requests.len());
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 8);
    assert_eq!(requests[4].url().path(), "/api/v4/projects/42/merge_requests/7");
    assert_eq!(requests[6].url().path(), requests[4].url().path());
    assert_eq!(requests[7].url().path(), "/api/v4/projects/42/merge_requests");
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_gitlab_conflict_detail_keeps_the_head_pending_until_a_successful_retry() {
    let pending = gitlab_merge_request("checking", "checking", false);
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([pending.clone()])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
                response(json!([pending.clone()])),
                failed_response(),
                response(json!([pending])),
                response(gitlab_merge_request("cannot_be_merged", "conflict", true)),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert!(targets.targets[0].needs_fact_refresh);

    let error = sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .expect_err("conflict detail request must fail the sync");
    assert!(matches!(error, Error::ProviderResponse { status_code: 400, .. }));
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    let scope = store::PullRequestSyncScope {
        provider_account_id: targets.targets[0].provider_account_id.clone(),
        provider_repository_id: targets.targets[0].provider_repository_id.clone(),
    };
    let failed = sql.find_pull_request_sync_state(scope).await.unwrap().expect("sync state");
    assert_eq!(failed.status, store::PullRequestSyncStatus::Failed);
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pending merge request");
    assert_eq!(cached.facts.has_conflict, None);
    assert_eq!(
        cached.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert!(cached.facts.conflict_retry_after.is_some());
    let waiting = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(waiting.targets.len(), targets.targets.len());
    assert!(!waiting.targets[0].needs_fact_refresh);
    expire_conflict_retry(&sql).await;
    let due = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(due.targets.len(), targets.targets.len());
    assert!(due.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let matching =
        sql.list_pull_requests_matching_filter(PrQuery::HasConflict(true)).await.unwrap();
    assert_eq!(matching.pull_requests.len(), 1);
    assert_eq!(matching.pull_requests[0].facts.has_conflict, Some(true));
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), targets.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 7);
    assert_eq!(requests[4].url().path(), "/api/v4/projects/42/merge_requests/7");
    assert_eq!(requests[6].url().path(), requests[4].url().path());
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_gitlab_change_size_retries_and_only_then_records_the_head() {
    let merge_request = gitlab_merge_request("can_be_merged", "mergeable", false);
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([merge_request.clone()])),
                failed_response(),
                response(json!([merge_request])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://gitlab.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    let error = sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .expect_err("diff request must fail the sync");
    assert!(matches!(error, Error::ProviderResponse { status_code: 400, .. }));
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert!(!targets.targets[0].needs_fact_refresh);
    let missing = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap();
    assert!(missing.is_none());
    let scope = store::PullRequestSyncScope {
        provider_account_id: targets.targets[0].provider_account_id.clone(),
        provider_repository_id: targets.targets[0].provider_repository_id.clone(),
    };
    let failed = sql.find_pull_request_sync_state(scope).await.unwrap().expect("sync state");
    assert_eq!(failed.status, store::PullRequestSyncStatus::Failed);

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("retried merge request");
    assert_eq!(cached.facts.additions, Some(1));
    assert_eq!(cached.facts.deletions, Some(1));
    assert_eq!(
        cached.facts.change_size_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[1].url().path(), "/api/v4/projects/42/merge_requests/7/diffs");
    assert_eq!(requests[3].url().path(), requests[1].url().path());
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_github_unknown_refresh_preserves_the_scheduled_retry() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                failed_response(),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = github_connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert!(!targets.targets[0].needs_fact_refresh);

    let error = sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .expect_err("GraphQL request must fail the sync");
    assert!(matches!(error, Error::ProviderResponse { status_code: 400, .. }));
    let cached = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pending pull request");
    assert_eq!(cached.facts.has_conflict, None);
    assert_eq!(
        cached.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert!(cached.facts.conflict_retry_after.is_some());
    let still_pending = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(still_pending.targets.len(), targets.targets.len());
    assert!(!still_pending.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let attempted = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("refreshed pull request");
    assert_eq!(attempted.facts.has_conflict, None);
    assert_eq!(
        attempted.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), targets.targets.len());
    assert!(!settled.targets[0].needs_fact_refresh);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[3].url().path(), "/graphql");
    assert_eq!(requests[4].url().path(), requests[3].url().path());
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn queued_fact_refresh_emits_the_provider_error_code() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                failed_response(),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = Arc::new(github_connection_with_transport(transport));
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    expire_conflict_retry(&sql).await;
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = targets.targets.len();
    assert!(population >= 1);
    assert!(targets.targets[0].needs_fact_refresh);
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        sender.send(event).map_err(|_| Error::Validation { reason: "receiver closed".to_string() })
    });
    let queue = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
    tokio::time::timeout(
        EVENT_TIMEOUT,
        queue.enqueue(targets.targets[0].provider_account_id.as_str().to_owned(), connected, emit),
    )
    .await
    .unwrap();

    let event = tokio::time::timeout(EVENT_TIMEOUT, receiver.recv()).await.unwrap().unwrap();
    let serialized = serde_json::to_value(&event).unwrap();
    assert_eq!(serialized["outcome"]["syncFailed"]["errorCode"], "provider_response");
    tokio::time::timeout(EVENT_TIMEOUT, queue.cancel(&event.provider_account_id)).await.unwrap();
}

#[tokio::test]
async fn github_unknown_mergeability_deserializes_and_schedules_detail_retry() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = github_connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert!(!targets.targets[0].needs_fact_refresh);
    let scheduled = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("scheduled pull request");
    assert!(scheduled.facts.conflict_retry_after.is_some());

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let pending = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pull request with null mergeability");
    assert_eq!(pending.facts.has_conflict, None);
    assert_eq!(
        pending.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert!(pending.facts.conflict_retry_after.is_some());
    let waiting = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(waiting.targets.len(), targets.targets.len());
    assert!(!waiting.targets[0].needs_fact_refresh);
    assert_eq!(transport.requests.lock().unwrap().len(), 5);
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn basic_github_sync_schedules_unknown_and_refreshes_due_mergeability() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("MERGEABLE")),
                github_page(json!("MERGEABLE")),
                github_page(json!("MERGEABLE")),
                github_page(json!("MERGEABLE")),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = github_connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    let pending = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pending pull request");
    assert_eq!(pending.facts.has_conflict, None);
    assert_eq!(
        pending.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert!(pending.facts.conflict_retry_after.is_some());
    assert!(!targets.targets[0].needs_fact_refresh);

    expire_conflict_retry(&sql).await;
    let due = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(due.targets.len(), targets.targets.len());
    assert!(due.targets[0].needs_fact_refresh);
    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let resolved = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("resolved pull request");
    assert_eq!(resolved.facts.has_conflict, Some(false));
    assert_eq!(resolved.facts.conflict_retry_after, None);
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pending_github_mergeability_retries_after_backoff_and_resolves() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("MERGEABLE")),
                github_page(json!("MERGEABLE")),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = github_connection_with_transport(transport.clone());
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();

    let attempted_at = SystemClock.unix_seconds().unwrap();
    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let pending = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = pending.targets.len();
    assert_eq!(population, 1);
    assert!(!pending.targets[0].needs_fact_refresh);

    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let attempted = sql
        .find_pull_request_by_provider_repository_and_number(
            pending.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("pending pull request");
    assert_eq!(attempted.facts.has_conflict, None);
    assert_eq!(
        attempted.facts.conflict_attempt_head_oid.as_ref().map(store::CommitOid::as_str),
        Some(TEST_HEAD)
    );
    assert!(attempted.facts.conflict_retry_after.is_some_and(|retry_after| {
        retry_after >= attempted_at + CONFLICT_DETAIL_RETRY_SECONDS
    }));
    let waiting = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(waiting.targets.len(), population);
    assert!(!waiting.targets[0].needs_fact_refresh);

    expire_conflict_retry(&sql).await;
    let due = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(due.targets.len(), population);
    assert!(due.targets[0].needs_fact_refresh);
    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let resolved = sql
        .find_pull_request_by_provider_repository_and_number(
            due.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("resolved pull request");
    assert_eq!(resolved.facts.has_conflict, Some(false));
    assert_eq!(resolved.facts.conflict_retry_after, None);
    let settled = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(settled.targets.len(), population);
    assert!(!settled.targets[0].needs_fact_refresh);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 7);
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[test]
fn incomplete_or_unsupported_sync_is_not_reported_as_a_successful_fact_refresh() {
    let summary = |status| PrSyncSummary::Synced {
        pages_walked: 1,
        status,
        provider_account_id: "account".to_owned(),
        team_membership: shared_types::PrTeamMembershipStatus::Refreshed { teams: 0 },
        skipped: 0,
    };
    assert_eq!(
        PrFactRefreshOutcome::from_sync_summary(&summary(PrSyncStatus::Complete)),
        PrFactRefreshOutcome::Succeeded { skipped: 0, repository: None }
    );
    for status in [PrSyncStatus::Partial, PrSyncStatus::Failed] {
        assert_eq!(
            PrFactRefreshOutcome::from_sync_summary(&summary(status)),
            PrFactRefreshOutcome::SyncFailed { error_code: None, reason: None, repository: None }
        );
    }
    assert_eq!(
        PrFactRefreshOutcome::from_sync_summary(&PrSyncSummary::Unsupported),
        PrFactRefreshOutcome::SyncFailed { error_code: None, reason: None, repository: None }
    );
}

#[tokio::test]
async fn queued_unknown_github_mergeability_retries_without_an_inbox_poll() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([])),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("UNKNOWN")),
                github_page(json!("MERGEABLE")),
                github_page(json!("MERGEABLE")),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let connected = Arc::new(github_connection_with_transport(transport.clone()));
    let repository = ProviderRepository {
        connection_id: connected.account.connection_id.clone(),
        remote_id: "42".to_string(),
        full_path: "example/project".to_string(),
        web_url: "https://github.com/example/project".to_string(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    sync_pull_requests_for_adapter(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    sync_pull_requests_for_adapter_refreshing_facts(
        &sql,
        &connected.adapter,
        &connected.account,
        &repository,
        &SystemClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    assert_eq!(targets.targets.len(), 1);
    assert!(!targets.targets[0].needs_fact_refresh);
    let deadline = SystemClock.unix_seconds().unwrap() + SCHEDULED_RETRY_SECONDS;
    set_conflict_retry_after(&sql, deadline).await;
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        sender.send(event).map_err(|_| Error::Validation { reason: "receiver closed".to_string() })
    });
    let queue = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
    tokio::time::timeout(
        EVENT_TIMEOUT,
        queue.enqueue(targets.targets[0].provider_account_id.as_str().to_string(), connected, emit),
    )
    .await
    .unwrap();

    let completion =
        tokio::time::timeout(SCHEDULED_EVENT_TIMEOUT, receiver.recv()).await.unwrap().unwrap();
    assert!(matches!(
        completion.outcome,
        PrFactRefreshOutcome::Succeeded { skipped: 0, repository: Some(_) }
    ));
    let resolved = sql
        .find_pull_request_by_provider_repository_and_number(
            targets.targets[0].provider_repository_id.clone(),
            7,
        )
        .await
        .unwrap()
        .expect("resolved pull request");
    assert_eq!(resolved.facts.has_conflict, Some(false));
    assert_eq!(resolved.facts.conflict_retry_after, None);
    assert!(transport.replies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn shared_queue_reports_target_listing_failure_without_a_tauri_service() {
    let directory = tempfile::tempdir().unwrap();
    let sql = closed_store(&directory).await;
    let queue = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        sender.send(event).map_err(|_| Error::Validation { reason: "receiver closed".to_string() })
    });

    tokio::time::timeout(
        EVENT_TIMEOUT,
        queue.enqueue("account".to_string(), Arc::new(connection()), emit),
    )
    .await
    .unwrap();

    let event = tokio::time::timeout(EVENT_TIMEOUT, receiver.recv()).await.unwrap().unwrap();
    assert_eq!(event.provider_account_id, "account");
    assert_eq!(event.outcome, PrFactRefreshOutcome::TargetListingFailed);
    tokio::time::pause();
    tokio::task::yield_now().await;
    assert!(receiver.try_recv().is_err());
    tokio::time::advance(Duration::from_secs(TARGET_LISTING_RETRY_SECONDS - 1)).await;
    tokio::task::yield_now().await;
    assert!(receiver.try_recv().is_err());
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    let retried = tokio::time::timeout(EVENT_TIMEOUT, receiver.recv()).await.unwrap().unwrap();
    assert_eq!(retried.provider_account_id, "account");
    assert_eq!(retried.outcome, PrFactRefreshOutcome::TargetListingFailed);
    tokio::time::timeout(EVENT_TIMEOUT, queue.cancel("account")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_fact_refresh_reruns_after_an_event_emitter_error() {
    let directory = tempfile::tempdir().unwrap();
    let sql = closed_store(&directory).await;
    let queue = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
    let emitter_entered = Arc::new(tokio::sync::Notify::new());
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    let release_receiver = Mutex::new(release_receiver);
    let calls = Arc::new(AtomicUsize::new(0));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let emitter_entered_signal = Arc::clone(&emitter_entered);
    let emitter_calls = Arc::clone(&calls);
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        if emitter_calls.fetch_add(1, Ordering::SeqCst) == 0 {
            emitter_entered_signal.notify_one();
            release_receiver.lock().unwrap().recv_timeout(EVENT_TIMEOUT).unwrap();
            return Err(Error::Validation { reason: "emitter failed".to_string() });
        }
        sender.send(event).map_err(|_| Error::Validation { reason: "receiver closed".to_string() })
    });

    tokio::time::timeout(
        EVENT_TIMEOUT,
        queue.enqueue("account".to_string(), Arc::new(connection()), emit),
    )
    .await
    .unwrap();

    tokio::time::timeout(EVENT_TIMEOUT, emitter_entered.notified()).await.unwrap();
    let rerun_emit: FactRefreshEmitter = Arc::new(|_| Ok(()));
    tokio::time::timeout(
        EVENT_TIMEOUT,
        queue.enqueue("account".to_string(), Arc::new(connection()), rerun_emit),
    )
    .await
    .unwrap();
    release_sender.send(()).unwrap();

    let rerun = tokio::time::timeout(EVENT_TIMEOUT, receiver.recv()).await.unwrap().unwrap();
    assert_eq!(rerun.provider_account_id, "account");
    assert_eq!(rerun.outcome, PrFactRefreshOutcome::TargetListingFailed);
    let attempts = calls.load(Ordering::SeqCst);
    assert!(attempts >= 2);
    tokio::time::timeout(EVENT_TIMEOUT, queue.cancel("account")).await.unwrap();
}

#[tokio::test]
async fn cancelling_fact_refresh_drops_an_in_flight_provider_sync() {
    let seed_transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(
            vec![
                response(json!([gitlab_merge_request("checking", "checking", false)])),
                response(json!([{"diff": "@@ -1 +1 @@\n-old\n+new\n"}])),
                response(gitlab_complete_changes()),
            ]
            .into(),
        ),
        requests: Mutex::new(Vec::new()),
    });
    let seed_connection = connection_with_transport(seed_transport);
    let repository = ProviderRepository {
        connection_id: seed_connection.account.connection_id.clone(),
        remote_id: "42".to_owned(),
        full_path: "example/project".to_owned(),
        web_url: "https://gitlab.com/example/project".to_owned(),
        can_write: false,
    };
    let directory = tempfile::tempdir().unwrap();
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    sync_pull_requests_for_adapter(
        &sql,
        &seed_connection.adapter,
        &seed_connection.account,
        &repository,
        &FixedClock,
    )
    .await
    .unwrap();
    let targets = sql.list_pull_request_cache_targets(None).await.unwrap();
    let population = targets.targets.len();
    assert!(population >= 1);
    assert_eq!(population, 1);
    assert!(targets.targets[0].needs_fact_refresh);

    let blocking_transport = Arc::new(BlockingTransport {
        requests: AtomicUsize::new(0),
        entered: tokio::sync::Notify::new(),
        dropped: AtomicUsize::new(0),
        released: tokio::sync::Notify::new(),
    });
    let refreshing_connection = Arc::new(connection_with_transport(blocking_transport.clone()));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let emit: FactRefreshEmitter = Arc::new(move |event| {
        sender.send(event).map_err(|_| Error::Validation { reason: "receiver closed".to_owned() })
    });
    let queue = Arc::new(FactRefreshQueue::new(Arc::clone(&sql)));
    let account_id = targets.targets[0].provider_account_id.as_str().to_owned();
    tokio::time::timeout(
        EVENT_TIMEOUT,
        queue.enqueue(account_id.clone(), refreshing_connection, emit),
    )
    .await
    .unwrap();

    tokio::time::timeout(EVENT_TIMEOUT, blocking_transport.entered.notified()).await.unwrap();
    tokio::time::timeout(EVENT_TIMEOUT, queue.cancel(&account_id)).await.unwrap();
    tokio::time::timeout(EVENT_TIMEOUT, blocking_transport.released.notified()).await.unwrap();

    assert_eq!(blocking_transport.requests.load(Ordering::SeqCst), 1);
    assert_eq!(blocking_transport.dropped.load(Ordering::SeqCst), 1);
    assert!(receiver.try_recv().is_err());
}

#[test]
fn a_validation_reason_reaches_the_failure_outcome_bounded_and_sanitised() {
    let long = "x".repeat(MAX_FAILURE_REASON_CHARS * 3);
    let cases = [
        (
            Error::Validation { reason: "stored cursor rejected".to_owned() },
            Some("stored cursor rejected".to_owned()),
        ),
        (Error::Validation { reason: "bad\nlabel\u{7}".to_owned() }, Some("bad?label?".to_owned())),
        (Error::Validation { reason: long }, Some("x".repeat(MAX_FAILURE_REASON_CHARS))),
        (
            Error::Validation { reason: "wrapped".to_owned() }
                .with_dispatch_phase(shared_errors::DispatchPhase::PostSend),
            Some("wrapped".to_owned()),
        ),
        (
            Error::Provider { provider: "github".to_owned(), detail: "down\n".to_owned() },
            Some("down?".to_owned()),
        ),
        (
            Error::RateLimited {
                provider: "github".to_owned(),
                kind: shared_errors::RateLimitKind::Primary,
                detail: "slow".to_owned(),
                reset_at: None,
            },
            Some("slow".to_owned()),
        ),
    ];
    let population = cases.len();
    assert!(population >= 5);
    for (error, expected) in cases {
        assert_eq!(validation_reason(&error), expected);
    }
}

use gitvane_core::pr_fact_refresh::{
    FactRefreshConnection, MAX_FAILURE_REASON_CHARS, validation_reason,
};
use gitvane_core::provider_adapter::{
    Adapter, sync_pull_requests_for_adapter, sync_pull_requests_for_adapter_with_progress,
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
use shared_types::pull_request_ipc::PrSyncSummary;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use store::SqlStore;

const TEST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TEST_BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RETRY_DUE_OFFSET_SECONDS: i64 = 1;

#[test]
fn conflict_retry_doubles_until_the_time_cap_even_for_extreme_attempt_counts() {
    use gitvane_core::provider_adapter::conflict_retry_seconds;

    assert_eq!(conflict_retry_seconds(0), 60);
    assert_eq!(conflict_retry_seconds(1), 120);
    assert_eq!(conflict_retry_seconds(2), 240);
    assert_eq!(conflict_retry_seconds(3), 480);
    assert_eq!(conflict_retry_seconds(4), 900);
    assert_eq!(conflict_retry_seconds(5), 900);
    assert_eq!(conflict_retry_seconds(u32::MAX), 900);
}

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

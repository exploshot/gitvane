// see NGG-1642

use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, resolve_sync_scope, sync_pull_requests_for_adapter};
use gitvane_core::provider_commands::{
    LinkedRepositoryRequest, ProviderCommandConnection, ProviderCommandSource, ProviderFuture,
    map_linked_provider_repository_impl, resolve_current_provider_repository,
    submit_provider_review_impl,
};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::capability::CapabilityOutcome;
use providers::contract::dto::{
    ChangeRequest, RepositoryPermissions, RepositorySummary, ReviewVerdict,
};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryIdentity, RepositoryLocator,
};
use providers::contract::time::Clock;
use providers::token_scope::TokenWriteAccess;
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{Page, PageCursor};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::{
    ProviderAccount, ProviderCheckPage, ProviderCommentPage, ProviderDeployment, ProviderFilePage,
    ProviderIssue, ProviderKind as SharedProviderKind, ProviderPullRequestAction,
    ProviderPullRequestActionReceipt, ProviderRepository, ProviderReviewAction,
    ProviderReviewReceipt, ProviderReviewSubmit,
};
use shared_types::pull_request_ipc::PrSyncSummary;
use store::{
    LocalDirectoryPath, RecordId, RepositoryProviderLinkOutcome, RepositoryRecord, SqlStore,
    open_app_sql_store,
};
use tempfile::TempDir;

const REMOTE_ID: &str = "42";
const OTHER_REMOTE_ID: &str = "4242";
const OLD_PATH: &str = "example/old-name";
const NEW_PATH: &str = "example/new-name";
const TEST_TIMESTAMP: i64 = 1_700_000_000;
const TEST_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TEST_BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REVIEWER_LOGIN: &str = "reviewer";
const MERGE_REQUEST_IID: u64 = 7;
const NOT_FOUND_STATUS: u16 = 404;
const MOVED_STATUS: u16 = 301;
const GRAPHQL_PATH_SUFFIX: &str = "graphql";
const MERGE_REQUESTS_PATH_SUFFIX: &str = "/merge_requests";
const DIFFS_PATH_SUFFIX: &str = "/diffs";
const CHANGES_PATH_SUFFIX: &str = "/changes";
const PROJECT_BY_ID_PATH: &str = "/api/v4/projects/42";
const EXPECTED_SINGLE_ROW: usize = 1;
const UNUSED: &str = "unused provider operation";

fn gitlab_scope() -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse("https://gitlab.com/api/v4").unwrap(),
        InstanceOrigin::parse("https://gitlab.com").unwrap(),
    );
    AccountScope::new(instance, AccountId::new("1").unwrap())
}

fn project_summary(path: &str, remote_id: &str) -> RepositorySummary {
    RepositorySummary {
        remote_id: RemoteRepositoryId::new(remote_id).unwrap(),
        full_path: path.to_owned(),
        default_branch: None,
        is_fork: false,
        upstream: None,
        upstream_full_path: None,
        permissions: RepositoryPermissions::default(),
        web_url: format!("https://gitlab.com/{path}"),
    }
}

fn moved(status_code: u16) -> Error {
    Error::ProviderResponse {
        provider: "gitlab".to_owned(),
        status_code,
        detail: "moved".to_owned(),
    }
}

fn unavailable<'a, T>() -> ProviderFuture<'a, T> {
    Box::pin(async { Err(Error::Validation { reason: UNUSED.to_owned() }) })
}

struct RenamedProject {
    scope: AccountScope,
    path_status: u16,
}

impl ProviderCommandConnection for RenamedProject {
    fn scope(&self) -> &AccountScope {
        &self.scope
    }

    fn can_review(&self) -> bool {
        true
    }

    fn token_write_access<'a>(&'a self) -> ProviderFuture<'a, TokenWriteAccess> {
        Box::pin(async { Ok(TokenWriteAccess::Granted) })
    }

    fn repository<'a>(
        &'a self,
        locator: &'a RepositoryLocator,
    ) -> ProviderFuture<'a, RepositorySummary> {
        Box::pin(async move {
            if locator.full_path().eq_ignore_ascii_case(NEW_PATH) {
                Ok(project_summary(NEW_PATH, REMOTE_ID))
            } else {
                Err(moved(self.path_status))
            }
        })
    }

    fn repository_by_remote_id<'a>(
        &'a self,
        remote_id: &'a RemoteRepositoryId,
    ) -> ProviderFuture<'a, RepositorySummary> {
        Box::pin(async move {
            if remote_id.as_str() == REMOTE_ID {
                Ok(project_summary(NEW_PATH, REMOTE_ID))
            } else {
                Err(moved(NOT_FOUND_STATUS))
            }
        })
    }

    fn issues<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _cursor: PageCursor,
        _state: shared_types::provider::ProviderIssueState,
    ) -> ProviderFuture<'a, Page<ProviderIssue>> {
        unavailable()
    }

    fn issue<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ProviderIssue> {
        unavailable()
    }

    fn request<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, ChangeRequest> {
        unavailable()
    }

    fn review_decision<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, Option<shared_types::PrReviewDecision>> {
        unavailable()
    }

    fn pull_request_events<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<shared_types::provider::ProviderPullRequestTimeline>>
    {
        unavailable()
    }

    fn files<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderFilePage> {
        unavailable()
    }

    fn comments<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
        _cursor: PageCursor,
    ) -> ProviderFuture<'a, ProviderCommentPage> {
        unavailable()
    }

    fn checks<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _request: &'a ChangeRequest,
        _cursor: PageCursor,
        _statuses: bool,
    ) -> ProviderFuture<'a, ProviderCheckPage> {
        unavailable()
    }

    fn approvals<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _number: u64,
    ) -> ProviderFuture<'a, CapabilityOutcome<()>> {
        unavailable()
    }

    fn job_log<'a>(
        &'a self,
        _repository: &'a RepositoryIdentity,
        _check_id: &'a str,
        _search_query: Option<&'a str>,
    ) -> ProviderFuture<'a, providers::contract::dto::JobLog> {
        unavailable()
    }

    fn write_review_comment<'a>(
        &'a self,
        _write: gitvane_core::provider_adapter::ProviderCommentWrite,
    ) -> ProviderFuture<'a, shared_types::provider::ProviderReviewReceipt> {
        unavailable()
    }
}

struct RenamedSource {
    connection: Arc<RenamedProject>,
    submitted: Mutex<Vec<ProviderRepository>>,
}

impl RenamedSource {
    fn new(path_status: u16) -> Self {
        Self {
            connection: Arc::new(RenamedProject { scope: gitlab_scope(), path_status }),
            submitted: Mutex::new(Vec::new()),
        }
    }

    fn connection_id(&self) -> String {
        self.connection.scope.id()
    }
}

impl ProviderCommandSource for RenamedSource {
    fn connection<'a>(
        &'a self,
        _id: &'a str,
    ) -> ProviderFuture<'a, Arc<dyn ProviderCommandConnection>> {
        Box::pin(async move {
            let connection: Arc<dyn ProviderCommandConnection> = self.connection.clone();
            Ok(connection)
        })
    }

    fn registered_account_id<'a>(
        &'a self,
        _connection_id: &'a str,
    ) -> ProviderFuture<'a, RecordId> {
        unavailable()
    }

    fn cached_repository_path(
        &self,
        _account_id: RecordId,
        _remote_id: String,
    ) -> ProviderFuture<'_, String> {
        unavailable()
    }

    fn require_registered_account<'a>(
        &'a self,
        _connection_id: &'a str,
        _account_id: &'a RecordId,
    ) -> ProviderFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn submit_review(
        &self,
        repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _verdict: ReviewVerdict,
        _body: String,
    ) -> ProviderFuture<'_, ProviderReviewReceipt> {
        Box::pin(async move {
            self.submitted.lock().unwrap().push(repository);
            Ok(ProviderReviewReceipt { confirmed: true, receipt_id: None, detail: String::new() })
        })
    }
    fn pull_request_action(
        &self,
        _repository: ProviderRepository,
        _number: u64,
        _expected_head: String,
        _action: ProviderPullRequestAction,
    ) -> ProviderFuture<'_, ProviderPullRequestActionReceipt> {
        unavailable()
    }
}

struct FixedClock;

impl Clock for FixedClock {
    fn unix_seconds(&self) -> shared_errors::Result<i64> {
        Ok(TEST_TIMESTAMP)
    }
}

struct RoutedTransport {
    requests: Mutex<Vec<(String, Value)>>,
}

impl RoutedTransport {
    fn graphql_project_paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path.ends_with(GRAPHQL_PATH_SUFFIX))
            .map(|(_, body)| body["variables"]["projectPath"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn json_reply(status: StatusCode, value: Value) -> TransportResult {
    Ok(HttpResponse {
        status,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn merge_request_with_reviewer() -> Value {
    json!({
        "id": 900,
        "iid": MERGE_REQUEST_IID,
        "title": "Renamed project merge request",
        "state": "opened",
        "target_project_id": 42,
        "source_project_id": 42,
        "sha": TEST_HEAD,
        "diff_refs": {"head_sha": TEST_HEAD, "base_sha": TEST_BASE, "start_sha": TEST_BASE},
        "author": {"username": "author"},
        "reviewers": [{"username": REVIEWER_LOGIN}],
        "labels": [],
        "created_at": "2026-09-06T12:00:00Z",
        "updated_at": "2026-09-06T12:00:00Z",
        "merge_status": "can_be_merged",
        "detailed_merge_status": "mergeable",
        "has_conflicts": false,
    })
}

fn reviewer_states(project_path: &str) -> Value {
    if project_path != NEW_PATH {
        return json!({"data": {"project": null}});
    }
    json!({"data": {"project": {
        "fullPath": NEW_PATH,
        "mergeRequests": {
            "nodes": [{
                "iid": MERGE_REQUEST_IID.to_string(),
                "reviewers": {
                    "nodes": [{
                        "username": REVIEWER_LOGIN,
                        "mergeRequestInteraction": {"reviewState": "UNREVIEWED"},
                    }],
                    "pageInfo": {"hasNextPage": false},
                },
            }],
            "pageInfo": {"hasNextPage": false},
        },
    }}})
}

impl HttpTransport for RoutedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path().to_owned();
            let body: Value = match request.body().and_then(|body| body.as_bytes()) {
                Some(bytes) => serde_json::from_slice(bytes).unwrap(),
                None => Value::Null,
            };
            self.requests.lock().unwrap().push((path.clone(), body.clone()));
            if path.ends_with(GRAPHQL_PATH_SUFFIX) {
                let requested = body["variables"]["projectPath"].as_str().unwrap();
                return json_reply(StatusCode::OK, reviewer_states(requested));
            }
            if path == PROJECT_BY_ID_PATH {
                return json_reply(
                    StatusCode::OK,
                    json!({
                        "id": 42,
                        "path_with_namespace": NEW_PATH,
                        "web_url": format!("https://gitlab.com/{NEW_PATH}"),
                    }),
                );
            }
            if path == format!("{PROJECT_BY_ID_PATH}{MERGE_REQUESTS_PATH_SUFFIX}") {
                return json_reply(StatusCode::OK, json!([merge_request_with_reviewer()]));
            }
            if path
                == format!(
                    "{PROJECT_BY_ID_PATH}{MERGE_REQUESTS_PATH_SUFFIX}/{MERGE_REQUEST_IID}{DIFFS_PATH_SUFFIX}"
                )
            {
                return json_reply(StatusCode::OK, json!([]));
            }
            if path
                == format!(
                    "{PROJECT_BY_ID_PATH}{MERGE_REQUESTS_PATH_SUFFIX}/{MERGE_REQUEST_IID}{CHANGES_PATH_SUFFIX}"
                )
            {
                return json_reply(
                    StatusCode::OK,
                    json!({"changes_count":"0","changes":[],"overflow":false,
                        "sha":TEST_HEAD,"diff_refs":{"base_sha":TEST_BASE}}),
                );
            }
            json_reply(StatusCode::NOT_FOUND, json!({"message": "404 Project Not Found"}))
        })
    }
}

fn adapter_with(transport: Arc<RoutedTransport>) -> (Adapter, ProviderAccount) {
    let scope = gitlab_scope();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitLab),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let account = ProviderAccount {
        connection_id: scope.id().to_string(),
        kind: SharedProviderKind::GitLab,
        deployment: ProviderDeployment::Cloud,
        account_id: "1".to_owned(),
        login: "viewer".to_owned(),
        api_origin: "https://gitlab.com/api/v4".to_owned(),
        web_origin: "https://gitlab.com".to_owned(),
        server_version: None,
    };
    let adapter = Adapter::for_kind(
        ProviderKind::GitLab,
        ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
    )
    .unwrap();
    (adapter, account)
}

fn repository_at(connection_id: &str, path: &str) -> ProviderRepository {
    ProviderRepository {
        connection_id: connection_id.to_owned(),
        remote_id: REMOTE_ID.to_owned(),
        full_path: path.to_owned(),
        web_url: format!("https://gitlab.com/{path}"),
        can_write: false,
    }
}

struct LinkedFixture {
    _root: TempDir,
    sql: SqlStore,
    account_id: RecordId,
    provider_repository_id: RecordId,
    local_repository_id: RecordId,
    link_id: RecordId,
}

async fn linked_fixture(source: &RenamedSource) -> LinkedFixture {
    let root = TempDir::new().unwrap();
    let sql = open_app_sql_store(root.path()).unwrap();
    let transport = Arc::new(RoutedTransport { requests: Mutex::new(Vec::new()) });
    let (adapter, account) = adapter_with(transport);
    let scope = resolve_sync_scope(
        &sql,
        &adapter,
        &account,
        &repository_at(&source.connection_id(), OLD_PATH),
    )
    .await
    .unwrap();
    let provider_repository =
        sql.find_provider_repository(scope.provider_repository_id.clone()).await.unwrap().unwrap();
    assert_eq!(provider_repository.full_path, OLD_PATH);
    let clone_directory = root.path().join("clone.git");
    let local = RepositoryRecord {
        id: RecordId::generate().unwrap(),
        canonical_git_dir: LocalDirectoryPath::parse(clone_directory.to_str().unwrap()).unwrap(),
        display_name: "clone".to_owned(),
        last_opened_at: TEST_TIMESTAMP,
        pinned_rank: None,
    };
    let outcome = sql
        .persist_repository_provider_link(local.clone(), provider_repository, TEST_TIMESTAMP)
        .await
        .unwrap();
    let RepositoryProviderLinkOutcome::Linked(link) = outcome else {
        panic!("the fixture link must be created: {outcome:?}");
    };
    LinkedFixture {
        link_id: link.id,
        _root: root,
        sql,
        account_id: scope.provider_account_id,
        provider_repository_id: scope.provider_repository_id,
        local_repository_id: local.id,
    }
}

async fn inbox_registers(
    sql: &SqlStore,
    connection_id: &str,
    path: &str,
) -> store::PullRequestSyncScope {
    let transport = Arc::new(RoutedTransport { requests: Mutex::new(Vec::new()) });
    let (adapter, account) = adapter_with(transport);
    resolve_sync_scope(sql, &adapter, &account, &repository_at(connection_id, path)).await.unwrap()
}

fn linked_request(
    source: &RenamedSource,
    fixture: &LinkedFixture,
    linked_remote_id: Option<&str>,
) -> LinkedRepositoryRequest {
    LinkedRepositoryRequest {
        connection_id: source.connection_id(),
        provider_account_id: fixture.account_id.as_str().to_owned(),
        full_path: OLD_PATH.to_owned(),
        linked_remote_id: linked_remote_id.map(str::to_owned),
    }
}

async fn assert_link_survives(fixture: &LinkedFixture) {
    let link = fixture
        .sql
        .find_repository_provider_link_by_local_repository(fixture.local_repository_id.clone())
        .await
        .unwrap()
        .expect("the persisted link must survive");
    assert_eq!(link.provider_repository_id, fixture.provider_repository_id);
}

#[tokio::test]
async fn a_rename_followed_by_inbox_sync_still_verifies_by_the_numeric_id() {
    let source = RenamedSource::new(MOVED_STATUS);
    let fixture = linked_fixture(&source).await;
    let rewritten = inbox_registers(&fixture.sql, &source.connection_id(), NEW_PATH).await;
    assert_eq!(rewritten.provider_repository_id, fixture.provider_repository_id);
    let by_old_path = fixture
        .sql
        .find_provider_repository_by_full_path(fixture.account_id.clone(), OLD_PATH.to_owned())
        .await
        .unwrap();
    assert!(by_old_path.is_none(), "the inbox rewrite must have unkeyed the old path");

    let mapped = map_linked_provider_repository_impl(
        &source,
        &fixture.sql,
        linked_request(&source, &fixture, Some(REMOTE_ID)),
    )
    .await
    .unwrap();

    assert_eq!(mapped.repository.full_path, NEW_PATH);
    assert_eq!(mapped.repository.remote_id, REMOTE_ID);
    let stale = mapped.stale_remote_url.expect("a stale remote hint");
    assert_eq!(stale.remote_full_path, OLD_PATH);
    assert_eq!(stale.current_full_path, NEW_PATH);
    assert_link_survives(&fixture).await;
}

#[tokio::test]
async fn a_rename_mapped_before_inbox_sync_is_persisted_and_inbox_agrees() {
    let source = RenamedSource::new(NOT_FOUND_STATUS);
    let fixture = linked_fixture(&source).await;

    let mapped = map_linked_provider_repository_impl(
        &source,
        &fixture.sql,
        linked_request(&source, &fixture, Some(REMOTE_ID)),
    )
    .await
    .unwrap();
    assert_eq!(mapped.repository.full_path, NEW_PATH);
    let persisted = fixture
        .sql
        .find_provider_repository(fixture.provider_repository_id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.full_path, NEW_PATH);

    let inbox =
        inbox_registers(&fixture.sql, &source.connection_id(), &mapped.repository.full_path).await;
    assert_eq!(inbox.provider_repository_id, fixture.provider_repository_id);
    let listing = fixture.sql.list_provider_repositories(fixture.account_id.clone()).await.unwrap();
    assert_eq!(listing.repositories.len(), EXPECTED_SINGLE_ROW);
    assert_eq!(listing.repositories[0].full_path, NEW_PATH);
    assert_link_survives(&fixture).await;
}

#[tokio::test]
async fn a_linked_remote_id_that_is_not_cached_or_not_linked_is_refused() {
    let source = RenamedSource::new(MOVED_STATUS);
    let fixture = linked_fixture(&source).await;

    let unknown = map_linked_provider_repository_impl(
        &source,
        &fixture.sql,
        linked_request(&source, &fixture, Some(OTHER_REMOTE_ID)),
    )
    .await;
    assert!(matches!(unknown, Err(Error::RecordNotFound { .. })), "{unknown:?}");

    fixture
        .sql
        .remove_repository_provider_link(
            fixture.provider_repository_id.clone(),
            fixture.link_id.clone(),
            fixture.local_repository_id.clone(),
        )
        .await
        .unwrap();
    let unlinked = map_linked_provider_repository_impl(
        &source,
        &fixture.sql,
        linked_request(&source, &fixture, Some(REMOTE_ID)),
    )
    .await;
    assert!(matches!(unlinked, Err(Error::RecordNotFound { .. })), "{unlinked:?}");
    let untouched = fixture
        .sql
        .find_provider_repository(fixture.provider_repository_id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(untouched.full_path, OLD_PATH);
}

#[tokio::test]
async fn mapping_by_the_old_path_alone_cannot_resolve_after_the_inbox_rewrite() {
    let source = RenamedSource::new(MOVED_STATUS);
    let fixture = linked_fixture(&source).await;
    inbox_registers(&fixture.sql, &source.connection_id(), NEW_PATH).await;

    let refused = map_linked_provider_repository_impl(
        &source,
        &fixture.sql,
        linked_request(&source, &fixture, None),
    )
    .await;

    assert!(
        matches!(refused, Err(Error::ProviderResponse { status_code: MOVED_STATUS, .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_rename_followed_by_sync_queries_reviewers_by_the_current_path() {
    let source = RenamedSource::new(NOT_FOUND_STATUS);
    let fixture = linked_fixture(&source).await;
    let transport = Arc::new(RoutedTransport { requests: Mutex::new(Vec::new()) });
    let (adapter, account) = adapter_with(Arc::clone(&transport));
    let mapped = map_linked_provider_repository_impl(
        &source,
        &fixture.sql,
        linked_request(&source, &fixture, Some(REMOTE_ID)),
    )
    .await
    .unwrap();
    assert_eq!(mapped.repository.full_path, NEW_PATH);

    let summary = sync_pull_requests_for_adapter(
        &fixture.sql,
        &adapter,
        &account,
        &mapped.repository,
        &FixedClock,
    )
    .await
    .unwrap();

    assert!(!matches!(summary, PrSyncSummary::Unsupported), "{summary:?}");
    let queried = transport.graphql_project_paths();
    assert_eq!(queried.len(), EXPECTED_SINGLE_ROW);
    assert_eq!(queried, vec![NEW_PATH.to_owned()]);
    let listing = fixture.sql.list_provider_repositories(fixture.account_id.clone()).await.unwrap();
    assert_eq!(listing.repositories.len(), EXPECTED_SINGLE_ROW);
    assert_eq!(listing.repositories[0].full_path, NEW_PATH);
    assert_link_survives(&fixture).await;
}

#[tokio::test]
async fn syncing_under_the_old_path_is_rejected_by_the_reviewer_query() {
    let source = RenamedSource::new(MOVED_STATUS);
    let fixture = linked_fixture(&source).await;
    let transport = Arc::new(RoutedTransport { requests: Mutex::new(Vec::new()) });
    let (adapter, account) = adapter_with(Arc::clone(&transport));

    let refused = sync_pull_requests_for_adapter(
        &fixture.sql,
        &adapter,
        &account,
        &repository_at(&source.connection_id(), OLD_PATH),
        &FixedClock,
    )
    .await;

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(transport.graphql_project_paths(), vec![OLD_PATH.to_owned()]);
}

#[tokio::test]
async fn review_reads_and_submits_resolve_a_renamed_project_to_its_current_path() {
    let source = RenamedSource::new(MOVED_STATUS);
    let stale = repository_at(&source.connection_id(), OLD_PATH);

    let (_, current) = resolve_current_provider_repository(&source, &stale).await.unwrap();
    assert_eq!(current.full_path, NEW_PATH);
    assert_eq!(current.remote_id, REMOTE_ID);

    let receipt = submit_provider_review_impl(
        &source,
        ProviderReviewSubmit {
            repository: stale,
            number: MERGE_REQUEST_IID,
            expected_head: TEST_HEAD.to_owned(),
            action: ProviderReviewAction::Comment,
            body: "review".to_owned(),
        },
    )
    .await
    .unwrap();
    assert!(receipt.confirmed);
    let submitted = source.submitted.lock().unwrap();
    assert_eq!(submitted.len(), EXPECTED_SINGLE_ROW);
    assert_eq!(submitted[0].full_path, NEW_PATH);
}

#[tokio::test]
async fn review_reads_refuse_a_path_that_names_another_project_than_the_stored_id() {
    let source = RenamedSource::new(MOVED_STATUS);
    let mut other = repository_at(&source.connection_id(), NEW_PATH);
    other.remote_id = OTHER_REMOTE_ID.to_owned();

    let refused = resolve_current_provider_repository(&source, &other).await;

    assert!(matches!(refused, Err(Error::Validation { .. })), "{:?}", refused.err());
}

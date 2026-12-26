use std::sync::{Arc, Mutex};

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
const NUMBER: u64 = 7;
const NEWEST_NOTE_AT: &str = "2026-12-11T11:00:00Z";
const SERVER_DATE: &str = "Fri, 11 Dec 2026 12:00:00 GMT";
const SERVER_DATE_SECONDS: i64 = 1_796_990_400;
const NOTES_PATH: &str = "/api/v4/projects/42/merge_requests/7/notes";
const DISCUSSIONS_PATH: &str = "/api/v4/projects/42/merge_requests/7/discussions";
const PIPELINES_PATH: &str = "/api/v4/projects/42/merge_requests/7/pipelines";
const HEAD: &str = "1111111111111111111111111111111111111111";
const ORDERED_BY_UPDATED_AT: &str = "order_by=updated_at";
const NEWEST_FIRST: &str = "sort=desc";
const ONE_NOTE: &str = "per_page=1";
const SAME_SECOND_NOTE_AT: &str = "2026-12-11T12:00:00Z";
const RESUME_OVERLAP_SECONDS: i64 = 120;
const DATE_HEADER: &str = "date";

struct GitlabTransport {
    requests: Mutex<Vec<String>>,
    newest_note_at: &'static str,
}

impl GitlabTransport {
    fn new() -> Arc<Self> {
        Self::with_newest_note_at(NEWEST_NOTE_AT)
    }

    fn with_newest_note_at(newest_note_at: &'static str) -> Arc<Self> {
        Arc::new(Self { requests: Mutex::new(Vec::new()), newest_note_at })
    }

    fn requested(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpTransport for GitlabTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path().to_owned();
            self.requests.lock().unwrap().push(format!(
                "{path}?{}",
                request.url().query().map(str::to_owned).unwrap_or_default()
            ));
            let payload: Value = if path == NOTES_PATH {
                json!([{
                    "id": 3, "updated_at": self.newest_note_at, "created_at": self.newest_note_at}])
            } else if path == PIPELINES_PATH {
                json!([
                    {"id": 15, "iid": 15, "project_id": 42, "sha": HEAD, "status": "success",
                        "source": "merge_request_event", "ref": "refs/merge-requests/7/head"},
                    {"id": 14, "iid": 14, "project_id": 42, "sha": HEAD, "status": "failed",
                        "source": "push", "ref": "feature"},
                    {"id": 13, "iid": 13, "project_id": 42, "sha": HEAD, "status": "failed",
                        "source": "merge_request_event", "ref": "refs/merge-requests/7/head"},
                    {"id": 12, "iid": 12, "project_id": 42, "sha": HEAD, "status": "failed",
                        "ref": "feature"},
                    {"id": 11, "iid": 11, "project_id": 42, "sha": HEAD, "status": "failed",
                        "source": "parent_pipeline", "ref": "feature"},
                    {"id": 10, "iid": 10, "project_id": 42, "sha": HEAD, "status": "success",
                        "source": "parent_pipeline", "ref": "feature"}
                ])
            } else if path == DISCUSSIONS_PATH {
                json!([{"id": "d1", "notes": [{
                    "id": 3, "body": "text", "created_at": NEWEST_NOTE_AT,
                    "author": {"username": "reviewer"}}]}])
            } else {
                json!([])
            };
            let mut headers = HeaderMap::new();
            headers.append(
                HeaderName::from_static(DATE_HEADER),
                HeaderValue::from_static(SERVER_DATE),
            );
            transport_ok(headers, &payload)
        })
    }
}

fn transport_ok(headers: HeaderMap, payload: &Value) -> TransportResult {
    Ok(HttpResponse { status: StatusCode::OK, headers, body: serde_json::to_vec(payload).unwrap() })
}

fn adapter(transport: Arc<GitlabTransport>) -> (Adapter, RepositoryIdentity) {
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
        AuthScheme::GitLabPrivateToken,
        ApiToken::new(FIXTURE_TOKEN).unwrap(),
    )
    .unwrap();
    let client = ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap();
    let repository = RepositoryIdentity::new(
        scope,
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    );
    (Adapter::for_kind(ProviderKind::GitLab, client).unwrap(), repository)
}

fn newest_note_seconds() -> i64 {
    Timestamp::parse(NEWEST_NOTE_AT, "updated_at").unwrap().epoch_seconds()
}

#[tokio::test]
async fn a_gitlab_thread_delta_after_the_newest_note_is_not_modified_without_listing_discussions() {
    let transport = GitlabTransport::new();
    let (adapter, repository) = adapter(transport.clone());

    let fetched = adapter
        .comments_if_changed(
            &repository,
            NUMBER,
            PageCursor::First,
            Some(newest_note_seconds()),
            None,
        )
        .await
        .unwrap();

    assert!(matches!(
        fetched,
        ConditionalFetch::NotModified { server_at: Some(SERVER_DATE_SECONDS) }
    ));
    let requested = transport.requested();
    assert_eq!(requested.len(), 1);
    assert!(requested[0].starts_with(NOTES_PATH));
    for parameter in [ORDERED_BY_UPDATED_AT, NEWEST_FIRST, ONE_NOTE] {
        assert!(requested[0].contains(parameter));
    }
}

async fn fetch_since(transport: Arc<GitlabTransport>, since: i64) -> ConditionalFetch<usize> {
    let (adapter, repository) = adapter(transport);
    match adapter
        .comments_if_changed(&repository, NUMBER, PageCursor::First, Some(since), None)
        .await
        .unwrap()
    {
        ConditionalFetch::NotModified { server_at } => ConditionalFetch::NotModified { server_at },
        ConditionalFetch::Fresh { value, validator, server_at } => {
            ConditionalFetch::Fresh { value: value.items.len(), validator, server_at }
        }
    }
}

#[tokio::test]
async fn a_gitlab_note_in_the_same_second_as_the_probe_date_is_listed_on_the_next_sync() {
    let transport = GitlabTransport::with_newest_note_at(SAME_SECOND_NOTE_AT);

    let resumed = fetch_since(transport, SERVER_DATE_SECONDS - RESUME_OVERLAP_SECONDS).await;

    assert!(matches!(resumed, ConditionalFetch::Fresh { value: 1, .. }));
}

#[tokio::test]
async fn only_an_older_gitlab_pipeline_of_the_same_source_and_ref_is_superseded() {
    let (adapter, repository) = adapter(GitlabTransport::new());
    let anchor = |ref_name: &str| BranchAnchor {
        repository_id: None,
        full_path: None,
        ref_name: ref_name.to_owned(),
        commit_oid: None,
    };
    let at = Timestamp::parse(NEWEST_NOTE_AT, "updated_at").unwrap();
    let request = ChangeRequest {
        id: "1".to_owned(),
        number: NUMBER,
        title: String::new(),
        body: String::new(),
        state: ChangeRequestState::Open,
        draft: false,
        author: "author".to_owned(),
        source: anchor("feature"),
        target: anchor("main"),
        from_fork: false,
        maintainers_can_edit: None,
        head_oid: HEAD.to_owned(),
        base_oid: None,
        changed_files: None,
        commit_count: None,
        web_url: String::new(),
        created_at: at.clone(),
        updated_at: at,
        native_stack: None,
        display: Default::default(),
    };

    let page = adapter.checks(&repository, &request, PageCursor::First, false).await.unwrap();

    assert_eq!(page.items.len(), 6);
    let superseded: Vec<&str> =
        page.items.iter().filter(|check| check.superseded).map(|check| check.id.as_str()).collect();
    assert_eq!(superseded, ["13"]);
}

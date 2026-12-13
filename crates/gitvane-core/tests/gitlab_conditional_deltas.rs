use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::Adapter;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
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
const ORDERED_BY_UPDATED_AT: &str = "order_by=updated_at";
const NEWEST_FIRST: &str = "sort=desc";
const ONE_NOTE: &str = "per_page=1";
const SAME_SECOND_NOTE_AT: &str = "2026-12-11T12:00:00Z";
const SKEWED_NOTE_AT: &str = "2026-12-11T12:00:05Z";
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

#[tokio::test]
async fn a_gitlab_thread_delta_before_the_newest_note_lists_the_discussions() {
    let transport = GitlabTransport::new();
    let (adapter, repository) = adapter(transport.clone());

    let fetched = adapter
        .comments_if_changed(
            &repository,
            NUMBER,
            PageCursor::First,
            Some(newest_note_seconds() - 1),
            None,
        )
        .await
        .unwrap();

    let ConditionalFetch::Fresh { value, .. } = fetched else {
        panic!("a note newer than the cursor must refetch the discussions");
    };
    assert_eq!(value.items.len(), 1);
    let requested = transport.requested();
    assert_eq!(requested.len(), 2);
    assert!(requested[1].starts_with(DISCUSSIONS_PATH));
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
async fn a_gitlab_note_newer_than_the_server_date_is_listed_instead_of_rejected() {
    let transport = GitlabTransport::with_newest_note_at(SKEWED_NOTE_AT);

    let fetched = fetch_since(transport.clone(), SERVER_DATE_SECONDS).await;

    assert!(matches!(fetched, ConditionalFetch::Fresh { value: 1, .. }));
    assert_eq!(transport.requested().len(), 2);
}

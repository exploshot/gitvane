use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::Adapter;
use gitvane_core::pull_request_snapshots::snapshot_source;
use gitvane_core::stack_submission::SubmissionConnection;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Request, StatusCode};
use serde_json::json;
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind,
};
use workspace_runtime::pull_request_snapshot::DeltaSource;

const API_ORIGIN: &str = "https://gitlab.com/api/v4";
const WEB_ORIGIN: &str = "https://gitlab.com";
const CANONICAL_ORIGIN: &str = "https://gitlab.com:443";
const HOST: &str = "gitlab.com";
const ACCOUNT_ID: &str = "1";
const REMOTE_REPOSITORY_ID: &str = "42";
const FULL_PATH: &str = "group/project";
const LOGIN: &str = "viewer";
const CREDENTIAL: &str = "keychain:gitlab.com/1";
const TOKEN: &str = "fixture-token-never-live";
const ETAG: &str = "\"discussions-v1\"";
const ETAG_HEADER: &str = "etag";
const DATE_HEADER: &str = "date";
const SERVER_DATE: &str = "Tue, 15 Dec 2026 12:00:00 GMT";
const NUMBER: u64 = 7;
const EXPECTED_UPSERTS: usize = 1;

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

struct Connection(Adapter);

impl SubmissionConnection for Connection {
    fn adapter(&self) -> &Adapter {
        &self.0
    }
}

fn discussions_reply() -> TransportResult {
    let body = json!([{
        "id": "aaaa1111",
        "notes": [{
            "id": 1,
            "author": {"username": "ada"},
            "body": "first thread",
            "created_at": "2026-12-01T10:00:00Z",
            "updated_at": "2026-12-01T10:00:00Z",
            "resolvable": true,
            "resolved": false
        }]
    }]);
    let mut headers = HeaderMap::new();
    headers.append(
        HeaderName::from_bytes(ETAG_HEADER.as_bytes()).unwrap(),
        HeaderValue::from_str(ETAG).unwrap(),
    );
    headers.append(
        HeaderName::from_bytes(DATE_HEADER.as_bytes()).unwrap(),
        HeaderValue::from_str(SERVER_DATE).unwrap(),
    );
    Ok(HttpResponse { status: StatusCode::OK, headers, body: serde_json::to_vec(&body).unwrap() })
}

fn connection() -> Arc<dyn SubmissionConnection> {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::Cloud,
        InstanceOrigin::parse(API_ORIGIN).unwrap(),
        InstanceOrigin::parse(WEB_ORIGIN).unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new(ACCOUNT_ID).unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitLab),
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    let transport =
        Arc::new(ScriptedTransport { replies: Mutex::new(VecDeque::from([discussions_reply()])) });
    let adapter = Adapter::for_kind(
        ProviderKind::GitLab,
        ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
    )
    .unwrap();
    Arc::new(Connection(adapter))
}

async fn seeded_store(
    directory: &tempfile::TempDir,
) -> (Arc<store::SqlStore>, PullRequestSnapshotKey) {
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let account = ProviderAccountRecord {
        id: RecordId::generate().unwrap(),
        provider_kind: StoredProviderKind::GitLab,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(HOST).unwrap(),
        origin: CANONICAL_ORIGIN.to_owned(),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: CredentialReference::parse(CREDENTIAL).unwrap(),
        login: Some(LOGIN.to_owned()),
    };
    sql.upsert_provider_account(account.clone()).await.unwrap();
    let repository = ProviderRepositoryRecord {
        id: RecordId::generate().unwrap(),
        provider_account_id: account.id,
        remote_repository_id: REMOTE_REPOSITORY_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    let key = PullRequestSnapshotKey {
        provider_repository_id: repository.id.as_str().to_owned(),
        number: NUMBER,
    };
    sql.upsert_provider_repository(repository).await.unwrap();
    (sql, key)
}

#[tokio::test]
async fn a_mirrored_thread_fetch_keeps_the_validator_and_reports_no_failure() {
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded_store(&directory).await;
    let source = snapshot_source(&sql, directory.path(), connection(), &key).await.unwrap();

    let delta = source.threads_since(None).await.unwrap();

    assert_eq!(delta.upserts.len(), EXPECTED_UPSERTS);
    assert_eq!(delta.mark.validator.as_deref(), Some(ETAG));
    assert!(source.take_mirror_failure().await.is_none());
}

#[tokio::test]
async fn a_rejected_thread_mirror_commits_the_comments_without_a_validator_and_is_reported() {
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded_store(&directory).await;
    let source = snapshot_source(&sql, directory.path(), connection(), &key).await.unwrap();
    sql.close().await.unwrap();

    let delta = source.threads_since(None).await.unwrap();

    assert_eq!(delta.upserts.len(), EXPECTED_UPSERTS);
    assert!(delta.mark.validator.is_none());
    assert!(source.take_mirror_failure().await.is_some());
    assert!(source.take_mirror_failure().await.is_none());
}

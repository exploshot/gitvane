#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

mod provider_service_support;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::pull_request_snapshots::ProviderSnapshotSources;
use providers::transport::{
    HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Request, StatusCode};
use serde_json::json;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind,
};
use workspace_runtime::pull_request_sync_coordinator::DeltaSourceFactory;

const API_ORIGIN: &str = "https://gitlab.com/api/v4";
const WEB_ORIGIN: &str = "https://gitlab.com";
const CANONICAL_ORIGIN: &str = "https://gitlab.com:443";
const HOST: &str = "gitlab.com";
const ACCOUNT_ID: &str = "1";
const REMOTE_REPOSITORY_ID: &str = "42";
const FULL_PATH: &str = "group/project";
const LOGIN: &str = "viewer";
const CREDENTIAL: &str = "keychain:gitlab.com/1";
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
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            if request.url().path() == "/api/v4/user" {
                return Ok(HttpResponse {
                    status: StatusCode::OK,
                    headers: HeaderMap::new(),
                    body: serde_json::to_vec(&json!({
                        "id": ACCOUNT_ID.parse::<u64>().unwrap(),
                        "username": LOGIN,
                    }))
                    .unwrap(),
                });
            }
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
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
    sql.seed_provider_repository(repository).await.unwrap();
    (sql, key)
}

#[tokio::test]
async fn a_rejected_thread_mirror_retains_comments_without_a_validator() {
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded_store(&directory).await;
    let transport =
        Arc::new(ScriptedTransport { replies: Mutex::new(VecDeque::from([discussions_reply()])) });
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("gitlab|https://gitlab.com:443/api/v4|{ACCOUNT_ID}"),
            kind: ProviderKind::GitLab,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: LOGIN.to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    let provider = provider_service_support::restored(
        Arc::clone(&sql),
        &profile,
        transport,
        SpendCaller::ManualRefresh,
    )
    .await;
    let factory = ProviderSnapshotSources {
        provider: Arc::new(provider),
        store: Arc::clone(&sql),
        app_data_dir: directory.path().to_path_buf(),
    };
    let source = factory.source_for(key).await.unwrap();
    sql.close().await.unwrap();

    let delta = source.threads_since(None).await.unwrap();

    assert_eq!(delta.upserts.len(), EXPECTED_UPSERTS);
    assert!(delta.mark.validator.is_none());
}

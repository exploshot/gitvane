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
use serde_json::{Value, json};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{ProviderRepositoryRecord, RecordId};
use workspace_runtime::pull_request_sync_coordinator::DeltaSourceFactory;

const API_ORIGIN: &str = "https://gitlab.com:443/api/v4";
const WEB_ORIGIN: &str = "https://gitlab.com:443";
const ACCOUNT_ID: &str = "1";
const REMOTE_REPOSITORY_ID: &str = "42";
const FULL_PATH: &str = "group/project";
const LOGIN: &str = "viewer";
const ETAG: &str = "\"discussions-v1\"";
const ETAG_HEADER: &str = "etag";
const DATE_HEADER: &str = "date";
const SERVER_DATE: &str = "Tue, 15 Dec 2026 12:00:00 GMT";
const NUMBER: u64 = 7;
const EXPECTED_UPSERTS: usize = 1;
const HEAD_OID: &str = "2a20ba5eda32d793be4a29ea1ca6744865969d92";
const TIMESTAMP: &str = "2026-12-01T10:00:00Z";
const GITHUB_API_ORIGIN: &str = "https://api.github.com:443";
const GITHUB_WEB_ORIGIN: &str = "https://github.com:443";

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

struct RoutedTransport(Vec<(&'static str, HttpResponse)>);

impl HttpTransport for RoutedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            let reply = self.0.iter().find(|(suffix, _)| path.ends_with(suffix));
            Ok(reply.expect("unexpected provider request").1.clone())
        })
    }
}

fn reply(body: &Value) -> HttpResponse {
    HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(body).unwrap(),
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
    let mut reply = reply(&body);
    reply.headers.append(
        HeaderName::from_bytes(ETAG_HEADER.as_bytes()).unwrap(),
        HeaderValue::from_str(ETAG).unwrap(),
    );
    reply.headers.append(
        HeaderName::from_bytes(DATE_HEADER.as_bytes()).unwrap(),
        HeaderValue::from_str(SERVER_DATE).unwrap(),
    );
    Ok(reply)
}

async fn seeded_store(
    directory: &tempfile::TempDir,
    profile: &ProviderProfile,
) -> (Arc<store::SqlStore>, PullRequestSnapshotKey) {
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let scope = gitvane_core::provider_commands::profile_scope(profile).expect("profile scope");
    let registration =
        gitvane_core::provider_adapter::account_registration(&scope, &profile.account)
            .expect("account registration");
    let account = sql.register_provider_account(registration).await.expect("account stored");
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
    let (sql, key) = seeded_store(&directory, &profile).await;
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

#[tokio::test]
async fn a_finished_job_leaves_only_its_newest_status_in_the_snapshot() {
    let branch = |name: &str| json!({"ref": name, "sha": HEAD_OID, "repo": {"id": 42, "full_name": FULL_PATH}});
    let status = |id: u64, context: &str, state: &str| {
        json!({"id": id, "context": context, "state": state,
            "created_at": TIMESTAMP, "updated_at": TIMESTAMP})
    };
    let repository = json!({"id": 42, "full_name": FULL_PATH, "fork": false,
        "default_branch": "main", "html_url": "https://github.com/group/project",
        "permissions": {"pull": true, "push": false, "admin": false}});
    let pull = json!({"id": 900, "number": NUMBER, "title": "title", "body": "", "state": "open",
        "draft": false, "user": {"login": LOGIN}, "head": branch("topic"), "base": branch("main"),
        "html_url": "https://github.com/group/project/pull/7",
        "created_at": TIMESTAMP, "updated_at": TIMESTAMP});
    let statuses = json!([
        status(2, "build", "pending"),
        status(3, "build", "success"),
        status(4, "lint", "success"),
        status(1, "build", "pending"),
    ]);
    let whoami = json!({"id": ACCOUNT_ID.parse::<u64>().unwrap(), "login": LOGIN});
    let transport = Arc::new(RoutedTransport(vec![
        ("/user", reply(&whoami)),
        ("/repos/group/project", reply(&repository)),
        ("/pulls/7", reply(&pull)),
        ("/check-runs", reply(&json!({"total_count": 0, "check_runs": []}))),
        ("/statuses", reply(&statuses)),
    ]));
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{GITHUB_API_ORIGIN}|{ACCOUNT_ID}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: LOGIN.to_owned(),
            api_origin: GITHUB_API_ORIGIN.to_owned(),
            web_origin: GITHUB_WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded_store(&directory, &profile).await;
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

    let delta = source.checks(HEAD_OID.to_owned(), None).await.unwrap();

    let kept: Vec<(&str, Option<&str>)> = delta
        .upserts
        .iter()
        .map(|check| (check.id.as_str(), check.body.conclusion.as_deref()))
        .collect();
    assert_eq!(kept, [("3", Some("success")), ("4", Some("success"))]);
}

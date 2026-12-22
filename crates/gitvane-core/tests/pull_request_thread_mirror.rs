use std::sync::Arc;

use gitvane_core::provider_adapter::Adapter;
use gitvane_core::pull_request_snapshots::snapshot_source;
use gitvane_core::stack_submission::SubmissionConnection;
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Request, StatusCode};
use serde_json::{Value, json};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, ProviderRepositoryRecord, RecordId,
    StoredDeployment, StoredProviderKind,
};
use workspace_runtime::pull_request_snapshot::DeltaSource;

const ACCOUNT_ID: &str = "1";
const REMOTE_REPOSITORY_ID: &str = "42";
const FULL_PATH: &str = "group/project";
const LOGIN: &str = "viewer";
const TOKEN: &str = "fixture-token-never-live";
const ETAG: &str = "\"discussions-v1\"";
const ETAG_HEADER: &str = "etag";
const DATE_HEADER: &str = "date";
const SERVER_DATE: &str = "Tue, 15 Dec 2026 12:00:00 GMT";
const NUMBER: u64 = 7;
const EXPECTED_UPSERTS: usize = 1;
const HEAD_OID: &str = "2a20ba5eda32d793be4a29ea1ca6744865969d92";
const TIMESTAMP: &str = "2026-12-01T10:00:00Z";
const GITLAB: Host = Host {
    kind: ProviderKind::GitLab,
    stored: StoredProviderKind::GitLab,
    name: "gitlab.com",
    api_origin: "https://gitlab.com/api/v4",
};
const GITHUB: Host = Host {
    kind: ProviderKind::GitHub,
    stored: StoredProviderKind::GitHub,
    name: "github.com",
    api_origin: "https://api.github.com",
};

#[derive(Clone, Copy)]
struct Host {
    kind: ProviderKind,
    stored: StoredProviderKind,
    name: &'static str,
    api_origin: &'static str,
}

impl Host {
    fn web_origin(self) -> String {
        format!("https://{}", self.name)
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

struct Connection(Adapter);

impl SubmissionConnection for Connection {
    fn adapter(&self) -> &Adapter {
        &self.0
    }
}

fn reply(body: &Value) -> HttpResponse {
    HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(body).unwrap(),
    }
}

fn discussions_reply() -> HttpResponse {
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
    reply
}

fn connection(
    host: Host,
    replies: Vec<(&'static str, HttpResponse)>,
) -> Arc<dyn SubmissionConnection> {
    let instance = ProviderInstance::new(
        host.kind,
        Deployment::Cloud,
        InstanceOrigin::parse(host.api_origin).unwrap(),
        InstanceOrigin::parse(&host.web_origin()).unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new(ACCOUNT_ID).unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(host.kind),
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    let transport = Arc::new(RoutedTransport(replies));
    let adapter = Adapter::for_kind(
        host.kind,
        ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
    )
    .unwrap();
    Arc::new(Connection(adapter))
}

async fn seeded_store(
    directory: &tempfile::TempDir,
    host: Host,
) -> (Arc<store::SqlStore>, PullRequestSnapshotKey) {
    let sql = Arc::new(store::open_app_sql_store(directory.path()).unwrap());
    let account = ProviderAccountRecord {
        id: RecordId::generate().unwrap(),
        provider_kind: host.stored,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(host.name).unwrap(),
        origin: format!("{}:443", host.web_origin()),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: CredentialReference::parse(&format!(
            "keychain:{}/{ACCOUNT_ID}",
            host.name
        ))
        .unwrap(),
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
async fn a_rejected_thread_mirror_commits_the_comments_without_a_validator_and_is_reported() {
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded_store(&directory, GITLAB).await;
    let connection = connection(GITLAB, vec![("/discussions", discussions_reply())]);
    let source = snapshot_source(&sql, directory.path(), connection, &key).await.unwrap();
    sql.close().await.unwrap();

    let delta = source.threads_since(None).await.unwrap();

    assert_eq!(delta.upserts.len(), EXPECTED_UPSERTS);
    assert!(delta.mark.validator.is_none());
    assert!(source.take_mirror_failure().await.is_some());
    assert!(source.take_mirror_failure().await.is_none());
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
    let replies = vec![
        ("/repos/group/project", reply(&repository)),
        ("/pulls/7", reply(&pull)),
        ("/check-runs", reply(&json!({"total_count": 0, "check_runs": []}))),
        ("/statuses", reply(&statuses)),
    ];
    let directory = tempfile::tempdir().unwrap();
    let (sql, key) = seeded_store(&directory, GITHUB).await;
    let source =
        snapshot_source(&sql, directory.path(), connection(GITHUB, replies), &key).await.unwrap();

    let delta = source.checks(HEAD_OID.to_owned(), None).await.unwrap();

    let kept: Vec<(&str, Option<&str>)> = delta
        .upserts
        .iter()
        .map(|check| (check.id.as_str(), check.body.conclusion.as_deref()))
        .collect();
    assert_eq!(kept, [("3", Some("success")), ("4", Some("success"))]);
}

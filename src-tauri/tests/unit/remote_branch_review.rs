use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::Adapter;
use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
};
use providers::github::GithubAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult, origin::InstanceOrigin,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewResolution, WorkspaceReview,
    provider::{
        ProviderAccount, ProviderDeployment, ProviderKind as DtoProviderKind, ProviderRepository,
    },
};
use store::RecordId;

use super::*;

const ACCOUNT_ID: &str = "fixture-account";
const REMOTE_ID: &str = "42";
const FULL_PATH: &str = "fixture/repository";
const SOURCE_BRANCH: &str = "topic";
const HEAD_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECOND_PAGE_URL: &str = "https://api.github.com/repositories/42/pulls?per_page=100&page=2";
const THIRD_PAGE_URL: &str = "https://api.github.com/repositories/42/pulls?per_page=100&page=3";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()) })
    }

    fn assert_exhausted(&self) {
        assert!(self.replies.lock().unwrap().is_empty(), "unexpected unused provider reply");
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn scope() -> AccountScope {
    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    let instance = ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api, web);
    AccountScope::new(instance, AccountId::new(ACCOUNT_ID).unwrap())
}

fn connection_id() -> String {
    scope().id()
}

fn connection(transport: Arc<ScriptedTransport>) -> Arc<Connection> {
    let scope = scope();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let adapter = Adapter::GitHub(
        GithubAdapter::new(ApiClient::new(credential, transport).unwrap()).unwrap(),
    );
    Arc::new(Connection::new(
        ProviderAccount {
            connection_id: connection_id(),
            kind: DtoProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com".to_owned(),
            web_origin: "https://github.com".to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ))
}

fn response(value: Value, next: Option<&str>) -> TransportResult {
    let mut headers = HeaderMap::new();
    if let Some(next) = next {
        headers.insert("link", format!("<{next}>; rel=\"next\"").parse().unwrap());
    }
    Ok(HttpResponse { status: StatusCode::OK, headers, body: serde_json::to_vec(&value).unwrap() })
}

fn repository() -> TransportResult {
    response(
        json!({"id":42,"full_name":FULL_PATH,"fork":false,"default_branch":"main","html_url":"https://github.com/fixture/repository"}),
        None,
    )
}

fn pull(number: u64, source_branch: &str, head_oid: &str, from_fork: bool) -> Value {
    let source_repository = if from_fork {
        json!({"id":99,"full_name":"fork/repository"})
    } else {
        json!({"id":42,"full_name":FULL_PATH})
    };
    json!({
        "id": number, "number":number, "title":"fixture", "body":"fixture", "state":"open",
        "draft":false, "user":{"login":"fixture"},
        "head":{"repo":source_repository,"ref":source_branch,"sha":head_oid},
        "base":{"repo":{"id":42,"full_name":FULL_PATH},"ref":"main","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "html_url":format!("https://github.com/fixture/repository/pull/{number}"),
        "created_at":"2026-09-20T12:00:00Z", "updated_at":"2026-09-20T12:00:00Z"
    })
}

fn provider_repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: connection_id(),
        remote_id: REMOTE_ID.to_owned(),
        full_path: FULL_PATH.to_owned(),
        web_url: "https://github.com/fixture/repository".to_owned(),
        can_write: false,
    }
}

async fn service(
    transport: Arc<ScriptedTransport>,
    account_id: RecordId,
) -> (tempfile::TempDir, ProviderService) {
    let temp = tempfile::TempDir::new().unwrap();
    let store = Arc::new(store::open_app_sql_store(temp.path()).unwrap());
    let service = ProviderService::new(Arc::clone(&store), store).unwrap();
    service.install_test_connection(connection(transport), account_id).await;
    (temp, service)
}

#[tokio::test]
async fn remote_branch_review_scans_a_next_page_before_resolving() {
    let transport = ScriptedTransport::new(vec![
        repository(),
        response(json!([pull(1, "other", HEAD_OID, false)]), Some(SECOND_PAGE_URL)),
        repository(),
        response(json!([pull(7, SOURCE_BRANCH, HEAD_OID, false)]), None),
    ]);
    let account_id = RecordId::generate().unwrap();
    let (_temp, service) = service(Arc::clone(&transport), account_id.clone()).await;

    let resolution = service
        .resolve_live_remote_branch_review(
            &account_id,
            provider_repository(),
            SOURCE_BRANCH,
            HEAD_OID,
        )
        .await
        .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Resolved {
            review: WorkspaceReview {
                connection_id: connection_id(),
                remote_id: REMOTE_ID.to_owned(),
                full_path: FULL_PATH.to_owned(),
                number: 7,
            },
        }
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn remote_branch_review_refuses_a_repeated_provider_cursor() {
    let transport = ScriptedTransport::new(vec![
        repository(),
        response(json!([]), Some(SECOND_PAGE_URL)),
        repository(),
        response(json!([]), Some(THIRD_PAGE_URL)),
        repository(),
        response(json!([]), Some(SECOND_PAGE_URL)),
    ]);
    let account_id = RecordId::generate().unwrap();
    let (_temp, service) = service(Arc::clone(&transport), account_id.clone()).await;

    let resolution = service
        .resolve_live_remote_branch_review(
            &account_id,
            provider_repository(),
            SOURCE_BRANCH,
            HEAD_OID,
        )
        .await
        .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::RepeatedInventoryCursor,
        }
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn remote_branch_review_refuses_an_exact_fork_match() {
    let transport = ScriptedTransport::new(vec![
        repository(),
        response(json!([pull(7, SOURCE_BRANCH, HEAD_OID, true)]), None),
    ]);
    let account_id = RecordId::generate().unwrap();
    let (_temp, service) = service(Arc::clone(&transport), account_id.clone()).await;

    let resolution = service
        .resolve_live_remote_branch_review(
            &account_id,
            provider_repository(),
            SOURCE_BRANCH,
            HEAD_OID,
        )
        .await
        .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::ForkPullRequest,
        }
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn remote_branch_review_requires_the_current_connection_account_binding() {
    let transport = ScriptedTransport::new(Vec::new());
    let registered_account_id = RecordId::generate().unwrap();
    let requested_account_id = RecordId::generate().unwrap();
    let (_temp, service) = service(Arc::clone(&transport), registered_account_id).await;

    let resolution = service
        .resolve_live_remote_branch_review(
            &requested_account_id,
            provider_repository(),
            SOURCE_BRANCH,
            HEAD_OID,
        )
        .await
        .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::DisconnectedAccount,
        }
    );
    transport.assert_exhausted();
}

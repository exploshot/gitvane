use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{submit_review, Adapter, ReviewSubmission};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::{header::HeaderMap, Method, Request, StatusCode};
use serde_json::{json, Value};
use shared_errors::Error;
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const START: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CREATED: &str = "2026-09-06T12:00:00Z";
const TOKEN: &str = "fixture-token";
const NUMBER: u64 = 7;

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn requests(&self) -> std::sync::MutexGuard<'_, Vec<Request>> {
        self.requests.lock().unwrap()
    }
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

fn failure() -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::BAD_REQUEST,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&json!({"message":"invalid position"})).unwrap(),
    })
}

fn merge_request() -> Value {
    json!({"id":900,"iid":NUMBER,"title":"Review","description":"body","state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":99,"target_project_id":42,
        "source_branch":"topic","target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":BASE,"start_sha":START},
        "web_url":"https://gitlab.com/group/project/-/merge_requests/7",
        "created_at":CREATED,"updated_at":CREATED})
}

fn discussion() -> Value {
    json!({"id":"discussion","notes":[{"id":1,"author":{"username":"reviewer"},
        "body":"inline","created_at":CREATED,"resolvable":true,"resolved":false,
        "position":{"position_type":"text","head_sha":HEAD,"base_sha":BASE,
            "start_sha":START,"new_path":"src/new.rs","old_path":"src/old.rs",
            "new_line":7,"old_line":null}}]})
}

fn adapter(transport: Arc<ScriptedTransport>) -> (Adapter, ProviderRepository) {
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
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    let adapter =
        Adapter::for_kind(ProviderKind::GitLab, ApiClient::new(credential, transport).unwrap())
            .unwrap();
    let repository = ProviderRepository {
        connection_id: scope.id(),
        remote_id: "42".into(),
        full_path: "group/project".into(),
        web_url: "https://gitlab.com/group/project".into(),
        can_write: true,
    };
    (adapter, repository)
}

fn submission() -> ReviewSubmission {
    ReviewSubmission {
        number: NUMBER,
        base_oid: Some(BASE.into()),
        expected_head: HEAD.into(),
        verdict: ReviewVerdict::Commented,
        body: "overall review".into(),
        comments: vec![DraftComment {
            path: "src/new.rs".into(),
            side: DiffSide::Modified,
            line: 7,
            body: "inline".into(),
        }],
    }
}

#[tokio::test]
async fn gitlab_review_posts_positioned_discussion_before_body() {
    let transport = ScriptedTransport::new(vec![
        response(merge_request()),
        response(json!([{"new_path":"src/new.rs","old_path":"src/old.rs",
            "renamed_file":true,"new_file":false,"deleted_file":false}])),
        response(merge_request()),
        response(discussion()),
        response(merge_request()),
        response(json!({"id":2,"author":{"username":"reviewer"},"body":"overall review",
            "created_at":CREATED})),
    ]);
    let (adapter, repository) = adapter(transport.clone());
    let receipt = submit_review(&adapter, true, &repository, submission()).await.unwrap();
    assert!(receipt.confirmed);
    let requests = transport.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[3].method(), Method::POST);
    assert!(requests[3].url().path().ends_with("/merge_requests/7/discussions"));
    let payload: Value =
        serde_json::from_slice(requests[3].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["body"], "inline");
    assert_eq!(
        payload["position"],
        json!({"position_type":"text","base_sha":BASE,
        "head_sha":HEAD,"start_sha":START,"old_path":"src/old.rs",
        "new_path":"src/new.rs","new_line":7})
    );
    assert!(requests[5].url().path().ends_with("/merge_requests/7/notes"));
}

#[tokio::test]
async fn gitlab_discussion_api_error_prevents_review_body_submission() {
    let transport = ScriptedTransport::new(vec![
        response(merge_request()),
        response(json!([{"new_path":"src/new.rs","old_path":"src/old.rs",
            "renamed_file":true,"new_file":false,"deleted_file":false}])),
        response(merge_request()),
        response(discussion()),
        response(merge_request()),
        failure(),
    ]);
    let (adapter, repository) = adapter(transport.clone());
    let mut review = submission();
    review.comments.push(DraftComment {
        path: "src/new.rs".into(),
        side: DiffSide::Original,
        line: 5,
        body: "second inline".into(),
    });
    let result = submit_review(&adapter, true, &repository, review).await;
    assert!(matches!(
        result,
        Err(Error::Dispatch { source, .. })
            if matches!(*source, Error::ProviderResponse { status_code: 400, .. })
    ));
    let requests = transport.requests();
    assert_eq!(requests.len(), 6);
    assert!(requests.iter().all(|request| !request.url().path().ends_with("/notes")));
    let payload: Value =
        serde_json::from_slice(requests[5].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["position"]["old_line"], 5);
    assert!(payload["position"].get("new_line").is_none());
}

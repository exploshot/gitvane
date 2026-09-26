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
use reqwest::{header::HeaderMap, Request, StatusCode};
use serde_json::{json, Value};
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CREATED: &str = "2026-09-06T12:00:00Z";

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

fn merge_request() -> Value {
    json!({
        "id": 900, "iid": 7, "title": "Review", "description": "body",
        "state": "opened", "draft": false, "author": {"username": "author"},
        "source_project_id": 99, "target_project_id": 42,
        "source_branch": "topic", "target_branch": "main", "sha": HEAD,
        "diff_refs": {"head_sha": HEAD, "base_sha": BASE, "start_sha": BASE},
        "web_url": "https://gitlab.com/group/project/-/merge_requests/7",
        "created_at": CREATED, "updated_at": CREATED
    })
}

#[tokio::test]
async fn gitlab_submission_posts_saved_inline_comment_to_the_retained_diff() {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(VecDeque::from(vec![
            response(merge_request()),
            response(merge_request()),
            response(json!({"id": "discussion-1", "notes": [{
                "id": 1, "author": {"username": "reviewer"}, "body": "inline",
                "created_at": CREATED, "resolvable": true, "resolved": false,
                "position": {"position_type": "text", "head_sha": HEAD,
                    "base_sha": BASE, "start_sha": BASE,
                    "new_path": "src/main.rs", "old_path": "src/main.rs",
                    "new_line": 7, "old_line": null}
            }]})),
        ])),
        requests: Mutex::new(Vec::new()),
    });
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
    let adapter = Adapter::for_kind(
        ProviderKind::GitLab,
        ApiClient::new(credential, transport.clone()).unwrap(),
    )
    .unwrap();
    let repository = ProviderRepository {
        connection_id: scope.id().to_string(),
        remote_id: "42".into(),
        full_path: "group/project".into(),
        web_url: "https://gitlab.com/group/project".into(),
        can_write: true,
    };
    let result = submit_review(
        &adapter,
        true,
        &repository,
        ReviewSubmission {
            number: 7,
            expected_head: HEAD.into(),
            verdict: ReviewVerdict::Commented,
            body: String::new(),
            comments: vec![DraftComment {
                path: "src/main.rs".into(),
                side: DiffSide::Modified,
                line: 7,
                body: "inline".into(),
            }],
        },
    )
    .await
    .unwrap();
    assert!(result.confirmed);
    assert_eq!(result.receipt_id.as_deref(), Some("discussion-1"));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let submitted: Value =
        serde_json::from_slice(requests[2].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(submitted["position"]["head_sha"], HEAD);
    assert_eq!(submitted["position"]["base_sha"], BASE);
    assert_eq!(submitted["position"]["new_line"], 7);
}

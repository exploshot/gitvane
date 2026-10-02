use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewSubmission, submit_review};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{DiffSide, DraftComment, ReviewVerdict};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MOVED_BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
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

fn changed_file(new_path: &str, old_path: &str) -> Value {
    json!({
        "new_path": new_path, "old_path": old_path,
        "new_file": false, "renamed_file": new_path != old_path,
        "deleted_file": false, "diff": "@@ -7 +7 @@\n-old\n+new\n"
    })
}

fn fixture(replies: Vec<TransportResult>) -> (Adapter, ProviderRepository, Arc<ScriptedTransport>) {
    let transport = Arc::new(ScriptedTransport {
        replies: Mutex::new(VecDeque::from(replies)),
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
    (adapter, repository, transport)
}

fn submission(path: &str) -> ReviewSubmission {
    ReviewSubmission {
        number: 7,
        expected_head: HEAD.into(),
        expected_base: Some(BASE.into()),
        verdict: ReviewVerdict::Commented,
        body: String::new(),
        comments: vec![DraftComment {
            path: path.into(),
            side: DiffSide::Modified,
            line: 7,
            body: "inline".into(),
        }],
    }
}

fn discussion(path: &str, old_path: &str) -> Value {
    json!({"id": "discussion-1", "notes": [{
        "id": 1, "author": {"username": "reviewer"}, "body": "inline",
        "created_at": CREATED, "resolvable": true, "resolved": false,
        "position": {"position_type": "text", "head_sha": HEAD,
            "base_sha": BASE, "start_sha": BASE,
            "new_path": path, "old_path": old_path,
            "new_line": 7, "old_line": null}
    }]})
}

#[tokio::test]
async fn gitlab_submission_posts_saved_inline_comment_to_the_retained_diff() {
    let (adapter, repository, transport) = fixture(vec![
        response(merge_request()),
        response(json!([changed_file("src/main.rs", "src/main.rs")])),
        response(merge_request()),
        response(discussion("src/main.rs", "src/main.rs")),
    ]);
    let result =
        submit_review(&adapter, true, &repository, submission("src/main.rs")).await.unwrap();
    assert!(result.confirmed);
    assert_eq!(result.receipt_id.as_deref(), Some("discussion-1"));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    let submitted: Value =
        serde_json::from_slice(requests[3].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(submitted["position"]["head_sha"], HEAD);
    assert_eq!(submitted["position"]["base_sha"], BASE);
    assert_eq!(submitted["position"]["new_line"], 7);
}

#[tokio::test]
async fn gitlab_submission_rejects_a_changed_diff_base_before_posting() {
    let mut moved = merge_request();
    moved["diff_refs"]["base_sha"] = json!(MOVED_BASE);
    let (adapter, repository, transport) = fixture(vec![response(moved)]);
    let error = submit_review(&adapter, true, &repository, submission("src/main.rs"))
        .await
        .expect_err("changed saved base rejected");
    assert!(error.to_string().contains("review diff base changed"));
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method(), reqwest::Method::GET);
}

#[tokio::test]
async fn gitlab_submission_preserves_the_previous_path_of_a_renamed_file() {
    let (adapter, repository, transport) = fixture(vec![
        response(merge_request()),
        response(json!([changed_file("src/new.rs", "src/old.rs")])),
        response(merge_request()),
        response(discussion("src/new.rs", "src/old.rs")),
    ]);
    let result = submit_review(&adapter, true, &repository, submission("src/new.rs"))
        .await
        .expect("renamed inline review submitted");
    assert!(result.confirmed);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    let submitted: Value =
        serde_json::from_slice(requests[3].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(submitted["position"]["new_path"], "src/new.rs");
    assert_eq!(submitted["position"]["old_path"], "src/old.rs");
}

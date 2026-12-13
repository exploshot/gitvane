// see NGG-3984

use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewSubmission, submit_review};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::ReviewVerdict;
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{Method, Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_types::provider::ProviderRepository;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CREATED: &str = "2026-12-13T12:00:00Z";
const NUMBER: u64 = 7;
const REPOSITORY_ID: u64 = 42;
const PENDING_REVIEW_NODE: &str = "PRR_kwDOAAAB";
const PULL_REQUEST_NODE: &str = "PR_kwDOAAAB";
const REPOSITORY_PATH: &str = "/repos/group/project";
const PULL_PATH: &str = "/repositories/42/pulls/7";
const REVIEWS_PATH: &str = "/repositories/42/pulls/7/reviews";
const ISSUE_COMMENTS_PATH: &str = "/repositories/42/issues/7/comments";
const GRAPHQL_PATH_SUFFIX: &str = "graphql";
const SUBMIT_MUTATION: &str = "submitPullRequestReview";

struct GithubStub {
    requests: Mutex<Vec<(Method, String, Value)>>,
}

impl GithubStub {
    fn mutations(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(_, _, body)| body["query"].as_str().map(str::to_owned))
            .collect()
    }

    fn created_reviews(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, path, _)| method == Method::POST && path == REVIEWS_PATH)
            .count()
    }
}

fn reply(value: Value) -> TransportResult {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn graphql_reply(query: &str) -> Value {
    if query.contains(SUBMIT_MUTATION) {
        return json!({"data":{"submitPullRequestReview":{
            "pullRequestReview":{"id":PENDING_REVIEW_NODE,"state":"APPROVED"}}}});
    }
    json!({"data":{"repository":{"databaseId":REPOSITORY_ID,"pullRequest":{
        "number":NUMBER,
        "reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}}}}})
}

impl HttpTransport for GithubStub {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path().to_owned();
            let body: Value = match request.body().and_then(|body| body.as_bytes()) {
                Some(bytes) => serde_json::from_slice(bytes).unwrap(),
                None => Value::Null,
            };
            self.requests.lock().unwrap().push((
                request.method().clone(),
                path.clone(),
                body.clone(),
            ));
            if path.ends_with(GRAPHQL_PATH_SUFFIX) {
                return reply(graphql_reply(body["query"].as_str().unwrap()));
            }
            match path.as_str() {
                REPOSITORY_PATH => reply(json!({"id":REPOSITORY_ID,"full_name":"group/project",
                    "fork":false,"default_branch":"main",
                    "permissions":{"pull":true,"push":true,"admin":false},
                    "html_url":"https://github.com/group/project"})),
                PULL_PATH => reply(json!({"id":900,"node_id":PULL_REQUEST_NODE,"number":NUMBER,
                    "title":"Review","body":"body","state":"open","draft":false,
                    "user":{"login":"author"},
                    "head":{"repo":{"id":REPOSITORY_ID,"full_name":"group/project"},"ref":"topic","sha":HEAD},
                    "base":{"repo":{"id":REPOSITORY_ID,"full_name":"group/project"},"ref":"main","sha":BASE},
                    "html_url":"https://github.com/group/project/pull/7",
                    "created_at":CREATED,"updated_at":CREATED})),
                REVIEWS_PATH if request.method() == Method::GET => reply(json!([{"id":25,
                    "node_id":PENDING_REVIEW_NODE,"user":{"login":"viewer"},"state":"PENDING",
                    "body":"","commit_id":HEAD}])),
                ISSUE_COMMENTS_PATH => reply(json!([])),
                _ => Ok(HttpResponse {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    headers: HeaderMap::new(),
                    body: serde_json::to_vec(&json!({"message":"Validation Failed"})).unwrap(),
                }),
            }
        })
    }
}

fn adapter(transport: Arc<GithubStub>) -> (Adapter, ProviderRepository) {
    let instance = ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse("https://api.github.com").unwrap(),
        InstanceOrigin::parse("https://github.com").unwrap(),
    );
    let scope = AccountScope::new(instance, AccountId::new("1").unwrap());
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let adapter = Adapter::for_kind(
        ProviderKind::GitHub,
        ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap(),
    )
    .unwrap();
    let repository = ProviderRepository {
        connection_id: scope.id(),
        remote_id: REPOSITORY_ID.to_string(),
        full_path: "group/project".into(),
        web_url: "https://github.com/group/project".into(),
        can_write: true,
    };
    (adapter, repository)
}

#[tokio::test]
async fn approving_with_a_viewer_pending_review_submits_that_review() {
    let stub = Arc::new(GithubStub { requests: Mutex::new(Vec::new()) });
    let (adapter, repository) = adapter(Arc::clone(&stub));
    let receipt = submit_review(
        &adapter,
        true,
        &repository,
        ReviewSubmission {
            number: NUMBER,
            expected_head: HEAD.to_owned(),
            expected_base: Some(BASE.to_owned()),
            verdict: ReviewVerdict::Approved,
            body: String::new(),
            comments: Vec::new(),
        },
    )
    .await
    .unwrap();

    assert!(receipt.confirmed);
    assert_eq!(receipt.receipt_id.as_deref(), Some(PENDING_REVIEW_NODE));
    assert_eq!(stub.created_reviews(), 0);
    assert_eq!(stub.mutations().iter().filter(|query| query.contains(SUBMIT_MUTATION)).count(), 1);
}

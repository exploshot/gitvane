use std::sync::{Arc, Mutex};

use gitvane_core::provider_adapter::{Adapter, ReviewSubmission, submit_review};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::ReviewVerdict;
use providers::contract::dto::{DiffSide, DraftComment};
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

const ADD_THREAD_MUTATION: &str = "addPullRequestReviewThread";
const REVIEW_EDITS_QUERY: &str = "ReviewSummaryEdits";
const HELD_PATH: &str = "src/held.rs";
const HELD_BODY: &str = "already on the pending review";
const NEW_PATH: &str = "src/new.rs";
const NEW_BODY: &str = "not yet on the pending review";

struct GithubStub {
    requests: Mutex<Vec<(Method, String, Value)>>,
    threads: Vec<Value>,
}

fn held_thread() -> Value {
    json!({"id":"PRT_held","isResolved":false,"isCollapsed":false,"isOutdated":false,
        "subjectType":"LINE","path":HELD_PATH,"line":3,"startLine":null,"originalLine":3,
        "diffSide":"RIGHT","resolvedBy":null,"viewerCanReply":true,"viewerCanResolve":true,
        "viewerCanUnresolve":false,
        "comments":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[{
            "id":"PRRC_held","fullDatabaseId":"501","author":{"__typename":"User","login":"viewer"},
            "authorAssociation":"MEMBER","body":HELD_BODY,"createdAt":CREATED,"lastEditedAt":null,
            "diffHunk":"@@ -1 +1 @@","originalCommit":null,
            "pullRequestReview":{"id":PENDING_REVIEW_NODE,"state":"PENDING"},
            "isMinimized":false,"minimizedReason":null,"reactionGroups":[],
            "viewerCanUpdate":true,"viewerCanDelete":true,"viewerCanReact":true,
            "viewerCanMinimize":false,"viewerCanUnminimize":false,"viewerDidAuthor":true}]}})
}

fn draft(path: &str, line: u64, body: &str) -> DraftComment {
    DraftComment {
        path: path.to_owned(),
        side: DiffSide::Modified,
        start_line: None,
        line,
        body: body.to_owned(),
    }
}

async fn submit(stub: Arc<GithubStub>, comments: Vec<DraftComment>) {
    let (adapter, repository) = adapter(stub);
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
            comments,
        },
    )
    .await
    .unwrap();
    assert!(receipt.confirmed);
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

    fn added_threads(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, _, body)| {
                body["query"].as_str().is_some_and(|query| query.contains(ADD_THREAD_MUTATION))
            })
            .map(|(_, _, body)| body["variables"].clone())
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

fn graphql_reply(query: &str, threads: &[Value]) -> Value {
    if query.contains(ADD_THREAD_MUTATION) {
        return json!({"data":{"addPullRequestReviewThread":{"thread":{"id":"PRT_new"}}}});
    }
    if query.contains(SUBMIT_MUTATION) {
        return json!({"data":{"submitPullRequestReview":{
            "pullRequestReview":{"id":PENDING_REVIEW_NODE,"state":"APPROVED"}}}});
    }
    if query.contains(REVIEW_EDITS_QUERY) {
        return json!({"data":{"nodes":[
            {"__typename":"PullRequestReview","id":PENDING_REVIEW_NODE,"lastEditedAt":null}]}});
    }
    json!({"data":{"repository":{"databaseId":REPOSITORY_ID,"pullRequest":{
        "number":NUMBER,
        "reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":threads}}}}})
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
                return reply(graphql_reply(body["query"].as_str().unwrap(), &self.threads));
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
    let stub = Arc::new(GithubStub { requests: Mutex::new(Vec::new()), threads: Vec::new() });
    submit(Arc::clone(&stub), Vec::new()).await;

    assert_eq!(stub.created_reviews(), 0);
    assert_eq!(stub.mutations().iter().filter(|query| query.contains(SUBMIT_MUTATION)).count(), 1);
}

#[tokio::test]
async fn drafts_attach_to_the_pending_review_and_held_drafts_are_not_repeated() {
    let stub =
        Arc::new(GithubStub { requests: Mutex::new(Vec::new()), threads: vec![held_thread()] });
    submit(Arc::clone(&stub), vec![draft(HELD_PATH, 3, HELD_BODY), draft(NEW_PATH, 5, NEW_BODY)])
        .await;

    let added = stub.added_threads();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0]["pullRequestReviewId"], PENDING_REVIEW_NODE);
    assert_eq!(added[0]["path"], NEW_PATH);
    assert_eq!(added[0]["body"], NEW_BODY);
    assert_eq!(stub.created_reviews(), 0);
    assert_eq!(stub.mutations().iter().filter(|query| query.contains(SUBMIT_MUTATION)).count(), 1);
}

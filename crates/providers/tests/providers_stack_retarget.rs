use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::{Capability, CapabilityOutcome},
    dto::*,
    identity::*,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::PageCursor;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportFault,
    TransportResult, diagnostics::ConnectionFailure,
};
use providers::{
    github::{GithubAdapter, parse_provider_stack},
    gitlab::GitlabAdapter,
};
use reqwest::{
    Method, Request, StatusCode,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{DispatchPhase, Error};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MOVED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECRET: &str = "fixture-token-never-live";
const CREATED: &str = "2026-09-06T12:00:00Z";
const LIVE_STACK_ORDER: [u64; 3] = [15, 12, 5];
const LIVE_STACK_MEMBERS: [&[u64]; 3] = [&[13, 14], &[6, 7, 8, 9, 10, 11], &[2, 3, 4]];
const DIFFERENT_NUMBER: u64 = 8;

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }
    fn assert_exhausted(&self, expected_requests: usize) {
        let requests = self.requests.lock().unwrap();
        assert!(!requests.is_empty());
        assert_eq!(requests.len(), expected_requests);
        assert!(self.replies.lock().unwrap().is_empty());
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
fn response_with(status: StatusCode, pairs: &[(&str, &str)]) -> TransportResult {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    Ok(HttpResponse { status, headers, body: serde_json::to_vec(&json!({})).unwrap() })
}

fn instance(kind: ProviderKind) -> ProviderInstance {
    let (api, web) = match kind {
        ProviderKind::GitHub => ("https://api.github.com", "https://github.com"),
        ProviderKind::GitLab => ("https://gitlab.com/api/v4", "https://gitlab.com"),
        ProviderKind::Forgejo => ("https://codeberg.org/api/v1", "https://codeberg.org"),
    };
    ProviderInstance::new(
        kind,
        Deployment::Cloud,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    )
}
fn account_scope(kind: ProviderKind) -> AccountScope {
    AccountScope::new(instance(kind), AccountId::new("1").unwrap())
}
fn client(scope: AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(scope.instance().kind()),
        ApiToken::new(SECRET).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}
fn identity(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}
fn github_repository(instance: &ProviderInstance) -> Value {
    json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":false,"admin":false},
        "html_url":format!("{}/group/project",instance.web_origin().canonical())})
}

#[tokio::test]
async fn github_repository_locator_segments_are_encoded() {
    let scope = account_scope(ProviderKind::GitHub);
    let mut repository = github_repository(scope.instance());
    repository["full_name"] = json!("gr?oup/proj#ect");
    repository["html_url"] =
        json!(format!("{}/gr%3Foup/proj%23ect", scope.instance().web_origin().canonical()));
    let transport = ScriptedTransport::new(vec![response(repository)]);
    let adapter = GithubAdapter::new(client(scope, transport.clone())).unwrap();
    let locator = RepositoryLocator::parse("gr?oup/proj#ect").unwrap();
    let resolved = adapter.repository(&locator).await.unwrap();
    assert_eq!(resolved.full_path, "gr?oup/proj#ect");
    transport.assert_exhausted(1);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[0].url().path(), "/repos/gr%3Foup/proj%23ect");
    assert_eq!(requests[0].url().query(), None);
    assert_eq!(requests[0].url().fragment(), None);
}
fn github_pull(instance: &ProviderInstance, base_ref: &str, same_repo_head: bool) -> Value {
    let head_repo = if same_repo_head {
        json!({"id":42,"full_name":"group/project"})
    } else {
        json!({"id":99,"full_name":"fork/project"})
    };
    json!({"id":900,"number":7,"title":"Review","body":"body","state":"open","draft":true,
        "user":{"login":"author"},"head":{"repo":head_repo,"ref":"topic","sha":HEAD},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":base_ref,"sha":HEAD},
        "html_url":format!("{}/group/project/pull/7",instance.web_origin().canonical()),
        "created_at":CREATED,"updated_at":CREATED})
}
fn github_pull_number(
    instance: &ProviderInstance,
    base_ref: &str,
    same_repo_head: bool,
    number: u64,
) -> Value {
    let mut pull = github_pull(instance, base_ref, same_repo_head);
    pull["number"] = json!(number);
    pull["html_url"] =
        json!(format!("{}/group/project/pull/{number}", instance.web_origin().canonical()));
    pull
}
fn gitlab_merge(instance: &ProviderInstance, target_branch: &str) -> Value {
    gitlab_merge_with_head(instance, target_branch, HEAD)
}
fn gitlab_merge_with_head(instance: &ProviderInstance, target_branch: &str, head: &str) -> Value {
    json!({"id":900,"iid":7,"title":"Review","description":"body","state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":42,"target_project_id":42,
        "source_branch":"topic","target_branch":target_branch,"sha":head,
        "diff_refs":{"head_sha":head,"base_sha":HEAD,"start_sha":HEAD},
        "web_url":format!("{}/group/project/-/merge_requests/7",instance.web_origin().canonical()),
        "created_at":CREATED,"updated_at":CREATED})
}

fn stack_pull_ref(number: u64) -> Value {
    json!({"number":number,"state":"open","draft":false,"merged_at":Value::Null,
        "head":{"ref":"topic","sha":HEAD}})
}
fn github_stack(number: u64, base_ref: &str, pull_requests: Vec<Value>) -> Value {
    json!({"number":number,"base":{"ref":base_ref},"open":true,"pull_requests":pull_requests})
}

#[tokio::test]
async fn github_retarget_base_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", false);
    let after = github_pull(scope.instance(), "develop", false);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(after.clone()),
        response(github_repository(scope.instance())),
        response(after),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    let WriteOutcome::Confirmed(change_request) = outcome else {
        panic!("expected a confirmed retarget, got {outcome:?}");
    };
    assert_eq!(change_request.target.ref_name, "develop");
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    let patch = &requests[2];
    assert_eq!(patch.method(), Method::PATCH);
    assert!(patch.url().path().ends_with("/repositories/42/pulls/7"));
    let payload: Value = serde_json::from_slice(patch.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["base"], "develop");
}

#[tokio::test]
async fn github_retarget_base_readback_mismatch_is_uncertain() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", false);
    let unchanged = github_pull(scope.instance(), "main", false);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(unchanged.clone()),
        response(github_repository(scope.instance())),
        response(unchanged),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
    transport.assert_exhausted(5);
}

#[tokio::test]
async fn github_retarget_base_conflict_is_a_definite_error_without_a_retry_loop() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", false);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response_with(StatusCode::CONFLICT, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.is_err());
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn gitlab_retarget_target_branch_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge(scope.instance(), "main");
    let after = gitlab_merge(scope.instance(), "develop");
    let transport =
        ScriptedTransport::new(vec![response(before), response(after.clone()), response(after)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.retarget_target_branch(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    let WriteOutcome::Confirmed(change_request) = outcome else {
        panic!("expected a confirmed retarget, got {outcome:?}");
    };
    assert_eq!(change_request.target.ref_name, "develop");
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    let put = &requests[1];
    assert_eq!(put.method(), Method::PUT);
    assert!(put.url().path().ends_with("/projects/42/merge_requests/7"));
    let payload: Value = serde_json::from_slice(put.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["target_branch"], "develop");
}

#[tokio::test]
async fn gitlab_retarget_target_branch_head_moved_during_write_is_uncertain() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge(scope.instance(), "main");
    let raced = gitlab_merge_with_head(scope.instance(), "develop", MOVED_HEAD);
    let transport =
        ScriptedTransport::new(vec![response(before), response(raced.clone()), response(raced)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.retarget_target_branch(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn github_list_stacks_reports_capability_absent_on_404() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response_with(StatusCode::NOT_FOUND, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.list_stacks(&identity(&scope), PageCursor::First).await.unwrap();
    assert!(matches!(
        outcome,
        CapabilityOutcome::Unavailable { capability: Capability::NativeStacks, .. }
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_create_stack_rejects_cross_fork_pull_request() {
    let scope = account_scope(ProviderKind::GitHub);
    let forked_pull = github_pull(scope.instance(), "main", false);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(forked_pull),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter.create_stack(&identity(&scope), &[7]).await.unwrap_err();
    match error {
        Error::Dispatch { phase: DispatchPhase::PreSend, source } => {
            assert!(matches!(*source, Error::Provider { detail, .. } if detail.contains("fork")));
        }
        other => panic!("expected a typed provider error, got {other:?}"),
    }
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_create_stack_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "main", true)),
        response(github_pull_number(scope.instance(), "main", true, DIFFERENT_NUMBER)),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.create_stack(&identity(&scope), &[7, 8]).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_create_stack_readback_transport_failure_is_uncertain_without_retry() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "main", true)),
        response(github_stack(1, "main", vec![stack_pull_ref(7)])),
        response(github_repository(scope.instance())),
        Err(TransportFault::with_error(
            ConnectionFailure::Protocol,
            Error::Provider {
                provider: "GitHub".to_owned(),
                detail: format!("{SECRET}: <html>Not Found</html>"),
            },
        )),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.create_stack(&identity(&scope), &[7]).await.unwrap();
    assert!(matches!(
        outcome,
        WriteOutcome::Uncertain { detail } if detail.contains("provider transport failed")
            && !detail.contains(SECRET)
            && !detail.contains("<html>")
    ));
    transport.assert_exhausted(5);
}

#[tokio::test]
async fn github_add_to_stack_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull_number(scope.instance(), "main", true, DIFFERENT_NUMBER)),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.add_to_stack(&identity(&scope), 1, 8).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[2].url().path(), "/repos/group/project/stacks/1/add");
    assert_eq!(requests[4].url().path(), "/repos/group/project/stacks/1");
}

#[tokio::test]
async fn github_unstack_confirms_after_readback_without_the_member() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7)])),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.unstack(&identity(&scope), 1, 7).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/repos/group/project/stacks/1/unstack");
    assert_eq!(requests[3].url().path(), "/repos/group/project/stacks/1");
}

async fn github_unstack_after_missing_stack_readback(body: &[u8]) -> WriteOutcome<ProviderStack> {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7)])),
        response(github_repository(scope.instance())),
        Ok(HttpResponse {
            status: StatusCode::NOT_FOUND,
            headers: HeaderMap::new(),
            body: body.to_vec(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.unstack(&identity(&scope), 1, 7).await.unwrap();
    transport.assert_exhausted(4);
    outcome
}

#[tokio::test]
async fn github_unstack_confirms_after_documented_json_404_readback() {
    let outcome = github_unstack_after_missing_stack_readback(
        include_str!("fixtures/github/stacks/missing.json").as_bytes(),
    )
    .await;
    let WriteOutcome::Confirmed(stack) = outcome else {
        panic!("expected a confirmed unstack, got {outcome:?}");
    };
    assert_eq!(stack.number, 1);
    assert!(stack.pull_requests.is_empty());
}

#[tokio::test]
async fn github_unstack_is_uncertain_after_non_json_404_readback() {
    let outcome = github_unstack_after_missing_stack_readback(b"<html>Not Found</html>").await;
    assert!(matches!(
        outcome,
        WriteOutcome::Uncertain { detail } if detail.contains("HTTP 404")
            && !detail.contains("<html>")
    ));
}

#[test]
fn github_live_stack_list_and_details_match_the_decoder() {
    let list: Value =
        serde_json::from_str(include_str!("fixtures/github/stacks/list.json")).unwrap();
    let listed = list.as_array().unwrap();
    assert_eq!(listed.len(), LIVE_STACK_ORDER.len());
    let parsed = listed.iter().map(parse_provider_stack).collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(parsed.len(), listed.len());
    assert_eq!(parsed.iter().map(|stack| stack.number).collect::<Vec<_>>(), LIVE_STACK_ORDER);
    for (stack, members) in parsed.iter().zip(LIVE_STACK_MEMBERS) {
        assert_eq!(stack.base_ref, "main");
        assert_eq!(stack.pull_requests.len(), members.len());
        assert_eq!(
            stack.pull_requests.iter().map(|request| request.number).collect::<Vec<_>>(),
            members.to_vec()
        );
    }
    assert_eq!(parsed.iter().map(|stack| stack.open).collect::<Vec<_>>(), [true, false, false]);

    let details = [
        (include_str!("fixtures/github/stacks/stack-15.json"), 15, 2),
        (include_str!("fixtures/github/stacks/stack-12.json"), 12, 6),
        (include_str!("fixtures/github/stacks/stack-5.json"), 5, 3),
    ];
    assert_eq!(details.len(), listed.len());
    for ((body, number, pull_request_count), members) in details.into_iter().zip(LIVE_STACK_MEMBERS)
    {
        let value: Value = serde_json::from_str(body).unwrap();
        let embedded = value["pull_requests"].as_array().unwrap();
        assert_eq!(embedded.len(), pull_request_count);
        let stack = parse_provider_stack(&value).unwrap();
        assert_eq!(stack.number, number);
        assert_eq!(stack.pull_requests.len(), embedded.len());
        assert_eq!(stack.base_ref, "main");
        assert_eq!(
            stack.pull_requests.iter().map(|request| request.number).collect::<Vec<_>>(),
            members.to_vec()
        );
    }
    assert_eq!(parsed[0].pull_requests[0].state, StackPullRequestState::Open);
    assert_eq!(parsed[1].pull_requests[0].state, StackPullRequestState::Merged);
    assert_eq!(parsed[1].pull_requests[1].state, StackPullRequestState::Closed);
}

#[tokio::test]
async fn github_stack_pagination_refuses_foreign_host() {
    let scope = account_scope(ProviderKind::GitHub);
    let mut first_page = response(json!([github_stack(1, "main", vec![])])).unwrap();
    first_page.headers.insert(
        "link",
        HeaderValue::from_static(
            "<https://attacker.example/repositories/42/stacks?per_page=1&page=2>; rel=\"next\"",
        ),
    );
    let transport = ScriptedTransport::new(vec![Ok(first_page)]);
    let client = client(scope, transport.clone());
    let error = client
        .stacks_page(
            &["repos", "group", "project", "stacks"],
            &[("per_page", "1".to_string())],
            PageCursor::First,
            Capability::NativeStacks,
            &RemoteRepositoryId::from_number(42),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, Error::Validation { reason } if reason == "next page link left the configured provider origin")
    );
    transport.assert_exhausted(1);
}

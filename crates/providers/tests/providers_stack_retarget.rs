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
const LIVE_REPOSITORY_ID: u64 = 1_356_496_887;
const LIVE_STACK_ORDER: [u64; 3] = [15, 12, 5];
const LIVE_STACK_MEMBERS: [&[u64]; 3] = [&[13, 14], &[6, 7, 8, 9, 10, 11], &[2, 3, 4]];
const REQUESTED_NUMBER: u64 = 7;
const DIFFERENT_NUMBER: u64 = 8;
const VALIDATION_FAILED: &str = "Validation Failed";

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

fn transport_failure() -> TransportResult {
    Err(TransportFault::new(ConnectionFailure::Timeout))
}

fn instance(kind: ProviderKind) -> ProviderInstance {
    let (api, web) = match kind {
        ProviderKind::GitHub => ("https://api.github.com", "https://github.com"),
        ProviderKind::GitLab => ("https://gitlab.com/api/v4", "https://gitlab.com"),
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

#[tokio::test]
async fn gitlab_issue_rejects_a_different_issue_number() {
    let scope = account_scope(ProviderKind::GitLab);
    let issue = json!({
        "iid": DIFFERENT_NUMBER,
        "state": "opened",
        "title": "Other issue",
        "author": {"username": "author"},
        "web_url": "https://gitlab.com/group/project/-/issues/8"
    });
    let transport = ScriptedTransport::new(vec![response(issue)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    assert!(matches!(
        adapter.issue(&identity(&scope), REQUESTED_NUMBER).await,
        Err(Error::Validation { .. })
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn change_request_fetches_and_readbacks_reject_a_different_number() {
    let github_scope = account_scope(ProviderKind::GitHub);
    let mut github_other = github_pull(github_scope.instance(), "develop", false);
    github_other["number"] = json!(DIFFERENT_NUMBER);
    github_other["html_url"] = json!("https://github.com/group/project/pull/8");
    let github_direct_transport = ScriptedTransport::new(vec![
        response(github_repository(github_scope.instance())),
        response(github_other.clone()),
    ]);
    let github_direct =
        GithubAdapter::new(client(github_scope.clone(), github_direct_transport.clone())).unwrap();
    assert!(matches!(
        github_direct.change_request(&identity(&github_scope), REQUESTED_NUMBER).await,
        Err(Error::Validation { .. })
    ));
    github_direct_transport.assert_exhausted(2);

    let github_readback_transport = ScriptedTransport::new(vec![
        response(github_repository(github_scope.instance())),
        response(github_pull(github_scope.instance(), "main", false)),
        response(github_repository(github_scope.instance())),
        response(github_pull(github_scope.instance(), "develop", false)),
        response(github_repository(github_scope.instance())),
        response(github_other),
    ]);
    let github_readback =
        GithubAdapter::new(client(github_scope.clone(), github_readback_transport.clone()))
            .unwrap();
    let github_outcome = github_readback
        .retarget_base(&identity(&github_scope), REQUESTED_NUMBER, HEAD, "develop")
        .await
        .unwrap();
    assert!(matches!(github_outcome, WriteOutcome::Uncertain { .. }));
    github_readback_transport.assert_exhausted(6);

    let gitlab_scope = account_scope(ProviderKind::GitLab);
    let mut gitlab_other = gitlab_merge(gitlab_scope.instance(), "develop");
    gitlab_other["iid"] = json!(DIFFERENT_NUMBER);
    gitlab_other["web_url"] = json!("https://gitlab.com/group/project/-/merge_requests/8");
    let gitlab_direct_transport = ScriptedTransport::new(vec![response(gitlab_other.clone())]);
    let gitlab_direct =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_direct_transport.clone())).unwrap();
    assert!(matches!(
        gitlab_direct.change_request(&identity(&gitlab_scope), REQUESTED_NUMBER).await,
        Err(Error::Validation { .. })
    ));
    gitlab_direct_transport.assert_exhausted(1);

    let gitlab_diff_transport = ScriptedTransport::new(vec![response(gitlab_other.clone())]);
    let gitlab_diff =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_diff_transport.clone())).unwrap();
    assert!(matches!(
        gitlab_diff
            .review_diff_version(&identity(&gitlab_scope), REQUESTED_NUMBER, HEAD, HEAD)
            .await,
        Err(Error::Validation { .. })
    ));
    gitlab_diff_transport.assert_exhausted(1);

    let gitlab_readback_transport = ScriptedTransport::new(vec![
        response(gitlab_merge(gitlab_scope.instance(), "main")),
        response(gitlab_merge(gitlab_scope.instance(), "develop")),
        response(gitlab_other),
    ]);
    let gitlab_readback =
        GitlabAdapter::new(client(gitlab_scope.clone(), gitlab_readback_transport.clone()))
            .unwrap();
    let gitlab_outcome = gitlab_readback
        .retarget_target_branch(&identity(&gitlab_scope), REQUESTED_NUMBER, HEAD, "develop")
        .await
        .unwrap();
    assert!(matches!(gitlab_outcome, WriteOutcome::Uncertain { .. }));
    gitlab_readback_transport.assert_exhausted(3);
}

fn github_pull_with_head(instance: &ProviderInstance, base_ref: &str, head_sha: &str) -> Value {
    json!({"id":900,"number":7,"title":"Review","body":"body","state":"open","draft":true,
        "user":{"login":"author"},
        "head":{"repo":{"id":42,"full_name":"group/project"},"ref":"topic","sha":head_sha},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":base_ref,"sha":HEAD},
        "html_url":format!("{}/group/project/pull/7",instance.web_origin().canonical()),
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
        response(github_repository(scope.instance())),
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
    transport.assert_exhausted(6);
    let requests = transport.requests.lock().unwrap();
    let patch = &requests[3];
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
        response(github_repository(scope.instance())),
        response(unchanged.clone()),
        response(github_repository(scope.instance())),
        response(unchanged),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_retarget_base_head_moved_during_write_is_uncertain() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", false);
    let raced = github_pull_with_head(scope.instance(), "develop", MOVED_HEAD);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(github_repository(scope.instance())),
        response(raced.clone()),
        response(github_repository(scope.instance())),
        response(raced),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_retarget_base_readback_transport_failure_is_uncertain_without_retry() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", false);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "develop", false)),
        response(github_repository(scope.instance())),
        transport_failure(),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_retarget_base_conflict_is_a_definite_error_without_a_retry_loop() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", false);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(github_repository(scope.instance())),
        response_with(StatusCode::CONFLICT, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(adapter.retarget_base(&identity(&scope), 7, HEAD, "develop").await.is_err());
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn github_retarget_validation_failure_is_a_typed_provider_refusal() {
    let scope = account_scope(ProviderKind::GitHub);
    let body = json!({
        "message": VALIDATION_FAILED,
        "errors": [{"resource": "PullRequest", "code": "custom", "message": "No commits between main and topic"}]
    });
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "topic", true)),
        response(github_repository(scope.instance())),
        Ok(HttpResponse {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&body).unwrap(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error =
        adapter.retarget_base(&identity(&scope), REQUESTED_NUMBER, HEAD, "main").await.unwrap_err();
    assert_eq!(error.code(), "provider_refused");
    assert!(matches!(
        error,
        Error::Dispatch { phase: DispatchPhase::PostSend, source }
            if matches!(source.as_ref(), Error::ProviderRefused { provider, status_code, detail }
                if provider == "github"
                    && *status_code == StatusCode::UNPROCESSABLE_ENTITY.as_u16()
                    && detail == VALIDATION_FAILED)
    ));
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn github_retarget_forbidden_is_a_typed_permission_denial() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull(scope.instance(), "main", true);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(github_repository(scope.instance())),
        response_with(StatusCode::FORBIDDEN, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter
        .retarget_base(&identity(&scope), REQUESTED_NUMBER, HEAD, "develop")
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        Error::Dispatch { phase: DispatchPhase::PostSend, source }
            if matches!(source.as_ref(), Error::ProviderPermissionDenied { provider } if provider == "github")
    ));
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn gitlab_retarget_conflict_is_a_typed_provider_refusal() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge(scope.instance(), "main");
    let transport =
        ScriptedTransport::new(vec![response(before), response_with(StatusCode::CONFLICT, &[])]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error =
        adapter.retarget_target_branch(&identity(&scope), 7, HEAD, "develop").await.unwrap_err();
    assert!(matches!(
        error,
        Error::Dispatch { phase: DispatchPhase::PostSend, source }
            if matches!(source.as_ref(), Error::ProviderRefused { provider, status_code, .. }
                if provider == "gitlab" && *status_code == StatusCode::CONFLICT.as_u16())
    ));
    transport.assert_exhausted(2);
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
async fn gitlab_retarget_accepts_a_case_distinct_lock_suffix() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge(scope.instance(), "main");
    let after = gitlab_merge(scope.instance(), "feature.LOCK");
    let transport =
        ScriptedTransport::new(vec![response(before), response(after.clone()), response(after)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    let outcome =
        adapter.retarget_target_branch(&identity(&scope), 7, HEAD, "feature.LOCK").await.unwrap();
    let WriteOutcome::Confirmed(change_request) = outcome else {
        panic!("expected confirmed retarget, got {outcome:?}");
    };
    assert_eq!(change_request.target.ref_name, "feature.LOCK");
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn gitlab_retarget_target_branch_readback_mismatch_is_uncertain_without_retry() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge(scope.instance(), "main");
    let unchanged = gitlab_merge(scope.instance(), "main");
    let transport = ScriptedTransport::new(vec![
        response(before),
        response(unchanged.clone()),
        response(unchanged),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome =
        adapter.retarget_target_branch(&identity(&scope), 7, HEAD, "develop").await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Uncertain { .. }));
    transport.assert_exhausted(3);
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
async fn gitlab_retarget_target_branch_readback_transport_failure_is_uncertain_without_retry() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge(scope.instance(), "main");
    let transport = ScriptedTransport::new(vec![
        response(before),
        response(gitlab_merge(scope.instance(), "develop")),
        transport_failure(),
    ]);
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
async fn github_get_stack_reports_capability_absent_on_422() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response_with(StatusCode::UNPROCESSABLE_ENTITY, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.get_stack(&identity(&scope), 3).await.unwrap();
    assert!(matches!(
        outcome,
        CapabilityOutcome::Unavailable { capability: Capability::NativeStacks, .. }
    ));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/repos/group/project/stacks/3");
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
async fn github_create_stack_succeeds_for_same_repository_pull_requests() {
    let scope = account_scope(ProviderKind::GitHub);
    let same_repo_pull = github_pull(scope.instance(), "main", true);
    let stack = github_stack(1, "main", vec![stack_pull_ref(7)]);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(same_repo_pull),
        response(github_repository(scope.instance())),
        response(stack),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.create_stack(&identity(&scope), &[7]).await.unwrap();
    let WriteOutcome::Confirmed(stack) = outcome else {
        panic!("expected a confirmed stack, got {outcome:?}");
    };
    assert_eq!(stack.pull_requests.len(), 1);
    assert_eq!(stack.pull_requests[0].number, 7);
    assert_eq!(stack.pull_requests[0].state, StackPullRequestState::Open);
    transport.assert_exhausted(6);
    let requests = transport.requests.lock().unwrap();
    let post = &requests[3];
    assert_eq!(post.method(), Method::POST);
    assert!(post.url().path().ends_with("/repos/group/project/stacks"));
    assert_eq!(requests[5].url().path(), "/repos/group/project/stacks/1");
    let payload: Value = serde_json::from_slice(post.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["pull_requests"], json!([7]));
}

#[tokio::test]
async fn github_create_stack_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "main", true)),
        response(github_repository(scope.instance())),
        response(github_pull_number(scope.instance(), "main", true, DIFFERENT_NUMBER)),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.create_stack(&identity(&scope), &[7, 8]).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(8);
}

#[tokio::test]
async fn github_create_stack_readback_membership_mismatch_is_post_send_without_retry() {
    let scope = account_scope(ProviderKind::GitHub);
    let stack = github_stack(1, "main", vec![stack_pull_ref(7)]);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "main", true)),
        response(github_repository(scope.instance())),
        response(stack.clone()),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(8)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter.create_stack(&identity(&scope), &[7]).await.unwrap_err();
    assert!(matches!(error, Error::Dispatch { phase: DispatchPhase::PostSend, .. }));
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_create_stack_readback_transport_failure_is_uncertain_without_retry() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "main", true)),
        response(github_repository(scope.instance())),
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
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_create_stack_readback_repository_error_has_sanitized_detail() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance(), "main", true)),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7)])),
        response_with(StatusCode::NOT_FOUND, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.create_stack(&identity(&scope), &[7]).await.unwrap();
    assert!(matches!(
        outcome,
        WriteOutcome::Uncertain { detail } if detail.contains("HTTP 404")
            && !detail.contains(SECRET)
    ));
    transport.assert_exhausted(5);
}

#[tokio::test]
async fn github_add_to_stack_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull_number(scope.instance(), "main", true, DIFFERENT_NUMBER)),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.add_to_stack(&identity(&scope), 1, 8).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(6);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[3].url().path(), "/repos/group/project/stacks/1/add");
    assert_eq!(requests[5].url().path(), "/repos/group/project/stacks/1");
}

#[tokio::test]
async fn github_add_to_stack_readback_missing_member_is_post_send_without_retry() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull_number(scope.instance(), "main", true, DIFFERENT_NUMBER)),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(8), stack_pull_ref(7)])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter.add_to_stack(&identity(&scope), 1, 8).await.unwrap_err();
    assert!(matches!(error, Error::Dispatch { phase: DispatchPhase::PostSend, .. }));
    transport.assert_exhausted(6);
}

#[tokio::test]
async fn github_add_to_stack_readback_repository_error_has_sanitized_detail() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull_number(scope.instance(), "main", true, DIFFERENT_NUMBER)),
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7), stack_pull_ref(8)])),
        response_with(StatusCode::NOT_FOUND, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.add_to_stack(&identity(&scope), 1, 8).await.unwrap();
    assert!(matches!(
        outcome,
        WriteOutcome::Uncertain { detail } if detail.contains("HTTP 404")
            && !detail.contains(SECRET)
    ));
    transport.assert_exhausted(5);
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

#[tokio::test]
async fn github_unstack_repository_missing_after_post_is_uncertain() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_stack(1, "main", vec![stack_pull_ref(7)])),
        Ok(HttpResponse {
            status: StatusCode::NOT_FOUND,
            headers: HeaderMap::new(),
            body: include_str!("fixtures/github/stacks/missing.json").as_bytes().to_vec(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.unstack(&identity(&scope), 1, 7).await.unwrap();
    assert!(matches!(
        outcome,
        WriteOutcome::Uncertain { detail } if detail.contains("HTTP 404")
            && !detail.contains(SECRET)
    ));
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[2].method(), Method::GET);
    assert!(requests[2].url().path().ends_with("/repos/group/project"));
}

#[tokio::test]
async fn github_unstack_readback_still_listing_the_member_is_post_send_without_retry() {
    let scope = account_scope(ProviderKind::GitHub);
    let stack = github_stack(1, "main", vec![stack_pull_ref(7)]);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(stack.clone()),
        response(github_repository(scope.instance())),
        response(stack),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter.unstack(&identity(&scope), 1, 7).await.unwrap_err();
    assert!(matches!(error, Error::Dispatch { phase: DispatchPhase::PostSend, .. }));
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn github_list_all_stacks_stops_at_the_page_cap_with_a_typed_error() {
    let scope = account_scope(ProviderKind::GitHub);
    let mut replies = Vec::new();
    for page_number in 1..=providers::github::MAX_OBSERVED_NATIVE_STACK_PAGES {
        let mut page = response(json!([github_stack(page_number as u64, "main", vec![])])).unwrap();
        page.headers.insert(
            "link",
            HeaderValue::from_str(&format!(
                "<{}/repositories/42/stacks?per_page=100&page={}>; rel=\"next\"",
                scope.instance().origin().canonical(),
                page_number + 1
            ))
            .unwrap(),
        );
        replies.push(response(github_repository(scope.instance())));
        replies.push(Ok(page));
    }
    let transport = ScriptedTransport::new(replies);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter.list_all_stacks(&identity(&scope)).await.unwrap_err();
    assert!(matches!(
        error,
        Error::Provider { detail, .. }
            if detail == "the provider native stack list exceeded the observation page limit"
    ));
    transport.assert_exhausted(providers::github::MAX_OBSERVED_NATIVE_STACK_PAGES * 2);
}

#[tokio::test]
async fn github_list_all_stacks_reports_capability_absent_on_404() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response_with(StatusCode::NOT_FOUND, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.list_all_stacks(&identity(&scope)).await.unwrap();
    assert!(matches!(
        outcome,
        CapabilityOutcome::Unavailable { capability: Capability::NativeStacks, .. }
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_list_stacks_paginates_across_pages() {
    let scope = account_scope(ProviderKind::GitHub);
    let mut first_page =
        response(json!([github_stack(1, "main", vec![stack_pull_ref(7)])])).unwrap();
    first_page.headers.insert(
        "link",
        HeaderValue::from_str(&format!(
            "<{}/repos/group/project/stacks?per_page=100&page=2>; rel=\"next\"",
            scope.instance().origin().canonical(),
        ))
        .unwrap(),
    );
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        Ok(first_page),
        response(github_repository(scope.instance())),
        response(json!([github_stack(2, "main", vec![stack_pull_ref(8)])])),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let first = adapter
        .list_stacks(&identity(&scope), PageCursor::First)
        .await
        .unwrap()
        .into_available()
        .unwrap();
    assert_eq!(first.items.len(), 1);
    let second = adapter
        .list_stacks(&identity(&scope), first.cursor().unwrap())
        .await
        .unwrap()
        .into_available()
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(second.next.is_none());
    let numbers: Vec<u64> =
        first.items.iter().chain(&second.items).map(|stack| stack.number).collect();
    assert_eq!(numbers, [1, 2]);
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().path(), "/repos/group/project/stacks");
    assert_eq!(requests[1].url().query(), Some("per_page=100"));
    assert_eq!(requests[3].url().path(), "/repos/group/project/stacks");
    assert_eq!(requests[3].url().query(), Some("per_page=100&page=2"));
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

#[test]
fn github_live_pull_requests_include_stack_size_base_and_position() {
    let captures = [
        (
            include_str!("fixtures/github/stacks/pull-9.json"),
            9,
            877_049,
            12,
            6,
            4,
            "ab32b74b5cc858e4ed6d7a2d2e2cb567b9f305d4",
        ),
        (
            include_str!("fixtures/github/stacks/pull-10.json"),
            10,
            877_049,
            12,
            6,
            5,
            "ab32b74b5cc858e4ed6d7a2d2e2cb567b9f305d4",
        ),
        (
            include_str!("fixtures/github/stacks/pull-11.json"),
            11,
            877_049,
            12,
            6,
            6,
            "ab32b74b5cc858e4ed6d7a2d2e2cb567b9f305d4",
        ),
        (
            include_str!("fixtures/github/stacks/pull-13.json"),
            13,
            1_090_386,
            15,
            2,
            1,
            "eb8ca29aaefdbd0c574d3273182be85af205ca37",
        ),
        (
            include_str!("fixtures/github/stacks/pull-14.json"),
            14,
            1_090_386,
            15,
            2,
            2,
            "eb8ca29aaefdbd0c574d3273182be85af205ca37",
        ),
    ];
    let provider = instance(ProviderKind::GitHub);
    let repository_id = RemoteRepositoryId::from_number(LIVE_REPOSITORY_ID);
    for (body, number, id, stack_number, size, position, base_oid) in captures {
        let value: Value = serde_json::from_str(body).unwrap();
        let request =
            providers::github::parse_change_request(&value, &provider, &repository_id).unwrap();
        assert_eq!(request.number, number);
        let stack = request.native_stack.unwrap();
        assert_eq!(stack.id, id);
        assert_eq!(stack.number, stack_number);
        assert_eq!(stack.base_ref.as_deref(), Some("main"));
        assert_eq!(stack.base_oid.as_deref(), Some(base_oid));
        assert_eq!(stack.size, Some(size));
        assert_eq!(stack.position, Some(position));
    }
}

#[test]
fn github_rejects_out_of_range_native_stack_position() {
    let provider = instance(ProviderKind::GitHub);
    let repository_id = RemoteRepositoryId::from_number(LIVE_REPOSITORY_ID);
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/github/stacks/pull-13.json")).unwrap();
    value["stack"]["position"] = json!(3);
    let error =
        providers::github::parse_change_request(&value, &provider, &repository_id).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
}

#[test]
fn github_accepts_partial_native_stack_membership() {
    let provider = instance(ProviderKind::GitHub);
    let repository_id = RemoteRepositoryId::from_number(LIVE_REPOSITORY_ID);
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/github/stacks/pull-13.json")).unwrap();
    value["stack"] = json!({"id":1090386,"number":15});
    let request =
        providers::github::parse_change_request(&value, &provider, &repository_id).unwrap();
    let stack = request.native_stack.unwrap();
    assert_eq!(stack.id, 1_090_386);
    assert_eq!(stack.number, 15);
    assert_eq!(stack.base_ref, None);
    assert_eq!(stack.base_oid, None);
    assert_eq!(stack.size, None);
    assert_eq!(stack.position, None);
}

#[tokio::test]
async fn github_missing_stack_uses_live_documented_404_as_not_found() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        Ok(HttpResponse {
            status: StatusCode::NOT_FOUND,
            headers: HeaderMap::new(),
            body: include_str!("fixtures/github/stacks/missing.json").as_bytes().to_vec(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter.get_stack(&identity(&scope), 999999).await.unwrap_err();
    assert!(matches!(
        error,
        Error::ProviderResponse { status_code: 404, detail, .. }
            if detail == "the requested native stack does not exist"
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_get_stack_retains_capability_absence_for_an_undocumented_404() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response_with(StatusCode::NOT_FOUND, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.get_stack(&identity(&scope), 3).await.unwrap();
    assert!(matches!(
        outcome,
        CapabilityOutcome::Unavailable { capability: Capability::NativeStacks, .. }
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_get_stack_retains_capability_absence_for_a_non_json_404() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        Ok(HttpResponse {
            status: StatusCode::NOT_FOUND,
            headers: HeaderMap::new(),
            body: b"<html>Not Found</html>".to_vec(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.get_stack(&identity(&scope), 3).await.unwrap();
    assert!(matches!(
        outcome,
        CapabilityOutcome::Unavailable { capability: Capability::NativeStacks, .. }
    ));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_stack_pagination_follows_live_numeric_repository_links() {
    let scope = account_scope(ProviderKind::GitHub);
    let list: Value =
        serde_json::from_str(include_str!("fixtures/github/stacks/list.json")).unwrap();
    let listed = list.as_array().unwrap();
    assert_eq!(listed.len(), LIVE_STACK_ORDER.len());
    let captures = [
        (
            include_str!("fixtures/github/stacks/page-1.json"),
            include_str!("fixtures/github/stacks/page-1.link"),
        ),
        (
            include_str!("fixtures/github/stacks/page-2.json"),
            include_str!("fixtures/github/stacks/page-2.link"),
        ),
    ];
    let mut replies = Vec::new();
    for (body, link) in captures {
        let parsed: Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 1);
        let mut page = response(parsed).unwrap();
        page.headers.insert("link", HeaderValue::from_str(link.trim_end()).unwrap());
        replies.push(Ok(page));
    }
    replies.push(response(json!([listed[2]])));
    let transport = ScriptedTransport::new(replies);
    let client = client(scope, transport.clone());
    let segments = ["repos", "exploshot", "next-git-gui", "stacks"];
    let query = [("per_page", "1".to_string())];
    let repository_id = RemoteRepositoryId::from_number(LIVE_REPOSITORY_ID);
    let mut cursor = PageCursor::First;
    let mut numbers = Vec::new();
    loop {
        let page = client
            .stacks_page(&segments, &query, cursor, Capability::NativeStacks, &repository_id)
            .await
            .unwrap()
            .into_available()
            .unwrap();
        assert_eq!(page.items.len(), 1);
        numbers.push(page.items[0]["number"].as_u64().unwrap());
        match page.cursor() {
            Some(next) => cursor = next,
            None => break,
        }
    }
    assert_eq!(numbers, LIVE_STACK_ORDER);
    transport.assert_exhausted(LIVE_STACK_ORDER.len());
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[0].url().path(), "/repos/exploshot/next-git-gui/stacks");
    for (request, page) in requests.iter().skip(1).zip([2, 3]) {
        assert_eq!(request.url().path(), format!("/repositories/{LIVE_REPOSITORY_ID}/stacks"));
        assert_eq!(request.url().query(), Some(format!("per_page=1&page={page}").as_str()));
    }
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

#[tokio::test]
async fn github_stack_pagination_refuses_a_different_repository_id() {
    let scope = account_scope(ProviderKind::GitHub);
    let mut first_page = response(json!([github_stack(1, "main", vec![])])).unwrap();
    first_page.headers.insert(
        "link",
        HeaderValue::from_static(
            "<https://api.github.com/repositories/43/stacks?per_page=1&page=2>; rel=\"next\"",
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
        matches!(error, Error::Validation { reason } if reason == "pagination cursor changed the provider endpoint")
    );
    transport.assert_exhausted(1);
}

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    dto::*,
    identity::*,
};
use providers::stack_markers::{
    MAX_STACK_NAV_BODY_BYTES, STACK_NAV_BEGIN_MARKER, STACK_NAV_END_MARKER,
    remove_stack_navigation_block, render_stack_navigation_block, upsert_stack_navigation_block,
};
use providers::transport::origin::InstanceOrigin;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use providers::{github::GithubAdapter, gitlab::GitlabAdapter};
use reqwest::{Method, Request, StatusCode};
use serde_json::{Value, json};
use shared_errors::{Error, StackRejection};
use shared_types::{StackId, StackNavigationJoin, StackNavigationLink, StackNavigationView};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET: &str = "fixture-token-never-live";
const CREATED: &str = "2026-09-06T12:00:00Z";
const GITHUB_DESCRIPTION_CONFIRMATION_REQUEST_COUNT: usize = 6;
const GITHUB_DESCRIPTION_STALE_REQUEST_COUNT: usize = 2;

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
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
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
fn github_pull_with_body(instance: &ProviderInstance, body: &str) -> Value {
    json!({"id":900,"number":7,"title":"Review","body":body,"state":"open","draft":true,
        "user":{"login":"author"},
        "head":{"repo":{"id":42,"full_name":"group/project"},"ref":"topic","sha":HEAD},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":"main","sha":HEAD},
        "html_url":format!("{}/group/project/pull/7",instance.web_origin().canonical()),
        "created_at":CREATED,"updated_at":CREATED})
}
fn gitlab_merge_with_description(instance: &ProviderInstance, description: &str) -> Value {
    json!({"id":900,"iid":7,"title":"Review","description":description,"state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":42,"target_project_id":42,
        "source_branch":"topic","target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":HEAD,"start_sha":HEAD},
        "web_url":format!("{}/group/project/-/merge_requests/7",instance.web_origin().canonical()),
        "created_at":CREATED,"updated_at":CREATED})
}

fn view(branch_name: &str, join: Option<StackNavigationJoin>) -> StackNavigationView {
    StackNavigationView {
        stack_id: StackId::new("stack-1".to_string()),
        branch_name: branch_name.to_string(),
        position: shared_types::StackNavigationPosition { index: 2, count: 3 },
        parents: vec![StackNavigationLink {
            branch_name: "feature/base".to_string(),
            change_request_number: Some(10),
        }],
        children: vec![StackNavigationLink {
            branch_name: "feature/top".to_string(),
            change_request_number: Some(12),
        }],
        join,
    }
}

#[test]
fn insert_appends_block_and_preserves_prefix() {
    let body = "Human notes here.";
    let updated = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    assert!(updated.starts_with("Human notes here."));
    assert!(updated.contains(STACK_NAV_BEGIN_MARKER));
    assert!(updated.contains(STACK_NAV_END_MARKER));
    assert!(updated.contains("Position: 2 of 3"));
    assert!(updated.contains("Parent: `feature/base` (#10)"));
    assert!(updated.contains("Children: `feature/top` (#12)"));
    assert!(!updated.contains("Join:"));
}

#[test]
fn insert_into_empty_body_has_no_leading_blank_lines() {
    let updated = upsert_stack_navigation_block("", &view("feature/mid", None)).unwrap();
    assert!(updated.starts_with(STACK_NAV_BEGIN_MARKER));
}

#[test]
fn replace_is_idempotent_and_preserves_surrounding_text() {
    let body = "Before text.\n\nAfter text.";
    let once = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    assert!(once.starts_with("Before text."));
    assert!(once.contains("After text."));
    assert!(once.ends_with(STACK_NAV_END_MARKER));
    let twice = upsert_stack_navigation_block(&once, &view("feature/mid", None)).unwrap();
    assert_eq!(once, twice);
}

#[test]
fn replace_updates_only_the_content_between_markers() {
    let body = "Prefix kept.";
    let inserted = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    let join = StackNavigationJoin {
        secondary_parents: vec![StackNavigationLink {
            branch_name: "feature/other".to_string(),
            change_request_number: Some(9),
        }],
        gate_open: false,
    };
    let replaced =
        upsert_stack_navigation_block(&inserted, &view("feature/mid", Some(join))).unwrap();
    assert!(replaced.starts_with("Prefix kept."));
    assert!(replaced.contains("Join: merge after `feature/other` (#9) (gate closed)"));
}

#[test]
fn join_gate_text_updates_when_gate_opens() {
    let closed = render_stack_navigation_block(&view(
        "feature/mid",
        Some(StackNavigationJoin {
            secondary_parents: vec![StackNavigationLink {
                branch_name: "feature/other".to_string(),
                change_request_number: Some(9),
            }],
            gate_open: false,
        }),
    ))
    .unwrap();
    assert!(closed.contains("(gate closed)"));
    let open = render_stack_navigation_block(&view(
        "feature/mid",
        Some(StackNavigationJoin {
            secondary_parents: vec![StackNavigationLink {
                branch_name: "feature/other".to_string(),
                change_request_number: Some(9),
            }],
            gate_open: true,
        }),
    ))
    .unwrap();
    assert!(open.contains("(gate open)"));
    assert!(!open.contains("(gate closed)"));
}

#[test]
fn join_upsert_replaces_closed_block_with_open_block() {
    let join = |gate_open: bool| {
        Some(StackNavigationJoin {
            secondary_parents: vec![StackNavigationLink {
                branch_name: "feature/other".to_string(),
                change_request_number: Some(9),
            }],
            gate_open,
        })
    };
    let closed = upsert_stack_navigation_block("", &view("feature/mid", join(false))).unwrap();
    assert!(closed.contains("(gate closed)"));
    let opened = upsert_stack_navigation_block(&closed, &view("feature/mid", join(true))).unwrap();
    assert!(opened.contains("(gate open)"));
    assert!(!opened.contains("(gate closed)"));
}

#[test]
fn duplicated_begin_marker_is_rejected_not_rewritten() {
    let body = format!(
        "{STACK_NAV_BEGIN_MARKER}\nold\n{STACK_NAV_BEGIN_MARKER}\nold\n{STACK_NAV_END_MARKER}"
    );
    let error = upsert_stack_navigation_block(&body, &view("feature/mid", None)).unwrap_err();
    match error {
        Error::Stack {
            reason: StackRejection::StackNavigationMarkersCorrupted { branch_name },
        } => {
            assert_eq!(branch_name, "feature/mid");
        }
        other => panic!("expected StackNavigationMarkersCorrupted, got {other:?}"),
    }
}

#[test]
fn reversed_markers_are_rejected_not_rewritten() {
    let body = format!("{STACK_NAV_END_MARKER}\nold\n{STACK_NAV_BEGIN_MARKER}");
    assert!(upsert_stack_navigation_block(&body, &view("feature/mid", None)).is_err());
    assert!(remove_stack_navigation_block(&body, "feature/mid").is_err());
}

#[test]
fn forged_markers_are_rejected_on_removal_too() {
    let body =
        format!("{STACK_NAV_BEGIN_MARKER}\nold\n{STACK_NAV_END_MARKER}\n{STACK_NAV_END_MARKER}");
    let error = remove_stack_navigation_block(&body, "feature/mid").unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackNavigationMarkersCorrupted { .. } }
    ));
}

#[test]
fn non_ascii_surrounding_text_is_preserved() {
    let body = "标题 🎉\n\n结尾 🎊";
    let updated = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    assert!(updated.starts_with("标题 🎉"));
    assert!(updated.contains("结尾 🎊"));
    let removed = remove_stack_navigation_block(&updated, "feature/mid").unwrap();
    assert_eq!(removed, "标题 🎉\n\n结尾 🎊");
}

#[test]
fn body_over_the_bound_is_rejected() {
    let oversized_prefix = "x".repeat(MAX_STACK_NAV_BODY_BYTES + 1);
    let error =
        upsert_stack_navigation_block(&oversized_prefix, &view("feature/mid", None)).unwrap_err();
    match error {
        Error::Stack {
            reason: StackRejection::StackNavigationBodyTooLarge { branch_name, max, .. },
        } => {
            assert_eq!(branch_name, "feature/mid");
            assert_eq!(max, MAX_STACK_NAV_BODY_BYTES);
        }
        other => panic!("expected StackNavigationBodyTooLarge, got {other:?}"),
    }
}

#[test]
fn trailing_newline_round_trips_exactly() {
    let body = "Before text.\n";
    let inserted = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    let removed = remove_stack_navigation_block(&inserted, "feature/mid").unwrap();
    assert_eq!(removed, body);
}

#[test]
fn crlf_body_round_trips_exactly() {
    let body = "text\r\n";
    let inserted = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    assert!(inserted.starts_with("text\r\n"));
    let removed = remove_stack_navigation_block(&inserted, "feature/mid").unwrap();
    assert_eq!(removed, body);
}

#[test]
fn crlf_body_survives_replace_round_trip() {
    let body = "text\r\n";
    let once = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    let twice = upsert_stack_navigation_block(&once, &view("feature/mid", None)).unwrap();
    assert_eq!(once, twice);
    let removed = remove_stack_navigation_block(&twice, "feature/mid").unwrap();
    assert_eq!(removed, body);
}

#[test]
fn branch_name_with_backtick_is_rejected_not_rendered() {
    let mut malicious = view("feature/mid", None);
    malicious.parents = vec![StackNavigationLink {
        branch_name: "feature/`x".to_string(),
        change_request_number: None,
    }];
    let error = upsert_stack_navigation_block("", &malicious).unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackNavigationBranchNameUnrenderable { .. } }
    ));
}

#[test]
fn branch_name_with_mention_is_rejected_not_rendered() {
    let mut malicious = view("feature/mid", None);
    malicious.parents = vec![StackNavigationLink {
        branch_name: "@everyone".to_string(),
        change_request_number: None,
    }];
    let error = upsert_stack_navigation_block("", &malicious).unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackNavigationBranchNameUnrenderable { .. } }
    ));
}

#[test]
fn safe_branch_name_is_rendered_inside_a_code_span() {
    let updated = upsert_stack_navigation_block("", &view("feature/mid", None)).unwrap();
    assert!(updated.contains("`feature/base` (#10)"));
    assert!(updated.contains("`feature/top` (#12)"));
}

#[test]
fn empty_join_is_rejected_not_defaulted() {
    let malformed = view(
        "feature/mid",
        Some(StackNavigationJoin { secondary_parents: Vec::new(), gate_open: true }),
    );
    let error = render_stack_navigation_block(&malformed).unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackNavigationJoinWithoutSecondaryParents { .. } }
    ));
}

#[test]
fn position_out_of_range_is_rejected_not_rendered() {
    let mut malformed = view("feature/mid", None);
    malformed.position = shared_types::StackNavigationPosition { index: 5, count: 3 };
    let error = render_stack_navigation_block(&malformed).unwrap_err();
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackNavigationPositionOutOfRange { .. } }
    ));
}

#[test]
fn begin_marker_without_end_is_rejected() {
    let body = format!("{STACK_NAV_BEGIN_MARKER}\norphaned");
    assert!(upsert_stack_navigation_block(&body, &view("feature/mid", None)).is_err());
    assert!(remove_stack_navigation_block(&body, "feature/mid").is_err());
}

#[test]
fn end_marker_without_begin_is_rejected() {
    let body = format!("orphaned\n{STACK_NAV_END_MARKER}");
    assert!(upsert_stack_navigation_block(&body, &view("feature/mid", None)).is_err());
    assert!(remove_stack_navigation_block(&body, "feature/mid").is_err());
}

#[test]
fn removal_on_unstack_preserves_user_text_outside_markers() {
    let body = "Before text.";
    let inserted = upsert_stack_navigation_block(body, &view("feature/mid", None)).unwrap();
    let removed = remove_stack_navigation_block(&inserted, "feature/mid").unwrap();
    assert_eq!(removed, "Before text.");
}

#[test]
fn removal_without_markers_is_a_no_op() {
    let body = "No markers at all.";
    let removed = remove_stack_navigation_block(body, "feature/mid").unwrap();
    assert_eq!(removed, body);
}

#[tokio::test]
async fn github_update_description_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull_with_body(scope.instance(), "old body");
    let after = github_pull_with_body(scope.instance(), "new body");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(github_repository(scope.instance())),
        response(after.clone()),
        response(github_repository(scope.instance())),
        response(after),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter
        .update_description(&identity(&scope), 7, HEAD, "old body", "new body")
        .await
        .unwrap();
    let WriteOutcome::Confirmed(change_request) = outcome else {
        panic!("expected a confirmed description update, got {outcome:?}");
    };
    assert_eq!(change_request.body, "new body");
    transport.assert_exhausted(GITHUB_DESCRIPTION_CONFIRMATION_REQUEST_COUNT);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), GITHUB_DESCRIPTION_CONFIRMATION_REQUEST_COUNT);
    let patch = &requests[3];
    assert_eq!(patch.method(), Method::PATCH);
    assert!(patch.url().path().ends_with("/repositories/42/pulls/7"));
    let payload: Value = serde_json::from_slice(patch.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["body"], "new body");
}

#[tokio::test]
async fn github_update_description_readback_mismatch_is_a_typed_error() {
    let scope = account_scope(ProviderKind::GitHub);
    let before = github_pull_with_body(scope.instance(), "old body");
    let unchanged = github_pull_with_body(scope.instance(), "old body");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(before),
        response(github_repository(scope.instance())),
        response(unchanged.clone()),
        response(github_repository(scope.instance())),
        response(unchanged),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter
        .update_description(&identity(&scope), 7, HEAD, "old body", "new body")
        .await
        .unwrap_err();
    match error {
        Error::Provider { detail, .. } => {
            assert!(detail.contains("read-back body does not match"));
        }
        other => panic!("expected a typed provider error, got {other:?}"),
    }
    transport.assert_exhausted(GITHUB_DESCRIPTION_CONFIRMATION_REQUEST_COUNT);
    assert_eq!(
        transport.requests.lock().unwrap().len(),
        GITHUB_DESCRIPTION_CONFIRMATION_REQUEST_COUNT
    );
}

#[tokio::test]
async fn github_update_description_rejects_lost_update_before_any_write() {
    let scope = account_scope(ProviderKind::GitHub);
    let concurrently_edited = github_pull_with_body(scope.instance(), "someone else's edit");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(concurrently_edited),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter
        .update_description(&identity(&scope), 7, HEAD, "stale caller body", "new body")
        .await
        .unwrap_err();
    match error {
        Error::Provider { detail, .. } => {
            assert!(detail.contains("changed since it was last read"));
        }
        other => panic!("expected a typed provider error, got {other:?}"),
    }
    transport.assert_exhausted(GITHUB_DESCRIPTION_STALE_REQUEST_COUNT);
    assert_eq!(transport.requests.lock().unwrap().len(), GITHUB_DESCRIPTION_STALE_REQUEST_COUNT);
}

#[tokio::test]
async fn github_update_description_rejects_control_characters_before_any_http_call() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter
        .update_description(&identity(&scope), 7, HEAD, "old body", "new\u{0007}body")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
    let requests = transport.requests.lock().unwrap();
    assert!(requests.is_empty(), "an invalid outgoing body must not reach the network");
}

#[tokio::test]
async fn github_update_description_rejects_oversized_body_before_any_http_call() {
    let scope = account_scope(ProviderKind::GitHub);
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    const OVERSIZED_DESCRIPTION_BYTES: usize = 500_000;
    let oversized = "x".repeat(OVERSIZED_DESCRIPTION_BYTES);
    let error = adapter
        .update_description(&identity(&scope), 7, HEAD, "old body", &oversized)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }));
    let requests = transport.requests.lock().unwrap();
    assert!(requests.is_empty(), "an oversized outgoing body must not reach the network");
}

#[tokio::test]
async fn gitlab_update_description_confirms_after_matching_readback() {
    let scope = account_scope(ProviderKind::GitLab);
    let before = gitlab_merge_with_description(scope.instance(), "old body");
    let after = gitlab_merge_with_description(scope.instance(), "new body");
    let transport =
        ScriptedTransport::new(vec![response(before), response(after.clone()), response(after)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter
        .update_description(&identity(&scope), 7, HEAD, "old body", "new body")
        .await
        .unwrap();
    let WriteOutcome::Confirmed(change_request) = outcome else {
        panic!("expected a confirmed description update, got {outcome:?}");
    };
    assert_eq!(change_request.body, "new body");
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    let put = &requests[1];
    assert_eq!(put.method(), Method::PUT);
    assert!(put.url().path().ends_with("/projects/42/merge_requests/7"));
    let payload: Value = serde_json::from_slice(put.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["description"], "new body");
}

#[tokio::test]
async fn gitlab_update_description_rejects_lost_update_before_any_write() {
    let scope = account_scope(ProviderKind::GitLab);
    let concurrently_edited =
        gitlab_merge_with_description(scope.instance(), "someone else's edit");
    let transport = ScriptedTransport::new(vec![response(concurrently_edited)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let error = adapter
        .update_description(&identity(&scope), 7, HEAD, "stale caller body", "new body")
        .await
        .unwrap_err();
    match error {
        Error::Provider { detail, .. } => {
            assert!(detail.contains("changed since it was last read"));
        }
        other => panic!("expected a typed provider error, got {other:?}"),
    }
    transport.assert_exhausted(1);
}

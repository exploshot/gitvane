use std::sync::Arc;

use providers::contract::auth::AuthScheme;
use providers::contract::dto::WriteOutcome;
use providers::contract::identity::*;
use providers::forgejo::ForgejoAdapter;
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::diagnostics::ConnectionFailure;
use providers::transport::{ApiClient, HttpResponse, HttpTransport, TransportFault};
use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use shared_errors::Error;

use super::support::{ScriptedTransport, instance, response};

const HEAD_NUMBER: u64 = 7;
const CREATED: &str = "2026-09-06T12:00:00Z";
const SECRET: &str = "fixture-token-never-live";

fn client<T: HttpTransport + 'static>(scope: AccountScope, transport: Arc<T>) -> ApiClient {
    super::support::client(
        &scope,
        transport,
        AuthScheme::default_for(scope.instance().kind()),
        SECRET,
    )
}

fn scope_for(kind: ProviderKind) -> AccountScope {
    AccountScope::new(instance(kind, Deployment::Cloud), AccountId::new("1").unwrap())
}

fn identity_for(scope: &AccountScope) -> RepositoryIdentity {
    RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

fn repository_row(scope: &AccountScope) -> Value {
    json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":true,"admin":false},
        "html_url":format!("{}/group/project",scope.instance().web_origin().canonical())})
}

fn posted_comment() -> Value {
    json!({"id": 900, "user": {"login": "alice"}, "body": "Nice work", "created_at": CREATED,
        "html_url": "https://github.com/group/project/issues/7#issuecomment-900"})
}

#[tokio::test]
async fn github_comment_on_issue_posts_once_and_parses_the_created_comment() {
    let scope = scope_for(ProviderKind::GitHub);
    let transport =
        ScriptedTransport::new(vec![response(repository_row(&scope)), response(posted_comment())]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity_for(&scope);
    let outcome = adapter.comment_on_issue(&repository, HEAD_NUMBER, "Nice work").await.unwrap();
    let WriteOutcome::Confirmed(comment) = outcome else {
        panic!("expected a confirmed comment, got {outcome:?}");
    };
    assert_eq!(comment.body, "Nice work");
    assert_eq!(comment.author.as_deref(), Some("alice"));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].url().path(), "/repositories/42/issues/7/comments");
}

const MAX_COMMENT_BODY_BYTES: usize = 262_144;

#[tokio::test]
async fn github_comment_on_issue_rejects_empty_and_oversized_bodies_without_sending_a_request() {
    let scope = scope_for(ProviderKind::GitHub);
    let repository = identity_for(&scope);
    let oversized = "a".repeat(MAX_COMMENT_BODY_BYTES + 1);
    for body in ["   ", oversized.as_str()] {
        let transport = ScriptedTransport::new(vec![]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let result = adapter.comment_on_issue(&repository, HEAD_NUMBER, body).await;
        assert!(
            matches!(&result, Err(Error::Dispatch { source, .. }) if matches!(**source, Error::Validation { .. })),
            "{result:?}"
        );
        transport.assert_zero_requests();
    }
}

#[tokio::test]
async fn github_comment_on_issue_distinguishes_a_rights_error_from_an_uncertain_timeout() {
    let scope = scope_for(ProviderKind::GitHub);
    let repository = identity_for(&scope);

    let forbidden = ScriptedTransport::new(vec![
        response(repository_row(&scope)),
        Ok(HttpResponse {
            status: StatusCode::FORBIDDEN,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&json!({"message": "Forbidden"})).unwrap(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), forbidden.clone())).unwrap();
    let rights_error = adapter.comment_on_issue(&repository, HEAD_NUMBER, "Nice work").await;
    assert!(
        matches!(&rights_error, Err(Error::Dispatch { source, .. }) if matches!(**source, Error::ProviderPermissionDenied { .. })),
        "{rights_error:?}"
    );
    forbidden.assert_exhausted(2);

    let timed_out = ScriptedTransport::new(vec![
        response(repository_row(&scope)),
        Err(TransportFault::new(ConnectionFailure::Timeout)),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), timed_out.clone())).unwrap();
    let outcome = adapter.comment_on_issue(&repository, HEAD_NUMBER, "Nice work").await;
    assert!(matches!(outcome, Ok(WriteOutcome::Uncertain { .. })), "{outcome:?}");
    timed_out.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_comment_on_issue_posts_to_the_issue_notes_path_not_merge_requests() {
    let scope = scope_for(ProviderKind::GitLab);
    let transport = ScriptedTransport::new(vec![response(json!({
        "id": 900, "author": {"username": "alice"}, "body": "Nice work", "created_at": CREATED
    }))]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity_for(&scope);
    let outcome = adapter.comment_on_issue(&repository, HEAD_NUMBER, "Nice work").await.unwrap();
    let WriteOutcome::Confirmed(comment) = outcome else {
        panic!("expected a confirmed comment, got {outcome:?}");
    };
    assert_eq!(comment.author.as_deref(), Some("alice"));
    transport.assert_exhausted(1);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[0].url().path(), "/api/v4/projects/42/issues/7/notes");
}

#[tokio::test]
async fn forgejo_comment_on_issue_reuses_the_issues_comments_endpoint() {
    let scope = scope_for(ProviderKind::Forgejo);
    let transport =
        ScriptedTransport::new(vec![response(repository_row(&scope)), response(posted_comment())]);
    let adapter = ForgejoAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity_for(&scope);
    let outcome = adapter.comment_on_issue(&repository, HEAD_NUMBER, "Nice work").await.unwrap();
    let WriteOutcome::Confirmed(comment) = outcome else {
        panic!("expected a confirmed comment, got {outcome:?}");
    };
    assert_eq!(comment.author.as_deref(), Some("alice"));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert!(requests[1].url().path().ends_with("/repos/group/project/issues/7/comments"));
}

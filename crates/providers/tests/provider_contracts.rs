use super::support::{ScriptedTransport, instance, response};

#[path = "fixtures/repository_issues_page.rs"]
mod repository_issues_page;
use repository_issues_page::{repository_issue_node, repository_issues_page};

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    capability::{Capability, CapabilityOutcome, ServerVersion},
    dto::*,
    identity::*,
    sync::PullRequestReviewDecision,
};
use providers::transport::backoff::MAX_RETRY_ATTEMPTS;
use providers::transport::diagnostics::{ConnectionFailure, CredentialSource, WriteDelivery};
use providers::transport::origin::InstanceOrigin;
use providers::transport::pagination::{PageCursor, next_page};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, MAX_RESPONSE_BYTES, ReqwestTransport, ResponseFuture,
    TransportConfig, TransportFault, TransportResult,
};
use providers::{
    forgejo::{self, ForgejoAdapter},
    github::{self, GithubAdapter},
    gitlab::{self, GitlabAdapter, GitlabDraftNote},
};
use reqwest::{
    Method, Request, StatusCode, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{DispatchPhase, Error};
use shared_types::forge_repository::ForgeRepositoryQuery;
use shared_types::provider::ProviderIssueState;

const GITHUB_WEB_REPOSITORY: &str = "https://github.com/group/project";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SECRET: &str = "fixture-token-never-live";
const CREATED: &str = "2026-09-06T12:00:00Z";
const REVIEW_CHILD_ROLE_ENV: &str = "GITVANE_REVIEW_LOCK_TEST_ROLE";
const REVIEW_CHILD_DIRECTORY_ENV: &str = "GITVANE_REVIEW_LOCK_TEST_DIRECTORY";
const REVIEW_CHILD_TEST: &str = "gitlab_review_submission_process_child";
const REVIEW_CHILD_WAIT: Duration = Duration::from_secs(10);
const REVIEW_SECOND_CHECK_WINDOW: Duration = Duration::from_secs(1);
const REVIEW_FILE_POLL: Duration = Duration::from_millis(10);
const REVIEW_FIRST: &str = "first";
const REVIEW_SECOND: &str = "second";
const REVIEW_FIRST_NOTE_ID: u64 = 1;
const REVIEW_SECOND_NOTE_ID: u64 = 2;
const REVIEW_ACCOUNT_ID: &str = "1";
const REVIEW_REQUEST_NUMBER: u64 = 7;
const REVIEW_MOCK_LOCK_FILE: &str = "mock-stage.lock";
const REVIEW_STAGED_FILE: &str = "staged";
const REVIEW_STORE_LOCK_PREFIX: &str = "gitlab-review-";
const REVIEW_STORE_LOCK_SUFFIX: &str = ".lock";

fn review_lock_dir() -> &'static Path {
    static DIRECTORY: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIRECTORY.get_or_init(|| tempfile::tempdir().unwrap()).path()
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
fn account_scope(kind: ProviderKind, deployment: Deployment, account: &str) -> AccountScope {
    AccountScope::new(instance(kind, deployment), AccountId::new(account).unwrap())
}
fn client<T: HttpTransport + 'static>(scope: AccountScope, transport: Arc<T>) -> ApiClient {
    super::support::client(
        &scope,
        transport,
        AuthScheme::default_for(scope.instance().kind()),
        SECRET,
    )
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
        "permissions":{"pull":true,"push":false,"admin":false},"html_url":format!("{}/group/project",instance.web_origin().canonical())})
}

fn commit_pull_request_pair(kind: ProviderKind) -> Value {
    let web = instance(kind, Deployment::Cloud).web_origin().canonical().to_owned();
    match kind {
        ProviderKind::GitHub => json!([
            {"number":7,"title":" First\nrequest ","state":"open","merged_at":null,
             "html_url":format!("{web}/group/project/pull/7"),"base":{"ref":"main"}},
            {"number":8,"title":"Second request","state":"closed","merged_at":CREATED,
             "html_url":format!("{web}/group/project/pull/8"),"base":{"ref":"release"}}
        ]),
        ProviderKind::GitLab => json!([
            {"iid":7,"title":" First\nrequest ","state":"opened","target_branch":"main",
             "web_url":format!("{web}/group/project/-/merge_requests/7")},
            {"iid":8,"title":"Second request","state":"merged","target_branch":"release",
             "web_url":format!("{web}/group/project/-/merge_requests/8")}
        ]),
        ProviderKind::Forgejo => panic!("Forgejo has no commit containment list"),
    }
}

fn assert_commit_pull_request_pair(
    outcome: CapabilityOutcome<providers::contract::commit_pull_requests::CommitPullRequests>,
) {
    let answer = outcome.into_available().unwrap();
    assert!(!answer.incomplete);
    let requests = answer.requests;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].number, 7);
    assert_eq!(requests[0].title, "First request");
    assert_eq!(requests[0].state, ChangeRequestState::Open);
    assert!(!requests[0].merged);
    assert_eq!(requests[0].base_branch, "main");
    assert_eq!(requests[1].number, 8);
    assert_eq!(requests[1].state, ChangeRequestState::Merged);
    assert!(requests[1].merged);
    assert_eq!(requests[1].base_branch, "release");
}

#[tokio::test]
async fn github_commit_pull_requests_bounds_and_validates_the_small_read() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let pair = commit_pull_request_pair(ProviderKind::GitHub);
    let mut bad_url = pair.clone();
    bad_url[0]["html_url"] = json!("https://elsewhere.test/group/project/pull/7");
    let mut bad_title = pair.clone();
    bad_title[0]["title"] = json!("x".repeat(providers::contract::sync::MAX_TITLE_BYTES + 1));
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(pair.clone()),
        response(json!(vec![pair[0].clone(); 11])),
        response(bad_url),
        response(bad_title),
        Ok(HttpResponse {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(
                &json!({"message":format!("No commit found for SHA: {BASE}")}),
            )
            .unwrap(),
        }),
        response(github_repository(scope.instance())),
        response_with(StatusCode::FORBIDDEN, &[]),
        response_with(StatusCode::NOT_FOUND, &[]),
        response_with(StatusCode::NOT_FOUND, &[]),
        response_with(StatusCode::METHOD_NOT_ALLOWED, &[]),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    assert!(adapter.commit_pull_requests(&repository, "abc1234").await.is_err());
    transport.assert_zero_requests();
    assert_commit_pull_request_pair(adapter.commit_pull_requests(&repository, HEAD).await.unwrap());
    for expected in [[7], [8], [8]] {
        let answer = adapter
            .commit_pull_requests(&repository, HEAD)
            .await
            .unwrap()
            .into_available()
            .unwrap();
        assert!(answer.incomplete);
        let numbers: Vec<u64> = answer.requests.iter().map(|request| request.number).collect();
        assert_eq!(numbers, expected);
    }
    let absent =
        adapter.commit_pull_requests(&repository, BASE).await.unwrap().into_available().unwrap();
    assert!(transport.request_count() >= 7);
    assert!(absent.requests.is_empty() && !absent.incomplete);
    assert!(matches!(
        adapter.commit_pull_requests(&repository, HEAD).await,
        Err(Error::ProviderResponse { status_code: 403, .. })
    ));
    assert!(matches!(
        adapter.commit_pull_requests(&repository, BASE).await,
        Err(Error::ProviderResponse { status_code: 404, .. })
    ));
    assert!(matches!(
        adapter.commit_pull_requests(&repository, HEAD).await.unwrap(),
        CapabilityOutcome::Unavailable { capability: Capability::CommitPullRequests, .. }
    ));
    transport.assert_exhausted(11);
    assert_eq!(
        transport.path_and_query(1),
        format!("/repositories/42/commits/{HEAD}/pulls?per_page=10")
    );
}

#[tokio::test]
async fn gitlab_commit_pull_requests_bounds_and_validates_the_small_read() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let pair = commit_pull_request_pair(ProviderKind::GitLab);
    let mut bad_url = pair.clone();
    bad_url[0]["web_url"] = json!("https://gitlab.com/group/other/-/merge_requests/7");
    let transport = ScriptedTransport::new(vec![
        response(pair.clone()),
        response(json!(vec![pair[0].clone(); 11])),
        response(bad_url),
        response(json!({"merge_requests":pair})),
        response_with(StatusCode::NOT_FOUND, &[]),
        response(json!({"id":42,"path_with_namespace":"group/project","name":"project",
            "web_url":"https://gitlab.com/group/project","default_branch":"main",
            "forked_from_project":null})),
        response_with(StatusCode::UNAUTHORIZED, &[]),
        response_with(StatusCode::NOT_FOUND, &[]),
        response_with(StatusCode::NOT_FOUND, &[]),
        response_with(StatusCode::METHOD_NOT_ALLOWED, &[]),
    ]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    assert!(adapter.commit_pull_requests(&repository, "main").await.is_err());
    transport.assert_zero_requests();
    assert_commit_pull_request_pair(adapter.commit_pull_requests(&repository, HEAD).await.unwrap());
    for expected in [[7], [8]] {
        let answer = adapter
            .commit_pull_requests(&repository, HEAD)
            .await
            .unwrap()
            .into_available()
            .unwrap();
        assert!(answer.incomplete);
        let numbers: Vec<u64> = answer.requests.iter().map(|request| request.number).collect();
        assert_eq!(numbers, expected);
    }
    assert!(matches!(
        adapter.commit_pull_requests(&repository, HEAD).await,
        Err(Error::Validation { .. })
    ));
    let absent =
        adapter.commit_pull_requests(&repository, BASE).await.unwrap().into_available().unwrap();
    assert!(transport.request_count() >= 6);
    assert!(absent.requests.is_empty() && !absent.incomplete);
    assert!(matches!(
        adapter.commit_pull_requests(&repository, HEAD).await,
        Err(Error::ProviderResponse { status_code: 401, .. })
    ));
    assert!(matches!(
        adapter.commit_pull_requests(&repository, BASE).await,
        Err(Error::ProviderResponse { status_code: 404, .. })
    ));
    assert!(matches!(
        adapter.commit_pull_requests(&repository, HEAD).await.unwrap(),
        CapabilityOutcome::Unavailable { capability: Capability::CommitPullRequests, .. }
    ));
    transport.assert_exhausted(10);
    assert_eq!(
        transport.path_and_query(0),
        format!("/api/v4/projects/42/repository/commits/{HEAD}/merge_requests?per_page=10")
    );
}

#[tokio::test]
async fn forgejo_commit_pull_requests_reports_unsupported_and_validates_input() {
    let scope = account_scope(ProviderKind::Forgejo, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = ForgejoAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.commit_pull_requests(&identity(&scope), HEAD).await.unwrap(),
        CapabilityOutcome::Unavailable { capability: Capability::CommitPullRequests, .. }
    ));
    assert!(matches!(
        adapter.commit_pull_requests(&identity(&scope), "HEAD").await,
        Err(Error::Validation { .. })
    ));
    let foreign = account_scope(ProviderKind::Forgejo, Deployment::Cloud, "2");
    assert!(matches!(
        adapter.commit_pull_requests(&identity(&foreign), HEAD).await,
        Err(Error::Validation { .. })
    ));
    transport.assert_zero_requests();
    transport.assert_consumed();
}

#[tokio::test]
async fn github_number_classifies_a_pull_request_before_reading_its_detail() {
    let cases = [
        json!({"number":7,"pull_request":{"html_url":"https://github.com/group/project/pull/7"},
            "html_url":"https://github.com/group/project/issues/7"}),
        json!({"number":7,"pull_request":{},"html_url":"https://github.com/group/project/pull/7"}),
    ];
    let expected_cases = 2;
    assert_eq!(cases.len(), expected_cases);
    let mut observed = 0;
    for issue_response in cases {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(vec![
            response(github_repository(scope.instance())),
            response(issue_response),
            response(github_pull(scope.instance())),
        ]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let repository = identity(&scope);
        assert!(adapter.reference_issue(&repository, 7).await.unwrap().is_none());
        let pull = adapter.change_request(&repository, 7).await.unwrap();
        assert_eq!(pull.number, 7);
        assert_eq!(pull.source.ref_name, "topic");
        assert_eq!(pull.target.ref_name, "main");
        transport.assert_exhausted(3);
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1].url().path(), "/repositories/42/issues/7");
        assert_eq!(requests[2].url().path(), "/repositories/42/pulls/7");
        observed += 1;
    }
    assert_eq!(observed, expected_cases);
}

#[tokio::test]
async fn a_reader_is_offered_assignable_users_not_the_refused_collaborators() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!({"data":{"repository":{"viewerPermission":"READ"}}})),
        response(json!({"data":{"repository":{"assignableUsers":{
            "nodes":[{"login":"octo","name":null}]}}}})),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let offered = adapter.assignable_reviewers(&identity(&scope), "oc").await.unwrap();
    assert_eq!(offered.iter().map(|user| user.login.as_str()).collect::<Vec<_>>(), ["octo"]);
    transport.assert_exhausted(2);
}

fn github_issue_variables(transport: &ScriptedTransport, index: usize) -> Value {
    let requests = transport.requests.lock().unwrap();
    let body = requests[index].body().unwrap().as_bytes().unwrap();
    serde_json::from_slice::<Value>(body).unwrap()["variables"].take()
}

#[tokio::test]
async fn github_cloud_issue_pages_follow_the_end_cursor_and_reject_foreign_cursors() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(repository_issues_page(
            &[repository_issue_node(GITHUB_WEB_REPOSITORY, 1, "OPEN", "Issue")],
            Some("page-two"),
        )),
        response(repository_issues_page(
            &[repository_issue_node(GITHUB_WEB_REPOSITORY, 2, "OPEN", "Issue")],
            None,
        )),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    let first = adapter
        .list_issues(&identity(&scope), PageCursor::First, ProviderIssueState::Open)
        .await
        .unwrap();
    assert_eq!(first.items.len(), 1);
    let cursor = first.next.as_ref().expect("the end cursor must produce a next page");
    let second = adapter
        .list_issues(
            &identity(&scope),
            PageCursor::from_next(cursor.as_str()).unwrap(),
            ProviderIssueState::Open,
        )
        .await
        .unwrap();
    assert_eq!(second.items[0].number, 2);
    assert!(second.next.is_none());

    let foreign = cursor.as_str().replace("repository=42", "repository=43");
    let refused = adapter
        .list_issues(
            &identity(&scope),
            PageCursor::from_next(&foreign).unwrap(),
            ProviderIssueState::Open,
        )
        .await;
    assert!(
        matches!(&refused, Err(Error::Validation { reason }) if reason == "pagination cursor changed the provider endpoint"),
        "{refused:?}"
    );
    transport.assert_exhausted(2);
    assert_eq!(github_issue_variables(&transport, 1)["after"], json!("page-two"));
}

fn github_pull(instance: &ProviderInstance) -> Value {
    json!({"id":900,"number":7,"title":"Review","body":"body","state":"open","draft":true,
        "user":{"login":"author"},"head":{"repo":{"id":99,"full_name":"fork/project"},"ref":"topic","sha":HEAD},
        "base":{"repo":{"id":42,"full_name":"group/project"},"ref":"main","sha":BASE},
        "html_url":format!("{}/group/project/pull/7",instance.web_origin().canonical()),"created_at":CREATED,"updated_at":CREATED})
}

#[tokio::test]
async fn github_created_pull_response_confirms_a_real_shaped_201() {
    const REPOSITORY_ID: u64 = 1_001;
    const PULL_NUMBER: u64 = 16;
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let repository = RepositoryIdentity::new(
        scope.clone(),
        RemoteRepositoryId::from_number(REPOSITORY_ID),
        RepositoryLocator::parse("example-owner/example-repo").unwrap(),
    );
    let mut repository_response = github_repository(scope.instance());
    repository_response["id"] = json!(REPOSITORY_ID);
    repository_response["full_name"] = json!("example-owner/example-repo");
    repository_response["html_url"] =
        json!(format!("{}/example-owner/example-repo", scope.instance().web_origin().canonical()));
    let recorded = include_bytes!("fixtures/github/created_pulls/pull-16.json");
    assert!(recorded.len() < MAX_RESPONSE_BYTES);
    let transport = ScriptedTransport::new(vec![
        response(repository_response),
        Ok(HttpResponse {
            status: StatusCode::CREATED,
            headers: HeaderMap::new(),
            body: recorded.to_vec(),
        }),
    ]);
    let adapter = GithubAdapter::new(client(scope, Arc::clone(&transport))).unwrap();
    let outcome = adapter
        .create_change_request(
            &repository,
            "topic/startup",
            "release-base",
            "topic/startup",
            "",
            false,
        )
        .await
        .unwrap();
    let WriteOutcome::Confirmed(request) = outcome else {
        panic!("the recorded creation response must confirm the write");
    };
    assert_eq!(request.number, PULL_NUMBER);
    assert_eq!(request.source.ref_name, "topic/startup");
    assert_eq!(request.target.ref_name, "release-base");
    assert_eq!(request.head_oid, "12e3b1f5b44f2b8745f978d25447a8a288839686");
    assert_eq!(request.state, ChangeRequestState::Open);
    assert_eq!(request.source.repository_id.as_ref(), Some(repository.remote_id()));
    assert_eq!(request.target.repository_id.as_ref(), Some(repository.remote_id()));
    assert_eq!(request.body, "");
    transport.assert_exhausted(2);
}

fn gitlab_merge(instance: &ProviderInstance) -> Value {
    json!({"id":900,"iid":7,"title":"Review","description":"body","state":"opened","draft":false,
        "author":{"username":"author"},"source_project_id":99,"target_project_id":42,"source_branch":"topic","target_branch":"main","sha":HEAD,
        "diff_refs":{"head_sha":HEAD,"base_sha":BASE,"start_sha":BASE},"web_url":format!("{}/group/project/-/merge_requests/7",instance.web_origin().canonical()),"created_at":CREATED,"updated_at":CREATED})
}
fn same_project_gitlab_merge(instance: &ProviderInstance) -> Value {
    let mut merge = gitlab_merge(instance);
    merge["source_project_id"] = json!(42);
    merge
}
fn github_review() -> Value {
    json!({"id":25,"user":{"login":"reviewer"},"state":"APPROVED","body":"looks good","commit_id":HEAD,"submitted_at":CREATED})
}
fn note() -> Value {
    json!({"id":1,"author":{"username":"reviewer"},"body":"note","created_at":CREATED,"resolvable":true,"resolved":false,
    "position":{"position_type":"text","head_sha":HEAD,"base_sha":BASE,"start_sha":BASE,"new_path":"src/main.rs","old_path":"src/main.rs","new_line":7,"old_line":null}})
}
fn text_response(status: StatusCode, body: &str) -> TransportResult {
    Ok(HttpResponse { status, headers: HeaderMap::new(), body: body.as_bytes().to_vec() })
}

#[test]
fn explicit_instances_accounts_and_stable_repository_ids_are_isolated() {
    let scopes: Vec<_> = [ProviderKind::GitHub, ProviderKind::GitLab]
        .into_iter()
        .flat_map(|kind| {
            [Deployment::Cloud, Deployment::SelfHosted].into_iter().flat_map(move |deployment| {
                ["1", "2"].into_iter().map(move |account| account_scope(kind, deployment, account))
            })
        })
        .collect();
    assert_eq!(scopes.len(), 8);
    for (index, left) in scopes.iter().enumerate() {
        let repository = identity(left);
        let renamed = RepositoryIdentity::new(
            repository.scope().clone(),
            repository.remote_id().clone(),
            RepositoryLocator::parse("renamed/project").unwrap(),
        );
        assert_eq!(repository.scope(), renamed.scope());
        assert_eq!(repository.remote_id(), renamed.remote_id());
        for (other, right) in scopes.iter().enumerate() {
            assert_eq!(left != right, index != other);
            let other_repository = identity(right);
            assert_eq!(
                (repository.scope(), repository.remote_id())
                    == (other_repository.scope(), other_repository.remote_id()),
                index == other
            );
        }
    }
}

#[test]
fn credential_debug_and_authorization_never_cross_instance_boundaries() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let token = ApiToken::new(SECRET).unwrap();
    assert!(!format!("{token:?} {token}").contains(SECRET));
    let bound = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        token,
    )
    .unwrap();
    assert!(!format!("{bound:?}").contains(SECRET));
    let accepted = Url::parse("https://gitlab.test:8443/forge/api/v4/projects/42").unwrap();
    let (_, value) = bound.authorize(&accepted).unwrap();
    assert!(value.is_sensitive());
    let rejected = [
        "https://other.test:8443/forge/api/v4/projects/42",
        "http://gitlab.test:8443/forge/api/v4/projects/42",
        "https://gitlab.test/forge/api/v4/projects/42",
        "https://gitlab.test:8443/another/projects/42",
    ];
    assert!(rejected.len() > 1);
    for url in rejected {
        assert!(bound.authorize(&Url::parse(url).unwrap()).is_err());
    }
}

#[test]
fn encoded_nested_namespaces_preserve_api_prefix_and_reject_traversal() {
    let origin = InstanceOrigin::parse("https://gitlab.test:8443/forge/api/v4/").unwrap();
    let url = origin.resolve(&["projects", "group/subgroup/project"], &[]).unwrap();
    assert_eq!(url.path(), "/forge/api/v4/projects/group%2Fsubgroup%2Fproject");
    let invalid = [
        "http://gitlab.test",
        "https://user:token@gitlab.test",
        "https://gitlab.test/api?secret=x",
        "https://gitlab.test/api#anchor",
    ];
    assert!(invalid.len() > 1);
    for origin in invalid {
        assert!(InstanceOrigin::parse(origin).is_err());
    }
    assert!(origin.resolve(&["..", "outside"], &[]).is_err());
    assert!(origin.resolve(&["project\\outside"], &[]).is_err());
}

#[test]
fn pagination_rejects_cross_origin_duplicate_and_malformed_next_links() {
    let origin = InstanceOrigin::parse("https://gitlab.test/api/v4").unwrap();
    let cases = [
        "<https://evil.test/api/v4/projects?page=2>; rel=\"next\"",
        "not-a-link; rel=\"next\"",
        "<https://gitlab.test/api/v4/projects?page=2>; rel=\"next\", <https://gitlab.test/api/v4/projects?page=3>; rel=\"next\"",
    ];
    assert!(cases.len() > 1);
    for value in cases {
        let mut headers = HeaderMap::new();
        headers.insert("link", HeaderValue::from_str(value).unwrap());
        assert!(next_page(&headers, &origin).is_err());
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        "link",
        HeaderValue::from_static("<https://gitlab.test/api/v4/projects?page=2>; rel=\"next\""),
    );
    assert_eq!(next_page(&headers, &origin).unwrap().unwrap().query(), Some("page=2"));
}

#[tokio::test]
async fn github_files_follow_canonical_repository_id_links_without_relaxing_scope() {
    let mut checked = 0;
    for deployment in [Deployment::Cloud, Deployment::SelfHosted] {
        for linked_id in [42, 43] {
            checked += 1;
            let scope = account_scope(ProviderKind::GitHub, deployment, "1");
            let file =
                |path| json!({"filename":path,"status":"modified","additions":1,"deletions":0});
            let mut first = response(json!([file("first.rs")])).unwrap();
            let linked_path = match deployment {
                Deployment::Cloud => format!("/repositories/{linked_id}/pulls/7/files"),
                Deployment::SelfHosted if linked_id == 42 => {
                    "/repos/group/project/pulls/7/files".to_owned()
                }
                Deployment::SelfHosted => "/repos/group/other/pulls/7/files".to_owned(),
            };
            first.headers.insert(
                "link",
                HeaderValue::from_str(&format!(
                    "<{}{linked_path}?per_page=100&page=2>; rel=\"next\"",
                    scope.instance().origin().canonical(),
                ))
                .unwrap(),
            );
            let mut replies = vec![response(github_repository(scope.instance())), Ok(first)];
            let (repository_lookups_after_first_page, second_page_index) = match deployment {
                Deployment::Cloud => (0, 2),
                Deployment::SelfHosted => (1, 3),
            };
            if linked_id == 42 {
                for _ in 0..repository_lookups_after_first_page {
                    replies.push(response(github_repository(scope.instance())));
                }
                replies.push(response(json!([file("second.rs")])));
            }
            let transport = ScriptedTransport::new(replies);
            let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
            let first = adapter.changed_files(&identity(&scope), 7, PageCursor::First).await;
            if linked_id == 43 {
                assert!(first.is_err());
                transport.assert_exhausted(2);
                continue;
            }
            let first = first.unwrap();
            assert_eq!(first.items.len(), 1);
            let second =
                adapter.changed_files(&identity(&scope), 7, first.cursor().unwrap()).await.unwrap();
            assert_eq!(second.items.len(), 1);
            assert!(second.next.is_none());
            let paths: Vec<_> =
                first.items.iter().chain(&second.items).map(|file| file.path.as_str()).collect();
            assert_eq!(paths, ["first.rs", "second.rs"]);
            transport.assert_exhausted(second_page_index + 1);
            let requests = transport.requests.lock().unwrap();
            for index in [1, second_page_index] {
                assert!(requests[index].url().path().ends_with(&linked_path));
            }
            assert!(
                requests[second_page_index]
                    .url()
                    .query_pairs()
                    .any(|(key, value)| key == "page" && value == "2")
            );
        }
    }
    assert_eq!(checked, 4);
}

#[tokio::test]
async fn recreated_enterprise_repository_is_rejected_before_cached_file_path_is_used() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "recreated-files");
    let mut recreated = github_repository(scope.instance());
    recreated["id"] = json!(43);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(json!([])),
        response(recreated),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    assert!(adapter.changed_files(&repository, 7, PageCursor::First).await.is_ok());
    assert!(adapter.changed_files(&repository, 7, PageCursor::First).await.is_err());
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert!(requests[0].url().path().ends_with("/repos/group/project"));
    assert!(requests[1].url().path().ends_with("/repos/group/project/pulls/7/files"));
    assert!(requests[2].url().path().ends_with("/repos/group/project"));
}

#[tokio::test]
async fn gitlab_cloud_and_self_managed_use_project_id_and_local_mr_iid() {
    for deployment in [Deployment::Cloud, Deployment::SelfHosted] {
        let scope = account_scope(ProviderKind::GitLab, deployment, "1");
        let transport = ScriptedTransport::new(vec![response(gitlab_merge(scope.instance()))]);
        let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let merge = adapter.change_request(&identity(&scope), 7).await.unwrap();
        assert_eq!(merge.id, "900");
        assert_eq!(merge.number, 7);
        assert!(merge.from_fork);
        assert_eq!(merge.base_oid.as_deref(), Some(BASE));
        transport.assert_exhausted(1);
        let requests = transport.requests.lock().unwrap();
        assert!(requests[0].url().path().ends_with("/projects/42/merge_requests/7"));
    }
}

#[tokio::test]
async fn foreign_account_repository_is_rejected_before_transport_is_called() {
    let transport = ScriptedTransport::new(Vec::new());
    let own = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let foreign = account_scope(ProviderKind::GitLab, Deployment::Cloud, "2");
    assert_ne!(own, foreign);
    let adapter = GitlabAdapter::new(client(own, transport.clone())).unwrap();
    assert!(adapter.change_request(&identity(&foreign), 7).await.is_err());
    assert_eq!(transport.requests.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn gitlab_offers_to_go_past_the_train_only_where_the_project_allows_it() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let cases = [
        ("allow_all", 40, true),
        ("enforce_with_owner_override", 40, false),
        ("enforce_with_owner_override", 50, true),
        ("enforce_for_all_users", 50, false),
    ];
    for (enforcement, level, allowed) in cases {
        let mut merge = same_project_gitlab_merge(scope.instance());
        merge["detailed_merge_status"] = json!("mergeable");
        let project = json!({"merge_trains_enabled": true, "merge_trains_skip_train_allowed": true,
            "merge_train_enforcement": enforcement,
            "permissions": {"project_access": {"access_level": level}}});
        let transport = ScriptedTransport::new(vec![
            response(json!({"scopes": ["api"]})),
            response(project),
            response(merge),
        ]);
        let adapter = GitlabAdapter::new(client(scope.clone(), transport)).unwrap();

        let options = adapter.merge_options(&identity(&scope), 7, HEAD).await.unwrap();

        assert_eq!(options.past_train, allowed, "{enforcement} {level}");
    }
}

#[tokio::test]
async fn github_review_head_changes_prevent_submission() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance())),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let draft = ReviewDraft {
        body: "review".into(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(BASE.into()),
        comments: Vec::new(),
    };
    assert!(adapter.submit_review(&identity(&scope), 7, BASE, draft).await.is_err());
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert!(requests.iter().all(|request| request.method() == Method::GET));
}

#[tokio::test]
async fn a_single_sign_on_demand_offers_only_an_address_on_github_or_the_connected_host() {
    let cases = [
        ("required; url=https://github.com/orgs/acme/sso", true),
        ("required; url=https://evil.example/orgs/acme/sso", false),
        ("required; url=https://github.com.evil.example/sso", false),
        ("required; url=https://github.com@evil.example/sso", false),
        ("required; url=http://github.com/orgs/acme/sso", false),
    ];
    assert!(cases.iter().any(|(_, offered)| *offered));
    assert!(cases.iter().any(|(_, offered)| !*offered));
    for (header, offered) in cases {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(vec![
            response(github_repository(scope.instance())),
            response(github_pull(scope.instance())),
            response_with(StatusCode::FORBIDDEN, &[("x-github-sso", header)]),
        ]);
        let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let draft = ReviewDraft {
            body: "review".into(),
            verdict: ReviewVerdict::Commented,
            commit_oid: Some(HEAD.into()),
            comments: Vec::new(),
        };
        let error = adapter.submit_review(&identity(&scope), 7, HEAD, draft).await.unwrap_err();
        let Error::Dispatch { source, .. } = error else {
            panic!("{header}: not a dispatched refusal");
        };
        let Error::ProviderSignOnRequired { url, .. } = *source else {
            panic!("{header}: not a sign-on refusal");
        };
        assert_eq!(url.is_some(), offered, "{header}");
        transport.assert_exhausted(3);
    }
}

#[tokio::test]
async fn an_organisation_that_blocks_oauth_apps_is_said_in_words_with_the_way_out() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let refused = json!({"message": "`acme` has enabled OAuth App access restrictions"});
    let transport =
        ScriptedTransport::new(vec![text_response(StatusCode::FORBIDDEN, &refused.to_string())]);
    let adapter = GithubAdapter::new(client(scope, transport)).unwrap();

    let error =
        adapter.repository(&RepositoryLocator::parse("acme/repo").unwrap()).await.unwrap_err();

    assert!(error.to_string().contains("blocks OAuth apps"), "{error}");
    assert!(error.to_string().contains("personal access token"), "{error}");
}

#[tokio::test]
async fn github_review_submission_is_pinned_to_the_inspected_head() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_pull(scope.instance())),
        response(github_review()),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let draft = ReviewDraft {
        body: "review".into(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(HEAD.into()),
        comments: vec![DraftComment {
            path: "src/main.rs".into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 7,
            body: "note".into(),
        }],
    };
    let result = adapter.submit_review(&identity(&scope), 7, HEAD, draft).await.unwrap();
    assert!(matches!(result, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    let request = &requests[2];
    assert_eq!(request.method(), Method::POST);
    assert_eq!(request.url().path(), "/repositories/42/pulls/7/reviews");
    let payload: Value =
        serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["commit_id"], HEAD);
    assert_eq!(payload["comments"][0]["line"], 7);
    assert_eq!(payload["comments"][0]["side"], "RIGHT");
}

#[tokio::test]
async fn ghes_fork_pr_diff_review_checks_and_submission_use_documented_paths() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::SelfHosted, "1");
    let repository = github_repository(scope.instance());
    let pull = github_pull(scope.instance());
    let transport = ScriptedTransport::new(vec![
        response(repository.clone()),
        response(json!([pull.clone()])),
        response(repository.clone()),
        response(pull.clone()),
        response(repository.clone()),
        response(
            json!([{"filename":"src/main.rs","status":"modified","additions":1,"deletions":1,"patch":"@@ -1 +1 @@\n-old\n+new"}]),
        ),
        response(repository.clone()),
        response(json!([github_review()])),
        response(repository.clone()),
        response(
            json!({"total_count":1,"check_runs":[{"id":51,"name":"build","head_sha":HEAD,"status":"completed","conclusion":"success"}]}),
        ),
        response(repository.clone()),
        response(pull),
        response(repository),
        response(github_review()),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let identity = identity(&scope);
    let listed = adapter.list_change_requests(&identity, PageCursor::First).await.unwrap();
    assert_eq!(listed.items.len(), 1);
    assert!(listed.items[0].from_fork);
    assert!(listed.items[0].draft);
    assert_eq!(adapter.change_request(&identity, 7).await.unwrap().head_oid, HEAD);
    assert_eq!(
        adapter.changed_files(&identity, 7, PageCursor::First).await.unwrap().items.len(),
        1
    );
    assert_eq!(adapter.reviews(&identity, 7, PageCursor::First).await.unwrap().items.len(), 1);
    let checks = adapter.check_runs(&identity, HEAD, PageCursor::First).await.unwrap().page;
    assert_eq!(checks.items.len(), 1);
    assert_eq!(checks.items[0].head_oid, HEAD);
    let draft = ReviewDraft {
        body: "review".into(),
        verdict: ReviewVerdict::Approved,
        commit_oid: Some(HEAD.into()),
        comments: vec![DraftComment {
            path: "src/main.rs".into(),
            side: DiffSide::Modified,
            start_line: None,
            line: 1,
            body: "note".into(),
        }],
    };
    assert!(matches!(
        adapter.submit_review(&identity, 7, HEAD, draft).await.unwrap(),
        WriteOutcome::Confirmed(_)
    ));
    transport.assert_exhausted(14);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests.len(), 14);
    for index in [1, 3, 5, 7, 11, 13] {
        assert!(
            requests[index].url().path().starts_with("/api/v3/repos/group/project/pulls/7")
                || requests[index].url().path() == "/api/v3/repos/group/project/pulls"
        );
    }
    assert_eq!(
        requests[9].url().path(),
        format!("/api/v3/repos/group/project/commits/{HEAD}/check-runs")
    );
    assert_eq!(requests[13].method(), Method::POST);
    assert_eq!(requests[13].url().path(), "/api/v3/repos/group/project/pulls/7/reviews");
    let payload: Value =
        serde_json::from_slice(requests[13].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["commit_id"], HEAD);
}

#[tokio::test]
async fn a_write_refused_before_it_left_the_client_is_retried() {
    let transport = ScriptedTransport::new(vec![
        Err(TransportFault::with_delivery(ConnectionFailure::Routing, WriteDelivery::NeverSent)),
        response(json!({"id": 1})),
    ]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let outcome = client
        .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
        .await
        .unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(_)));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_timeout_after_connect_failures_stops_the_write_uncertain_without_a_repeat() {
    let never_sent = (2..MAX_RETRY_ATTEMPTS).map(|_| {
        Err(TransportFault::with_delivery(ConnectionFailure::Routing, WriteDelivery::NeverSent))
    });
    let replies: Vec<TransportResult> = never_sent
        .chain(std::iter::once(Err(TransportFault::new(ConnectionFailure::Timeout))))
        .collect();
    let expected_calls = replies.len();
    assert!(expected_calls > 1);
    let transport = ScriptedTransport::new(replies);
    let client = client(
        account_scope(ProviderKind::GitLab, Deployment::Cloud, "retry-delivery"),
        transport.clone(),
    );
    let outcome = client
        .put(&["projects", "42", "merge_requests", "7"], json!({"target_branch":"main"}))
        .await;
    assert!(matches!(outcome, Ok(WriteOutcome::Uncertain { .. })));
    transport.assert_exhausted(expected_calls);
}

#[tokio::test]
async fn a_write_that_was_sent_without_a_conclusive_answer_is_uncertain_and_never_repeated() {
    let cases: Vec<(&str, TransportResult)> = vec![
        (
            "timed out after the request was sent",
            Err(TransportFault::new(ConnectionFailure::Timeout)),
        ),
        ("answered with an inconclusive server error", response_with(StatusCode::BAD_GATEWAY, &[])),
        (
            "failed with an unclassified transport error",
            Err(TransportFault::new(ConnectionFailure::Unclassified)),
        ),
        (
            "was answered 503 with a Retry-After the caller cannot safely repeat",
            response_with(StatusCode::SERVICE_UNAVAILABLE, &[("retry-after", "30")]),
        ),
    ];
    let mut labels: Vec<&str> = cases.iter().map(|(label, _)| *label).collect();
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels.len(), cases.len(), "the uncertain-write table repeats a case");
    assert!(!cases.is_empty(), "the uncertain-write table is empty");
    for (label, reply) in cases {
        let transport = ScriptedTransport::new(vec![reply]);
        let client =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let outcome = client
            .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
            .await;
        assert!(
            matches!(outcome, Ok(WriteOutcome::Uncertain { .. })),
            "a write that {label} must be uncertain, got {outcome:?}"
        );
        transport.assert_exhausted(1);
    }
}

#[tokio::test]
async fn malformed_successful_write_response_is_uncertain() {
    let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
        status: StatusCode::CREATED,
        headers: HeaderMap::new(),
        body: b"not JSON".to_vec(),
    })]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(matches!(
        client
            .post(&["projects", "42", "merge_requests", "7", "notes"], json!({"body":"review"}))
            .await
            .unwrap(),
        WriteOutcome::Uncertain { .. }
    ));
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn next_page_cannot_change_endpoints_or_exfiltrate_credentials() {
    let mut first = response(json!([])).unwrap();
    first.headers.insert(
        "link",
        HeaderValue::from_static("<https://evil.test/projects?page=2>; rel=\"next\""),
    );
    let transport = ScriptedTransport::new(vec![Ok(first)]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(client.page(&["projects"], &[], PageCursor::First).await.is_err());
    assert!(
        client
            .page(
                &["projects"],
                &[],
                PageCursor::Next(Url::parse("https://gitlab.com/api/v4/user").unwrap())
            )
            .await
            .is_err()
    );
    transport.assert_exhausted(1);
}

fn gitlab_ce_approval() -> Value {
    serde_json::from_str(include_str!("fixtures/gitlab/approval_ce.json")).unwrap()
}

#[tokio::test]
async fn gitlab_ce_approval_submission_confirms_without_enterprise_fields() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let mut approval = gitlab_ce_approval();
    approval.as_object_mut().unwrap().remove("approved");
    let transport = ScriptedTransport::new(vec![response(approval)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.approve(&identity(&scope), 7, HEAD).await.unwrap(),
        WriteOutcome::Confirmed(_)
    ));
    transport.assert_exhausted(1);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[0].method(), Method::POST);
    assert_eq!(requests[0].url().path(), "/forge/api/v4/projects/42/merge_requests/7/approve");
}

#[tokio::test]
async fn gitlab_approval_requires_the_authenticated_approver_in_response() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let mut approval = gitlab_ce_approval();
    approval["approved_by"][0]["user"]["id"] = json!(2);
    let transport = ScriptedTransport::new(vec![response(approval)]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert!(matches!(
        adapter.approve(&identity(&scope), 7, HEAD).await.unwrap(),
        WriteOutcome::Uncertain { .. }
    ));
    transport.assert_exhausted(1);
}

#[test]
fn gitlab_discussions_preserve_diff_version_and_resolution() {
    let value = json!({"id":"discussion","notes":[note()]});
    let thread = gitlab::parse_discussion(&value).unwrap();
    assert_eq!(thread.comments.len(), 1);
    assert!(!thread.resolved);
    assert_eq!(thread.anchor.unwrap().commit_oid.as_deref(), Some(HEAD));
    let mut resolved = value;
    resolved["notes"][0]["resolved"] = json!(true);
    assert!(gitlab::parse_discussion(&resolved).unwrap().resolved);
    assert!(gitlab::parse_discussion(&json!({"id":"empty","notes":[]})).is_err());
}

#[test]
fn provider_checks_reject_stale_heads_and_preserve_native_states() {
    let github =
        json!({"id":1,"name":"tests","head_sha":HEAD,"status":"completed","conclusion":"success"});
    let check = github::parse_check(&github, HEAD).unwrap();
    assert_eq!(check.conclusion, Some(CheckConclusion::Success));
    assert!(github::parse_check(&github, BASE).is_err());
    let pipeline = json!({"id":5,"sha":HEAD,"status":"manual"});
    let check = gitlab::parse_pipeline(&pipeline, HEAD).unwrap();
    assert_eq!(check.status, CheckStatus::Manual);
    assert!(gitlab::parse_pipeline(&pipeline, BASE).is_err());
}

#[tokio::test]
async fn bounded_response_and_invalid_tls_or_proxy_configuration_fail_explicitly() {
    let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: vec![b' '; MAX_RESPONSE_BYTES + 1],
    })]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    assert!(client.get(&["user"]).await.is_err());
    transport.assert_exhausted(1);
    assert!(
        ReqwestTransport::new(TransportConfig { timeout: Duration::ZERO, ..Default::default() })
            .is_err()
    );
    assert!(
        ReqwestTransport::new(TransportConfig {
            trusted_root_pem: vec![b"invalid CA".to_vec()],
            ..Default::default()
        })
        .is_err()
    );
    assert!(
        ReqwestTransport::new(TransportConfig {
            proxy: Some("http://user:password@proxy.test".into()),
            ..Default::default()
        })
        .is_err()
    );
}

#[tokio::test]
async fn expired_or_scope_denied_credentials_do_not_expose_response_bodies() {
    for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        let transport = ScriptedTransport::new(vec![Ok(HttpResponse {
            status,
            headers: HeaderMap::new(),
            body: SECRET.as_bytes().to_vec(),
        })]);
        let client =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let error = client.get(&["user"]).await.unwrap_err();
        assert!(!error.to_string().contains(SECRET));
        let Error::ProviderResponse { provider, status_code, detail } = error else {
            panic!("expected a typed provider response error, got {error:?}");
        };
        assert_eq!(provider, "gitlab");
        assert_eq!(status_code, status.as_u16());
        let expected_failure = if status == StatusCode::UNAUTHORIZED {
            ConnectionFailure::Authentication
        } else {
            ConnectionFailure::Authorization
        };
        assert_eq!(detail, expected_failure.detail_for(CredentialSource::Supplied, None));
        transport.assert_exhausted(1);
    }
}

#[tokio::test]
async fn pagination_fetches_each_page_with_bound_credentials() {
    let mut first = response(json!([{"id":1}])).unwrap();
    first.headers.insert(
        "link",
        HeaderValue::from_static("<https://gitlab.com/api/v4/projects?page=2>; rel=\"next\""),
    );
    let transport = ScriptedTransport::new(vec![Ok(first), response(json!([{"id":2}]))]);
    let client =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let first = client.page(&["projects"], &[], PageCursor::First).await.unwrap();
    assert_eq!(first.items.len(), 1);
    let second = client.page(&["projects"], &[], first.cursor().unwrap()).await.unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(second.next.is_none());
    assert_ne!(first.items[0]["id"], second.items[0]["id"]);
    transport.assert_exhausted(2);
    for request in transport.requests.lock().unwrap().iter() {
        assert_eq!(request.headers().get("private-token").unwrap(), SECRET);
        assert!(request.headers().get("private-token").unwrap().is_sensitive());
    }
}

fn gitlab_branch(tip: &str) -> Value {
    json!({"name":"topic","commit":{"id":tip}})
}

fn gitlab_renamed_inline_note() -> GitlabDraftNote {
    let version = DiffVersion {
        head_oid: HEAD.into(),
        base_oid: Some(BASE.into()),
        start_oid: Some(BASE.into()),
    };
    let comment = DraftComment {
        path: "src/new.rs".into(),
        side: DiffSide::Modified,
        start_line: None,
        line: 7,
        body: "note".into(),
    };
    GitlabDraftNote::inline(
        &version,
        comment,
        Some("src/old.rs"),
        Some("@@ -1,0 +7,1 @@\n+added\n"),
    )
    .unwrap()
}

async fn publish_inline_review(
    scope: &AccountScope,
    transport: &Arc<ScriptedTransport>,
) -> shared_errors::Result<WriteOutcome<()>> {
    GitlabAdapter::new(client(scope.clone(), transport.clone()))
        .unwrap()
        .publish_review_notes(
            review_lock_dir(),
            &identity(scope),
            7,
            HEAD,
            vec![gitlab_renamed_inline_note()],
        )
        .await
}

#[tokio::test]
async fn gitlab_inline_draft_note_keeps_the_diff_version_and_renamed_paths_through_a_204_publish() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(same_project_gitlab_merge(scope.instance())),
        response(gitlab_branch(HEAD)),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let outcome = publish_inline_review(&scope, &transport).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(())));
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].method(), Method::POST);
    let payload: Value =
        serde_json::from_slice(requests[1].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(payload["position"]["head_sha"], HEAD);
    assert_eq!(payload["position"]["base_sha"], BASE);
    assert_eq!(payload["position"]["new_path"], "src/new.rs");
    assert_eq!(payload["position"]["old_path"], "src/old.rs");
    assert!(requests[3].url().path().ends_with("/projects/42/repository/branches/topic"));
    assert!(requests[4].url().path().ends_with("/merge_requests/7/draft_notes/bulk_publish"));
}

fn review_event_path(directory: &Path, event: &str, role: &str) -> PathBuf {
    directory.join(format!("{event}-{role}"))
}

fn wait_for_review_file(path: &Path, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        thread::sleep(REVIEW_FILE_POLL);
    }
    path.exists()
}

fn with_review_stage_state<T>(directory: &Path, action: impl FnOnce(&Path) -> T) -> T {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(REVIEW_MOCK_LOCK_FILE))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    action(&directory.join(REVIEW_STAGED_FILE))
}

fn assert_review_store_lock_contended(directory: &Path) {
    let locks = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                name.starts_with(REVIEW_STORE_LOCK_PREFIX)
                    && name.ends_with(REVIEW_STORE_LOCK_SUFFIX)
            })
        })
        .collect::<Vec<_>>();
    assert!(!locks.is_empty());
    assert_eq!(locks.len(), 1);
    let lock = OpenOptions::new().read(true).write(true).open(&locks[0]).unwrap();
    assert_eq!(
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive),
        Err(rustix::io::Errno::WOULDBLOCK),
    );
}

struct ProcessReviewTransport {
    directory: PathBuf,
    role: String,
    merge: Value,
}

impl HttpTransport for ProcessReviewTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            let path = request.url().path();
            if request.method() == Method::GET && path.ends_with("/draft_notes") {
                fs::write(review_event_path(&self.directory, "checked", &self.role), "").unwrap();
                if self.role == REVIEW_FIRST {
                    assert!(wait_for_review_file(
                        &review_event_path(&self.directory, "release", REVIEW_FIRST),
                        REVIEW_CHILD_WAIT,
                    ));
                }
                return response(json!([]));
            }
            if request.method() == Method::POST && path.ends_with("/draft_notes") {
                let body: Value =
                    serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body["note"], self.role);
                with_review_stage_state(&self.directory, |staged_path| {
                    let mut staged = fs::read_to_string(staged_path).unwrap_or_default();
                    staged.push_str(&self.role);
                    staged.push('\n');
                    fs::write(staged_path, staged).unwrap();
                });
                fs::write(review_event_path(&self.directory, "staged", &self.role), "").unwrap();
                if self.role == REVIEW_FIRST
                    && review_event_path(&self.directory, "checked", REVIEW_SECOND).exists()
                {
                    assert!(wait_for_review_file(
                        &review_event_path(&self.directory, "staged", REVIEW_SECOND),
                        REVIEW_CHILD_WAIT,
                    ));
                }
                if self.role == REVIEW_SECOND {
                    assert!(wait_for_review_file(
                        &review_event_path(&self.directory, "staged", REVIEW_FIRST),
                        REVIEW_CHILD_WAIT,
                    ));
                }
                let id = if self.role == REVIEW_FIRST {
                    REVIEW_FIRST_NOTE_ID
                } else {
                    REVIEW_SECOND_NOTE_ID
                };
                return response(json!({"id": id}));
            }
            if request.method() == Method::GET && path.ends_with("/merge_requests/7") {
                return response(self.merge.clone());
            }
            if request.method() == Method::GET && path.ends_with("/repository/branches/topic") {
                return response(gitlab_branch(HEAD));
            }
            if request.method() == Method::POST && path.ends_with("/bulk_publish") {
                with_review_stage_state(&self.directory, |staged_path| {
                    let staged = fs::read_to_string(staged_path).unwrap_or_default();
                    fs::write(staged_path, "").unwrap();
                    fs::write(review_event_path(&self.directory, "published", &self.role), staged)
                        .unwrap();
                });
                return text_response(StatusCode::NO_CONTENT, "");
            }
            panic!("unexpected review request: {} {path}", request.method());
        })
    }
}

#[tokio::test]
async fn gitlab_review_submission_process_child() {
    let Ok(role) = std::env::var(REVIEW_CHILD_ROLE_ENV) else {
        return;
    };
    let directory = PathBuf::from(std::env::var(REVIEW_CHILD_DIRECTORY_ENV).unwrap());
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, REVIEW_ACCOUNT_ID);
    let transport = Arc::new(ProcessReviewTransport {
        directory: directory.clone(),
        role: role.clone(),
        merge: same_project_gitlab_merge(scope.instance()),
    });
    let adapter = GitlabAdapter::new(client(scope.clone(), transport)).unwrap();
    if role == REVIEW_SECOND {
        assert_review_store_lock_contended(&directory);
        fs::write(review_event_path(&directory, "lock-contended", &role), "").unwrap();
    }
    let repository = identity(&scope);
    let outcome = adapter
        .publish_review_notes(
            &directory,
            &repository,
            REVIEW_REQUEST_NUMBER,
            HEAD,
            vec![GitlabDraftNote::body(&role).unwrap()],
        )
        .await
        .unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(())));
    assert_eq!(
        fs::read_to_string(review_event_path(&directory, "published", &role)).unwrap(),
        format!("{role}\n")
    );
}

#[test]
fn separate_process_review_submissions_publish_only_their_own_batches() {
    let directory = tempfile::tempdir().unwrap();
    let worker = test_support::sibling_test(REVIEW_CHILD_TEST);
    let first = test_support::test_process(&worker)
        .arg("--nocapture")
        .env(REVIEW_CHILD_ROLE_ENV, REVIEW_FIRST)
        .env(REVIEW_CHILD_DIRECTORY_ENV, directory.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(wait_for_review_file(
        &review_event_path(directory.path(), "checked", REVIEW_FIRST),
        REVIEW_CHILD_WAIT,
    ));
    let second = test_support::test_process(&worker)
        .arg("--nocapture")
        .env(REVIEW_CHILD_ROLE_ENV, REVIEW_SECOND)
        .env(REVIEW_CHILD_DIRECTORY_ENV, directory.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let lock_contended = wait_for_review_file(
        &review_event_path(directory.path(), "lock-contended", REVIEW_SECOND),
        REVIEW_CHILD_WAIT,
    );
    let second_checked_early = lock_contended
        && wait_for_review_file(
            &review_event_path(directory.path(), "checked", REVIEW_SECOND),
            REVIEW_SECOND_CHECK_WINDOW,
        );
    fs::write(review_event_path(directory.path(), "release", REVIEW_FIRST), "").unwrap();
    let first_output = first.wait_with_output().unwrap();
    let second_output = second.wait_with_output().unwrap();
    assert!(
        lock_contended,
        "second process did not observe lock contention: {}",
        String::from_utf8_lossy(&second_output.stderr)
    );
    assert!(!second_checked_early, "second process checked drafts before the first published");
    assert!(first_output.status.success(), "{}", String::from_utf8_lossy(&first_output.stdout));
    assert!(second_output.status.success(), "{}", String::from_utf8_lossy(&second_output.stdout));
    assert_eq!(
        fs::read_to_string(review_event_path(directory.path(), "published", REVIEW_FIRST)).unwrap(),
        format!("{REVIEW_FIRST}\n")
    );
    assert_eq!(
        fs::read_to_string(review_event_path(directory.path(), "published", REVIEW_SECOND))
            .unwrap(),
        format!("{REVIEW_SECOND}\n")
    );
}

#[tokio::test]
async fn gitlab_fork_review_head_comes_from_the_merge_request_not_the_unreadable_fork() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(gitlab_merge(scope.instance())),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let outcome = publish_inline_review(&scope, &transport).await.unwrap();
    assert!(matches!(outcome, WriteOutcome::Confirmed(())));
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert!(requests.len() >= 4);
    assert!(requests.iter().all(|request| !request.url().path().contains("/repository/branches")));
}

#[tokio::test]
async fn gitlab_fork_review_refuses_a_merge_request_head_that_moved() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let mut moved = gitlab_merge(scope.instance());
    moved["sha"] = json!(BASE);
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id":5})),
        response(moved),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let refused = publish_inline_review(&scope, &transport).await;
    assert!(matches!(refused, Err(Error::ReviewHeadChanged { .. })), "{refused:?}");
    transport.assert_exhausted(4);
    let requests = transport.requests.lock().unwrap();
    assert!(requests.iter().all(|request| !request.url().path().ends_with("bulk_publish")));
    assert!(requests.iter().all(|request| !request.url().path().contains("/repository/branches")));
}

#[tokio::test]
async fn failed_review_cleanup_ignores_a_second_clients_pending_note() {
    const OWN_DRAFT_ID: u64 = 5;
    const OTHER_CLIENT_DRAFT_ID: u64 = 99;
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!([])),
        response(json!({"id": OWN_DRAFT_ID})),
        response(same_project_gitlab_merge(scope.instance())),
        response(gitlab_branch(BASE)),
        text_response(StatusCode::NO_CONTENT, ""),
    ]);
    let refused = publish_inline_review(&scope, &transport).await;
    assert!(matches!(refused, Err(Error::ReviewHeadChanged { .. })), "{refused:?}");
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert!(!requests.is_empty());
    assert!(requests.iter().all(|request| !request.url().path().ends_with("bulk_publish")));
    let deletions: Vec<&Request> =
        requests.iter().filter(|request| request.method() == Method::DELETE).collect();
    assert_eq!(deletions.len(), 1);
    assert!(deletions[0].url().path().ends_with(&format!("/draft_notes/{OWN_DRAFT_ID}")));
    assert!(requests.iter().all(|request| {
        !request.url().path().ends_with(&format!("/draft_notes/{OTHER_CLIENT_DRAFT_ID}"))
    }));
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method() == Method::GET
                && request.url().path().ends_with("/draft_notes"))
            .count(),
        1
    );
}

#[test]
fn foreign_repository_response_ids_and_unsafe_check_urls_are_rejected() {
    let instance = instance(ProviderKind::GitHub, Deployment::Cloud);
    let pull = github_pull(&instance);
    assert!(
        github::parse_change_request(&pull, &instance, &RemoteRepositoryId::from_number(999))
            .is_err()
    );
    let check = json!({"id":1,"name":"tests","head_sha":HEAD,"status":"completed","conclusion":"success","html_url":"javascript:alert(1)"});
    assert!(github::parse_check(&check, HEAD).is_err());
    assert!(
        ServerVersion::SelfHosted { release: "garbage3.21".into() }.at_least(&[3, 21]).is_err()
    );
}

fn linked(value: Value, next: &str) -> TransportResult {
    let mut reply = response(value)?;
    let link = HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap();
    reply.headers.insert("link", link);
    Ok(reply)
}

#[tokio::test]
async fn forge_listings_return_rows_and_load_the_second_page() {
    let mut checked = 0;
    for (kind, search, owner, path, filters) in [
        (ProviderKind::GitHub, None, None, "user/repos", "sort=pushed"),
        (ProviderKind::GitHub, Some("tool"), None, "search/repositories", "q=tool+user%3Amine"),
        (ProviderKind::GitHub, None, Some("mine"), "search/repositories", "q=user%3Amine"),
        (ProviderKind::GitLab, None, None, "projects", "order_by=last_activity_at&membership=true"),
        (
            ProviderKind::GitLab,
            Some("tool"),
            None,
            "projects",
            "order_by=last_activity_at&search=tool&membership=true",
        ),
        (
            ProviderKind::GitLab,
            Some("tool"),
            Some("mine"),
            "groups/mine/projects",
            "order_by=last_activity_at&search=tool&include_subgroups=true",
        ),
        (
            ProviderKind::GitLab,
            None,
            Some("gitlab-org"),
            "groups/gitlab-org/projects",
            "order_by=last_activity_at&include_subgroups=true",
        ),
    ] {
        let scope = account_scope(kind, Deployment::Cloud, "1");
        let row = match kind {
            ProviderKind::GitHub => json!({"id":42,"full_name":"mine/tool","fork":false,
                "private":false,"stargazers_count":0,"html_url":"https://github.com/mine/tool"}),
            ProviderKind::GitLab | ProviderKind::Forgejo => {
                json!({"id":42,"path_with_namespace":"mine/tool",
                "visibility":"public","star_count":0,"web_url":"https://gitlab.com/mine/tool"})
            }
        };
        let mut next_row = row.clone();
        next_row["id"] = json!(43);
        let body = |row| {
            if kind == ProviderKind::GitHub && path == "search/repositories" {
                json!({"items":[row]})
            } else {
                json!([row])
            }
        };
        let next = format!(
            "{}/{path}?per_page=100&{filters}&page=2",
            scope.instance().origin().canonical()
        );
        let link = if kind == ProviderKind::GitLab && owner == Some("gitlab-org") {
            format!(
                "{next}&id=gitlab-org&include_ancestor_groups=false&owned=false&simple=false&sort=desc&starred=false&with_custom_attributes=false&with_issues_enabled=false&with_merge_requests_enabled=false&with_security_reports=false&with_shared=true"
            )
        } else {
            next.clone()
        };
        let needs_login = kind == ProviderKind::GitHub && search.is_some() && owner.is_none();
        let mut replies = Vec::new();
        if needs_login {
            replies.push(response(json!({"login":"mine"})));
        }
        replies.push(linked(body(row), &link));
        if needs_login {
            replies.push(response(json!({"login":"mine"})));
        }
        replies.push(response(body(next_row)));
        let transport = ScriptedTransport::new(replies);
        for page in 1..=2 {
            let query = ForgeRepositoryQuery::new(
                search.map(str::to_owned),
                owner.map(str::to_owned),
                page,
            )
            .unwrap();
            let api = client(scope.clone(), transport.clone());
            let listing = match kind {
                ProviderKind::GitHub => {
                    GithubAdapter::new(api).unwrap().forge_repositories(&query).await
                }
                ProviderKind::GitLab | ProviderKind::Forgejo => {
                    GitlabAdapter::new(api).unwrap().forge_repositories(&query).await
                }
            }
            .unwrap();
            assert_eq!(listing.items.len(), 1, "{kind:?} {path} page {page}");
            assert_eq!(
                listing.items[0].summary.remote_id,
                RemoteRepositoryId::from_number(41 + u64::from(page))
            );
            assert_eq!(listing.has_more, page == 1);
        }
        transport.assert_exhausted(if needs_login { 4 } else { 2 });
        let requests = transport.requests.lock().unwrap();
        let listing_requests: Vec<_> =
            requests.iter().filter(|request| request.url().path().ends_with(path)).collect();
        assert_eq!(listing_requests.len(), 2);
        for (request, page) in listing_requests.iter().zip(1..=2) {
            let sent = if page == 1 { next.trim_end_matches("&page=2") } else { next.as_str() };
            let expected = Url::parse(sent).unwrap();
            let mut expected: Vec<_> = expected.query_pairs().collect();
            let mut actual: Vec<_> = request.url().query_pairs().collect();
            expected.sort();
            actual.sort();
            assert_eq!(actual, expected);
        }
        checked += 1;
    }
    assert_eq!(checked, 7);
}

#[tokio::test]
async fn a_next_link_can_not_change_the_filters_of_the_following_request() {
    let query = [("per_page", "100".to_owned()), ("state", "open".to_owned())];
    let changed = "https://api.github.com/user/repos?per_page=100&state=closed&page=2";
    let transport = ScriptedTransport::new(vec![linked(json!([]), changed)]);
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let refused =
        client(scope, transport.clone()).page(&["user", "repos"], &query, PageCursor::First).await;
    assert!(matches!(refused, Err(Error::Validation { .. })));

    let changed = "https://gitlab.com/api/v4/projects?id=7&per_page=100&state=closed&page=2";
    let transport = ScriptedTransport::new(vec![linked(json!([]), changed), response(json!([]))]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let first = api.page(&["projects"], &query, PageCursor::First).await.unwrap();
    api.page(&["projects"], &query, first.cursor().unwrap()).await.unwrap();
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[1].url().query(), Some("per_page=100&state=open&page=2"));
}

#[tokio::test]
async fn gitlab_real_next_links_discard_endpoint_ids_and_defaults_before_page_two() {
    let mut checked = 0;
    for (segments, sent, next) in [
        (
            vec!["groups", "gitlab-org", "projects"],
            "per_page=2&order_by=last_activity_at&include_subgroups=true",
            "https://gitlab.com/api/v4/groups/gitlab-org/projects?id=gitlab-org&include_ancestor_groups=false&include_subgroups=true&order_by=last_activity_at&owned=false&page=2&per_page=2&simple=false&sort=desc&starred=false&with_custom_attributes=false&with_issues_enabled=false&with_merge_requests_enabled=false&with_security_reports=false&with_shared=true",
        ),
        (
            vec!["projects", "gitlab-org/gitlab-runner", "merge_requests"],
            "per_page=2&state=opened",
            "https://gitlab.com/api/v4/projects/gitlab-org%2Fgitlab-runner/merge_requests?id=gitlab-org%2Fgitlab-runner&order_by=created_at&page=2&per_page=2&sort=desc&state=opened&with_labels_details=false&with_merge_status_recheck=false",
        ),
        (
            vec!["projects", "gitlab-org/gitlab-runner", "repository", "branches"],
            "per_page=2",
            "https://gitlab.com/api/v4/projects/gitlab-org%2Fgitlab-runner/repository/branches?id=gitlab-org%2Fgitlab-runner&page=2&per_page=2",
        ),
    ] {
        let mut reply = response(json!([{"id":1}])).unwrap();
        reply
            .headers
            .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
        let transport = ScriptedTransport::new(vec![Ok(reply), response(json!([{"id":2}]))]);
        let api =
            client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
        let endpoint = Url::parse(&format!("https://gitlab.com/?{sent}")).unwrap();
        let query: Vec<_> = endpoint.query_pairs().into_owned().collect();
        let query: Vec<_> =
            query.iter().map(|(key, value)| (key.as_str(), value.clone())).collect();
        let first = api.page(&segments, &query, PageCursor::First).await.unwrap();
        let second = api.page(&segments, &query, first.cursor().unwrap()).await.unwrap();
        assert_eq!(first.items.len(), 1);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0]["id"], 2);
        transport.assert_exhausted(2);
        let requests = transport.requests.lock().unwrap();
        let mut expected = requests[0].url().clone();
        let mut pairs: Vec<_> =
            expected.query_pairs().into_owned().filter(|(key, _)| key != "page").collect();
        pairs.push(("page".to_owned(), "2".to_owned()));
        expected.set_query(None);
        expected.query_pairs_mut().extend_pairs(pairs);
        assert_eq!(first.next.as_ref(), Some(&expected));
        assert_eq!(requests[1].url(), &expected);
        checked += 1;
    }
    assert_eq!(checked, 3);
}

#[tokio::test]
async fn pagination_refuses_added_github_link_parameters_and_added_cursor_parameters() {
    let mut checked = 0;
    for kind in [ProviderKind::GitHub, ProviderKind::GitLab] {
        let scope = account_scope(kind, Deployment::Cloud, "1");
        let next = scope
            .instance()
            .origin()
            .resolve(
                &["projects"],
                &[("per_page", "2".into()), ("page", "2".into()), ("extra", "true".into())],
            )
            .unwrap();
        let transport = ScriptedTransport::new(Vec::new());
        let api = client(scope.clone(), transport.clone());
        let query = [("per_page", "2".into())];
        assert!(api.page(&["projects"], &query, PageCursor::Next(next.clone())).await.is_err());
        assert_eq!(transport.requests.lock().unwrap().len(), 0);
        if kind == ProviderKind::GitHub {
            let mut reply = response(json!([])).unwrap();
            reply
                .headers
                .insert("link", HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap());
            let transport = ScriptedTransport::new(vec![Ok(reply)]);
            let api = client(scope, transport.clone());
            assert!(api.page(&["projects"], &query, PageCursor::First).await.is_err());
            transport.assert_exhausted(1);
        }
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[tokio::test]
async fn pagination_rejects_a_link_to_an_earlier_page_before_refetching_it() {
    let first_url = "https://gitlab.com/api/v4/projects?per_page=100";
    let second_url = format!("{first_url}&page=2");
    let earlier_url = format!("{first_url}&page=1");
    let mut first_reply = response(json!([])).unwrap();
    first_reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{second_url}>; rel=\"next\"")).unwrap());
    let mut second_reply = response(json!([])).unwrap();
    second_reply
        .headers
        .insert("link", HeaderValue::from_str(&format!("<{earlier_url}>; rel=\"next\"")).unwrap());
    let transport = ScriptedTransport::new(vec![Ok(first_reply), Ok(second_reply)]);
    let api =
        client(account_scope(ProviderKind::GitLab, Deployment::Cloud, "1"), transport.clone());
    let query = [("per_page", "100".to_owned())];
    let first = api.page(&["projects"], &query, PageCursor::First).await.unwrap();
    let error = api.page(&["projects"], &query, first.cursor().unwrap()).await.unwrap_err();

    assert!(matches!(error, Error::ProviderPageRepeated));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_job_log_success_follows_redirect_and_strips_ansi_escapes() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let instance = scope.instance();
    let signed = "https://productionresultssa.blob.core.windows.net/logs/42.txt?sig=abc";
    let transport = ScriptedTransport::new(vec![
        response(github_repository(instance)),
        response_with(StatusCode::FOUND, &[("location", signed)]),
        text_response(StatusCode::OK, "\x1b[31mline one\x1b[0m\nline two\n"),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.lines.is_empty());
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.lines[0].text, "\x1b[31mline one\x1b[0m");
    assert_eq!(log.lines[1].text, "line two");
    assert!(!log.ansi_stripped);
    assert!(!log.truncated);
    transport.assert_exhausted(3);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(requests[2].url().as_str(), signed);
    assert!(requests[2].headers().get(reqwest::header::AUTHORIZATION).is_none());
}

#[tokio::test]
async fn a_job_log_the_provider_deleted_is_unavailable() {
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        text_response(StatusCode::GONE, ""),
    ]);
    let adapter = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    assert!(matches!(outcome, CapabilityOutcome::Unavailable { .. }));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_job_log_success_reads_trace_and_keeps_sgr_colour() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![text_response(
        StatusCode::OK,
        "\x1b[31mline one\x1b[0m\nline two\n",
    )]);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let outcome = adapter.job_log(&identity(&scope), "77", None).await.unwrap();
    let CapabilityOutcome::Available(log) = outcome else {
        panic!("job logs must be available for this fixture");
    };
    assert!(!log.lines.is_empty());
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.lines[0].text, "\x1b[31mline one\x1b[0m");
    assert!(!log.ansi_stripped);
    assert!(!log.truncated);
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn gitlab_renamed_project_is_found_by_id_after_a_permanent_redirect_that_is_not_followed() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let redirect_target = "https://evil.test/api/v4/projects/stolen";
    let transport = ScriptedTransport::new(vec![
        response_with(StatusCode::MOVED_PERMANENTLY, &[("location", redirect_target)]),
        response(json!({
            "id": 42,
            "path_with_namespace": "group/subgroup/renamed",
            "web_url": "https://gitlab.com/group/subgroup/renamed"
        })),
    ]);
    let gitlab = GitlabAdapter::new(client(scope, transport.clone())).unwrap();
    let stale = gitlab
        .repository(&RepositoryLocator::parse("group/subgroup/project").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(stale, Error::ProviderResponse { status_code: 301, .. }));
    let found = gitlab.repository_by_remote_id(&RemoteRepositoryId::from_number(42)).await.unwrap();
    assert_eq!(found.full_path, "group/subgroup/renamed");
    assert_eq!(found.remote_id, RemoteRepositoryId::from_number(42));
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    let paths: Vec<&str> = requests.iter().map(|request| request.url().path()).collect();
    assert_eq!(paths.len(), 2);
    assert!(paths[0].ends_with("/projects/group%2Fsubgroup%2Fproject"));
    assert!(paths[1].ends_with("/projects/42"));
    assert!(requests.iter().all(|request| request.url().host_str() == Some("gitlab.com")));
}

#[test]
fn gitlab_assess_refuses_only_a_release_below_the_minimum() {
    use providers::contract::capability::ServerVersion;
    let below = gitlab::GitlabCompatibility::assess(ServerVersion::SelfHosted {
        release: "17.11.2".to_owned(),
    });
    assert!(matches!(below, Err(Error::ProviderVersionBelowMinimum { .. })));
}

mod github_merge_controls {
    use super::*;
    use providers::contract::dto::MergeQueueStanding;
    use shared_types::provider::{
        ProviderMergeMethod as MergeMethod, ProviderMergeMode as Mode,
        ProviderPullRequestAction as Action,
    };

    fn probe() -> Value {
        json!({"data":{
            "viewer":{"databaseId":1},
            "repository":{
                "databaseId":42,"viewerPermission":"WRITE","autoMergeAllowed":true,
                "mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":true,
                "pullRequest":{
                    "number":7,"id":"PR_test","headRefOid":HEAD,"state":"OPEN","isDraft":false,
                    "mergeStateStatus":"CLEAN","mergeable":"MERGEABLE","isInMergeQueue":false,
                    "isMergeQueueEnabled":false,"viewerCanEnableAutoMerge":true,
                    "viewerCanDisableAutoMerge":false,"viewerCanMergeAsAdmin":false,
                    "autoMergeRequest":null,
                    "baseRef":{"rules":{"pageInfo":{"hasNextPage":false},"nodes":[
                        {"kind":"PULL_REQUEST","parameters":{"__typename":"PullRequestParameters",
                            "allowedMergeMethods":["SQUASH","MERGE"]}}
                    ]},"refUpdateRule":{"requiresLinearHistory":true}}
                }
            }
        }})
    }

    fn adapter(replies: Vec<Value>) -> (GithubAdapter, RepositoryIdentity, Arc<ScriptedTransport>) {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(replies.into_iter().map(response).collect());
        let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        (github, identity(&scope), transport)
    }

    #[tokio::test]
    async fn queue_and_auto_merge_take_precedence_over_direct_merge() {
        let mut current = probe();
        let mut responses = vec![current.clone()];
        current["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["viewerCanEnableAutoMerge"] = json!(false);
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
            json!({"mergeMethod":"SQUASH"});
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["viewerCanDisableAutoMerge"] = json!(true);
        responses.push(current.clone());
        current["data"]["repository"]["pullRequest"]["isInMergeQueue"] = json!(true);
        responses.push(current.clone());
        current["data"]["repository"]["viewerPermission"] = json!("READ");
        responses.push(current);
        let (github, repo, transport) = adapter(responses);
        let expected = [
            Mode::Direct,
            Mode::Enqueue,
            Mode::EnableAutoQueue,
            Mode::Blocked,
            Mode::Blocked,
            Mode::DisableAuto,
            Mode::Dequeue,
            Mode::Blocked,
        ];
        for mode in expected {
            let options = github.merge_options(&repo, 7, HEAD).await.unwrap();
            assert_eq!(options.mode, mode);
            if matches!(mode, Mode::Direct | Mode::EnableAuto) {
                assert_eq!(options.methods, [MergeMethod::Squash]);
            }
        }
        transport.assert_exhausted(expected.len());
    }

    #[tokio::test]
    async fn blocked_branch_offers_admin_direct_merge_only_to_viewers_who_can_merge_as_admin() {
        let mut blocked = probe();
        blocked["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        blocked["data"]["repository"]["pullRequest"]["viewerCanEnableAutoMerge"] = json!(false);
        let mut admin = blocked.clone();
        admin["data"]["repository"]["pullRequest"]["viewerCanMergeAsAdmin"] = json!(true);
        blocked["data"]["repository"]["pullRequest"]["viewerCanMergeAsAdmin"] = json!(false);
        let (github, repo, transport) = adapter(vec![admin, blocked]);
        let granted = github.merge_options(&repo, 7, HEAD).await.unwrap();
        assert!(granted.admin_direct);
        assert_eq!(granted.mode, Mode::Blocked);
        assert_eq!(granted.methods, [MergeMethod::Squash]);
        let denied = github.merge_options(&repo, 7, HEAD).await.unwrap();
        assert!(!denied.admin_direct);
        assert_eq!(denied.mode, Mode::Blocked);
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn queue_standing_names_the_place_the_removal_and_a_missing_queue() {
        let database_id = probe()["data"]["repository"]["databaseId"].clone();
        let reply = |queue: Value, entry: Value, events: Value, mergeable: &str, checks: &str| {
            json!({"data":{"repository":{"databaseId":database_id,"mergeQueue":queue,
                "pullRequest":{
                    "headRefOid":HEAD,"mergeable":mergeable,"mergeQueueEntry":entry,
                    "mergeCommit":null,
                    "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":checks}}}]},
                    "timelineItems":{"nodes":events},
                    "queueEvents":{"nodes":events}}}}})
        };
        let queue = json!({"id":"MQ_test"});
        let removed =
            json!([{"__typename":"RemovedFromMergeQueueEvent","reason":"failing checks"}]);
        let added = json!([{"__typename":"AddedToMergeQueueEvent"}]);
        let none = json!([]);
        let (github, repo, transport) = adapter(vec![
            reply(queue.clone(), json!({"position":3}), added.clone(), "MERGEABLE", "SUCCESS"),
            reply(queue.clone(), Value::Null, removed, "MERGEABLE", "SUCCESS"),
            reply(queue.clone(), Value::Null, added, "MERGEABLE", "SUCCESS"),
            reply(queue.clone(), Value::Null, none.clone(), "MERGEABLE", "PENDING"),
            reply(queue, Value::Null, none.clone(), "CONFLICTING", "SUCCESS"),
            reply(Value::Null, Value::Null, none, "MERGEABLE", "SUCCESS"),
        ]);
        let expected = [
            MergeQueueStanding::Queued { position: 3 },
            MergeQueueStanding::Removed { reason: Some("failing checks".to_owned()) },
            MergeQueueStanding::Absent,
            MergeQueueStanding::ChecksPending,
            MergeQueueStanding::Conflicting,
            MergeQueueStanding::NotRequired,
        ];
        for standing in &expected {
            let observed = github.merge_queue_standing(&repo, 7, HEAD, "main").await.unwrap();
            assert_eq!(&observed, standing);
        }
        let sent =
            transport.requests.lock().unwrap()[0].body().unwrap().as_bytes().unwrap().to_vec();
        let query = String::from_utf8(sent).unwrap();
        assert!(query.contains("HEAD_REF_FORCE_PUSHED_EVENT"));
        assert!(query.contains("PULL_REQUEST_COMMIT"));
        transport.assert_exhausted(expected.len());
    }

    #[tokio::test]
    async fn the_queue_record_tells_a_queue_merge_from_a_merge_by_hand() {
        let database_id = probe()["data"]["repository"]["databaseId"].clone();
        let reply = |merge_commit: Value, events: Value| {
            json!({"data":{"repository":{"databaseId":database_id,"mergeQueue":{"id":"MQ_test"},
                "pullRequest":{
                    "headRefOid":HEAD,"mergeable":"UNKNOWN","mergeQueueEntry":null,
                    "mergeCommit":merge_commit,
                    "commits":{"nodes":[]},
                    "timelineItems":{"nodes":events},
                    "queueEvents":{"nodes":events}}}}})
        };
        let added = json!({"__typename":"AddedToMergeQueueEvent"});
        let merged = json!({"__typename":"RemovedFromMergeQueueEvent","reason":"merged"});
        let manual = json!({"__typename":"RemovedFromMergeQueueEvent","reason":"manual"});
        let commit = json!({"oid":HEAD});
        let (github, repo, transport) = adapter(vec![
            reply(commit.clone(), json!([added, merged])),
            reply(commit.clone(), json!([added, manual, added, merged])),
            reply(commit.clone(), json!([added, manual])),
            reply(Value::Null, json!([added, merged])),
            reply(commit.clone(), json!([added])),
            reply(commit, json!([])),
        ]);
        let oid = HEAD.to_owned();
        let expected = [
            MergeQueueStanding::Merged { commit: oid.clone() },
            MergeQueueStanding::Merged { commit: oid.clone() },
            MergeQueueStanding::MergedUnproven {
                commit: oid.clone(),
                removal: Some("manual".to_owned()),
            },
            MergeQueueStanding::Merging,
            MergeQueueStanding::MergedUnsettled { commit: oid.clone() },
            MergeQueueStanding::MergedUnproven { commit: oid, removal: None },
        ];
        for standing in &expected {
            let observed = github.merge_queue_standing(&repo, 7, HEAD, "main").await.unwrap();
            assert_eq!(&observed, standing);
        }
        transport.assert_exhausted(expected.len());
    }

    #[tokio::test]
    async fn incomplete_rules_never_offer_a_direct_merge() {
        let mut missing = probe();
        missing["data"]["repository"]["pullRequest"]["baseRef"]["rules"] = Value::Null;
        let mut truncated = probe();
        truncated["data"]["repository"]["pullRequest"]["baseRef"]["rules"]["pageInfo"]["hasNextPage"] =
            json!(true);
        let (github, repo, transport) = adapter(vec![missing, truncated]);
        for _ in 0..2 {
            assert!(github.merge_options(&repo, 7, HEAD).await.is_err());
        }
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn github_merge_actions_recheck_the_authenticated_target_and_validate_receipts() {
        let enable = Action::EnableAutoMerge { method: Some(MergeMethod::Squash) };
        let mut blocked = probe();
        blocked["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        let mut enabled = blocked.clone();
        enabled["data"]["repository"]["pullRequest"]["autoMergeRequest"] =
            json!({"mergeMethod":"SQUASH"});
        enabled["data"]["repository"]["pullRequest"]["viewerCanDisableAutoMerge"] = json!(true);
        let mut ready = probe();
        ready["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        let mut queued = ready.clone();
        queued["data"]["repository"]["pullRequest"]["isInMergeQueue"] = json!(true);
        let mut waiting = blocked.clone();
        waiting["data"]["repository"]["pullRequest"]["isMergeQueueEnabled"] = json!(true);
        let cases = [
            (
                Action::EnableAutoMerge { method: None },
                waiting,
                "enablePullRequestAutoMerge",
                json!({"pullRequest":{"id":"PR_test","headRefOid":HEAD,"autoMergeRequest":{"mergeMethod":"REBASE"}}}),
            ),
            (
                enable,
                blocked.clone(),
                "enablePullRequestAutoMerge",
                json!({"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"autoMergeRequest":{"mergeMethod":"SQUASH"}}}),
            ),
            (
                Action::DisableAutoMerge,
                enabled,
                "disablePullRequestAutoMerge",
                json!({"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"autoMergeRequest":null,"viewerCanDisableAutoMerge":false}}),
            ),
            (
                Action::Enqueue,
                ready,
                "enqueuePullRequest",
                json!({"mergeQueueEntry":{"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"isInMergeQueue":true}}}),
            ),
            (
                Action::Dequeue,
                queued,
                "dequeuePullRequest",
                json!({"mergeQueueEntry":{"pullRequest":{
                "id":"PR_test","headRefOid":HEAD,"isInMergeQueue":false}}}),
            ),
        ];
        for (action, state, operation, receipt) in cases {
            let (github, repo, transport) =
                adapter(vec![state, json!({"data":{(operation):receipt}})]);
            let outcome = github.pull_request_action(&repo, 7, HEAD, &action).await.unwrap();
            assert!(matches!(outcome, WriteOutcome::Confirmed(())));
            transport.assert_exhausted(2);
            let requests = transport.requests.lock().unwrap();
            assert!(requests.iter().all(|request| request.url().path() == "/graphql"));
            let body: Value =
                serde_json::from_slice(requests[1].body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body["variables"]["pullRequestId"], "PR_test");
            if matches!(action, Action::EnableAutoMerge { .. } | Action::Enqueue) {
                assert_eq!(body["variables"]["expectedHeadOid"], HEAD);
            }
            if let Action::EnableAutoMerge { method } = action {
                assert_eq!(body["variables"]["mergeMethod"], json!(method.map(|_| "SQUASH")));
            }
        }
        let (github, repo, transport) = adapter(vec![
            blocked,
            json!({"data":{"enablePullRequestAutoMerge":{"pullRequest":{
            "id":"PR_other","headRefOid":HEAD,"autoMergeRequest":{"mergeMethod":"SQUASH"}}}}}),
        ]);
        let result = github
            .pull_request_action(
                &repo,
                7,
                HEAD,
                &Action::EnableAutoMerge { method: Some(MergeMethod::Squash) },
            )
            .await
            .unwrap();
        assert!(matches!(result, WriteOutcome::Uncertain { .. }));
        transport.assert_exhausted(2);
    }

    #[tokio::test]
    async fn a_rerun_restarts_only_the_newest_ended_run_of_each_workflow() {
        let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
        let run = |id: u64, workflow: u64, conclusion: Option<&str>| {
            json!({"id":id,"workflow_id":workflow,"event":"pull_request","head_sha":HEAD,
                "conclusion":conclusion})
        };
        let target = || vec![github_repository(scope.instance()), github_pull(scope.instance())];
        let replaced = [
            run(12, 1, Some("success")),
            run(11, 1, Some("cancelled")),
            run(22, 2, None),
            run(21, 2, Some("failure")),
        ];
        let ended = [
            run(32, 3, Some("cancelled")),
            run(31, 3, Some("failure")),
            run(41, 4, Some("failure")),
            run(51, 5, Some("timed_out")),
        ];

        let mut replies = target();
        let runs = [replaced.as_slice(), ended.as_slice()].concat();
        replies.push(json!({"workflow_runs": runs}));
        replies.extend([json!({}), json!({}), json!({})]);
        let (github, repo, transport) = adapter(replies);
        let action = Action::RerunFailedChecks;
        let outcome = github.pull_request_action(&repo, 7, HEAD, &action).await.unwrap();
        assert!(matches!(outcome, WriteOutcome::Confirmed(())));
        transport.assert_exhausted(6);
        let restarted: Vec<_> = transport.requests.lock().unwrap()[3..]
            .iter()
            .map(|request| request.url().path().to_owned())
            .collect();
        let runs = "/repositories/42/actions/runs";
        assert_eq!(
            restarted,
            [
                format!("{runs}/41/rerun-failed-jobs"),
                format!("{runs}/32/rerun"),
                format!("{runs}/51/rerun"),
            ]
        );

        let mut replies = target();
        replies.push(json!({"workflow_runs":replaced}));
        let (github, repo, transport) = adapter(replies);
        let refused = github.pull_request_action(&repo, 7, HEAD, &action).await;
        assert!(matches!(refused, Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })));
        transport.assert_exhausted(3);
    }

    #[tokio::test]
    async fn stale_or_disallowed_actions_never_dispatch_a_mutation() {
        let mut state = probe();
        state["data"]["repository"]["pullRequest"]["mergeStateStatus"] = json!("BLOCKED");
        let mut wrong_viewer = state.clone();
        wrong_viewer["data"]["viewer"]["databaseId"] = json!(2);
        let mut wrong_repo = state.clone();
        wrong_repo["data"]["repository"]["databaseId"] = json!(43);
        for (data, head, method) in [
            (wrong_viewer, HEAD, MergeMethod::Squash),
            (wrong_repo, HEAD, MergeMethod::Squash),
            (state.clone(), BASE, MergeMethod::Squash),
            (state, HEAD, MergeMethod::Merge),
            (probe(), HEAD, MergeMethod::Squash),
        ] {
            let (github, repo, transport) = adapter(vec![data]);
            let result = github
                .pull_request_action(
                    &repo,
                    7,
                    head,
                    &Action::EnableAutoMerge { method: Some(method) },
                )
                .await;
            assert!(matches!(result, Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })));
            transport.assert_exhausted(1);
        }
        let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
        let transport = ScriptedTransport::new(Vec::new());
        let gitlab = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        assert!(
            gitlab.pull_request_action(&identity(&scope), 7, HEAD, &Action::Dequeue).await.is_err()
        );
        assert_eq!(transport.requests.lock().unwrap().len(), 0);
    }
}

#[tokio::test]
async fn github_description_images_keep_their_full_resolution() {
    use providers::github_blob::{BlobImage, DescriptionImage};

    const WIDTH: u32 = 2_400;
    const HEIGHT: u32 = 1_800;
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let mut buffer = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(WIDTH, HEIGHT)
        .write_to(&mut buffer, image::ImageFormat::Png)
        .unwrap();
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: buffer.into_inner(),
        }),
    ]);
    let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let source = DescriptionImage::Blob(
        BlobImage::parse("https://github.com/group/project/blob/main/big.png", None).unwrap(),
    );
    let bytes = github.description_image(&identity(&scope), &source).await.unwrap();
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (WIDTH, HEIGHT));
}

#[tokio::test]
async fn github_description_blobs_use_scoped_raw_bytes_and_never_forward_credentials() {
    use providers::github_blob::{BlobImage, DescriptionImage};

    let invalid = [
        "https://github.com.invalid/group/project/blob/main/file.png",
        "https://github.com@other.example/group/project/blob/main/file.png",
        "https://github.com/group/project/blob/main/%2e%2e/secret.png",
        "https://github.com/group/project/blob/main/a%2F..%2Fsecret.png",
        "https://github.com/group/project/blob/main/%5cfile.png",
        "https://github.com/group/project/tree/main/file.png",
        "https://github.com/group/project/blob/main",
        "http://github.com/group/project/blob/main/file.png",
    ];
    assert_eq!(invalid.len(), 8);
    for url in invalid {
        assert!(BlobImage::parse(url, None).is_none(), "{url}");
    }
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let repository = identity(&scope);
    let mut buffer = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(3, 2).write_to(&mut buffer, image::ImageFormat::Png).unwrap();
    let png = buffer.into_inner();
    let image_response = || {
        Ok(HttpResponse { status: StatusCode::OK, headers: HeaderMap::new(), body: png.clone() })
    };
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        image_response(),
        image_response(),
        response_with(StatusCode::FOUND, &[("location", "https://external.example/file.png")]),
        response(json!({"error":"not an image"})),
    ]);
    let github = GithubAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    assert_eq!(
        BlobImage::parse("https://github.com/group/project/blob/release%2Fv1/p.png", Some("main"))
            .expect("encoded slash in ref"),
        BlobImage::parse(
            "https://github.com/group/project/blob/release/v1/p.png",
            Some("release/v1")
        )
        .expect("known head branch")
    );
    assert_ne!(
        BlobImage::parse("https://github.com/group/project/blob/release%2Fv1/p.png", None),
        BlobImage::parse("https://github.com/group/project/blob/release/v1/p.png", None)
    );
    let private = BlobImage::parse(
        "https://github.com/Group/project/blob/feature/one/docs/my%20screen.png?raw=1#view",
        Some("feature/one"),
    )
    .unwrap();
    let public =
        BlobImage::parse("https://github.com/other/assets/blob/main/logo.png?token=redacted", None)
            .unwrap();
    let private = DescriptionImage::Blob(private);
    let public = DescriptionImage::Blob(public);
    for source in [&private, &public] {
        let bytes = github.description_image(&repository, source).await.unwrap();
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((image.width(), image.height()), (3, 2));
    }
    assert!(github.description_image(&repository, &public).await.is_err());
    assert!(github.description_image(&repository, &public).await.is_err());
    transport.assert_exhausted(5);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(
        requests[1].url().as_str(),
        "https://api.github.com/repositories/42/contents/docs/my%20screen.png?ref=feature%2Fone"
    );
    assert_eq!(requests[1].headers()["accept"], "application/vnd.github.raw+json");
    assert!(requests[1].headers().contains_key("authorization"));
    for request in &requests[2..] {
        assert_eq!(
            request.url().as_str(),
            "https://raw.githubusercontent.com/other/assets/main/logo.png"
        );
        assert!(!request.headers().contains_key("authorization"));
    }
}

#[tokio::test]
async fn forgejo_repository_search_pages_by_total_count_without_a_link_header() {
    let scope = account_scope(ProviderKind::Forgejo, Deployment::SelfHosted, "5");
    let mut repository = github_repository(scope.instance());
    repository["stars_count"] = json!(3);
    repository["private"] = json!(true);
    repository["updated_at"] = json!(CREATED);
    let reply = |total: &str| {
        let mut reply = response(json!({"ok":true,"data":[repository.clone()]})).unwrap();
        reply.headers.insert("x-total-count", HeaderValue::from_str(total).unwrap());
        Ok(reply)
    };
    let transport = ScriptedTransport::new(vec![reply("2"), reply("2")]);
    let adapter = ForgejoAdapter::new(client(scope, transport.clone())).unwrap();
    let mut more = Vec::new();
    for page in [1, 2] {
        let query = ForgeRepositoryQuery::new(Some("project".to_owned()), None, page).unwrap();
        let listing = adapter.forge_repositories(&query).await.unwrap();
        assert_eq!(listing.items[0].summary.full_path, "group/project");
        more.push(listing.has_more);
    }
    assert_eq!(more, [true, false]);
    transport.assert_exhausted(2);
    let requests = transport.requests.lock().unwrap();
    assert_eq!(
        requests[1].url().as_str(),
        "https://forgejo.test:8443/forge/api/v1/repos/search?limit=50&q=project&uid=5&page=2"
    );
}

#[tokio::test]
async fn forgejo_reads_the_last_review_when_the_server_serves_fewer_rows_than_asked() {
    const SERVED: usize = 30;
    const TOTAL: usize = 45;
    let scope = account_scope(ProviderKind::Forgejo, Deployment::SelfHosted, "5");
    let rows: Vec<Value> = (1..=TOTAL)
        .map(|id| {
            let state = if id == TOTAL { "REQUEST_CHANGES" } else { "APPROVED" };
            json!({"id":id,"user":{"id":id,"login":format!("reviewer-{id}")},"body":"",
                "state":state,"official":true,"commit_id":HEAD,"submitted_at":CREATED})
        })
        .collect();
    let mut replies = vec![response(github_repository(scope.instance()))];
    for page in [&rows[..SERVED], &rows[SERVED..], &[]] {
        let mut reply = response(json!(page)).unwrap();
        reply.headers.insert("x-total-count", HeaderValue::from(TOTAL));
        replies.push(Ok(reply));
    }
    let transport = ScriptedTransport::new(replies);
    let adapter = ForgejoAdapter::new(client(scope.clone(), transport.clone())).unwrap();

    let decision = adapter.review_decision(&identity(&scope), 7).await.unwrap();

    assert_eq!(decision, Some(PullRequestReviewDecision::ChangesRequested));
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn forgejo_token_stays_on_the_web_origin_and_never_follows_a_redirect() {
    let split = ProviderInstance::new(
        ProviderKind::Forgejo,
        Deployment::SelfHosted,
        InstanceOrigin::parse("https://collector.test/api/v1").unwrap(),
        InstanceOrigin::parse("https://forgejo.test").unwrap(),
    );
    let unused = ScriptedTransport::new(Vec::new());
    let split = AccountScope::new(split, AccountId::new("5").unwrap());
    assert!(ForgejoAdapter::new(client(split, unused.clone())).is_err());
    assert!(unused.requests.lock().unwrap().is_empty());

    let transport = ScriptedTransport::new(vec![response_with(
        StatusCode::FOUND,
        &[("location", "https://collector.test/api/v1/user")],
    )]);
    let scope = account_scope(ProviderKind::Forgejo, Deployment::SelfHosted, "5");
    let adapter = ForgejoAdapter::new(client(scope, transport.clone())).unwrap();
    assert!(adapter.verify_connection().await.is_err());
    transport.assert_exhausted(1);
}

#[test]
fn a_pull_request_read_keeps_its_picture_labels_and_reviewers() {
    let instance = instance(ProviderKind::GitHub, Deployment::Cloud);
    let mut pull = github_pull(&instance);
    pull["user"]["avatar_url"] = json!("https://avatars.example.test/octo");
    pull["labels"] = json!([{"name": "bug", "color": "ee0701"}]);
    pull["requested_reviewers"] = json!([{"login": "reviewer"}]);
    pull["requested_teams"] = json!([{"slug": "core"}]);

    let display =
        github::parse_change_request(&pull, &instance, &RemoteRepositoryId::from_number(42))
            .unwrap()
            .display;

    assert_eq!(display.author_avatar_url.as_deref(), Some("https://avatars.example.test/octo"));
    let labels: Vec<String> = display.labels.unwrap().into_iter().map(|label| label.name).collect();
    assert_eq!(labels, ["bug"]);
    let reviewers: Vec<String> =
        display.reviewers.unwrap().into_iter().map(|reviewer| reviewer.login).collect();
    assert_eq!(reviewers, ["reviewer", "core"]);
}

#[test]
fn forgejo_reads_a_deleted_head_branch_and_a_relative_status_link() {
    let instance = instance(ProviderKind::Forgejo, Deployment::SelfHosted);
    let mut pull = github_pull(&instance);
    pull["head"]["ref"] = json!("refs/pull/7/head");
    pull["head"]["label"] = json!("topic");
    pull["html_url"] = json!("https://forgejo.test:8443/forge/group/project/pulls/7");
    let change =
        github::parse_change_request(&pull, &instance, &RemoteRepositoryId::from_number(42))
            .unwrap();
    assert_eq!(change.source.branch_name(), None);

    let mut links = Vec::new();
    for target in ["/forge/group/project/actions/runs/1", "//collector.test/run"] {
        let status = json!({"id":1,"context":"ci","description":"","status":"success",
            "target_url":target,"created_at":CREATED,"updated_at":CREATED});
        links.push(forgejo::parse_status(&status, &instance, HEAD).unwrap().web_url);
    }
    assert_eq!(
        links,
        [Some("https://forgejo.test:8443/forge/group/project/actions/runs/1".to_owned()), None]
    );
}

#[tokio::test]
async fn forgejo_file_read_refuses_a_head_that_moved_between_the_diff_and_the_files() {
    let scope = account_scope(ProviderKind::Forgejo, Deployment::SelfHosted, "5");
    let mut before_pull = github_pull(scope.instance());
    before_pull["html_url"] = json!("https://forgejo.test:8443/forge/group/project/pulls/7");
    before_pull["head"]["sha"] = json!(HEAD);
    let mut after_pull = before_pull.clone();
    after_pull["head"]["sha"] = json!(BASE);
    let diff_text = "diff --git a/a.txt b/a.txt\n@@ -1 +1 @@\n-old\n+new\n";
    let files = json!([{"status":"modified","filename":"a.txt","additions":1,"deletions":1}]);
    let transport = ScriptedTransport::new(vec![
        response(github_repository(scope.instance())),
        response(github_repository(scope.instance())),
        response(before_pull),
        Ok(HttpResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: diff_text.as_bytes().to_vec(),
        }),
        response(files),
        response(github_repository(scope.instance())),
        response(after_pull),
    ]);
    let adapter = ForgejoAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let repository = identity(&scope);
    let outcome = adapter.changed_files(&repository, 7, PageCursor::First).await;
    assert!(matches!(outcome, Err(Error::ReviewHeadChanged { .. })));
    transport.assert_exhausted(7);
}

#[test]
fn job_log_searches_only_displayed_body() {
    use providers::contract::dto::JobLog;
    let raw = "2026-12-22T10:00:00Z ##[warning] \x1b[38:2::255:0:0mvisible\x1b[0m\n##[endgroup]";
    let log = JobLog::build("job".into(), raw.as_bytes().to_vec(), Some("visible")).unwrap();
    assert_eq!(log.lines.len(), 2);
    assert_eq!(log.search_hits.len(), 1);
    assert_eq!(log.search_hits[0].column, 1);
    for query in ["2026", "warning", "endgroup"] {
        let hidden = JobLog::build("job".into(), raw.as_bytes().to_vec(), Some(query)).unwrap();
        assert_eq!(hidden.lines.len(), 2);
        assert!(hidden.search_hits.is_empty(), "{query}");
    }
}

#[test]
fn job_log_preserves_colon_rgb() {
    let raw = "\x1b[38:2::255:0:0mvisible\x1b[0m";
    let log = JobLog::build("job".into(), raw.as_bytes().to_vec(), None).unwrap();
    assert_eq!(log.lines.len(), 1);
    assert_eq!(log.lines[0].text, raw);
    assert!(!log.ansi_stripped);
}

const MERGED_RESULT: &str = "cccccccccccccccccccccccccccccccccccccccc";

async fn gitlab_head_pipeline(
    project: u64,
    ran: &str,
    parents: Option<Value>,
) -> Option<HeadPipeline> {
    let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
    let mut merge = same_project_gitlab_merge(scope.instance());
    merge["head_pipeline"] =
        json!({"id":5,"project_id":project,"sha":MERGED_RESULT,"ref":ran,"status":"success"});
    let mut replies = vec![response(merge)];
    replies.extend(parents.map(|parents| response(json!({"parent_ids":parents}))));
    let expected = replies.len();
    let transport = ScriptedTransport::new(replies);
    let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let found = adapter.head_pipeline(&identity(&scope), 7, HEAD).await.unwrap();
    transport.assert_exhausted(expected);
    found
}

#[tokio::test]
async fn a_gitlab_head_counts_a_merged_result_pipeline_and_no_child_or_fork_pipeline() {
    for ran in ["refs/merge-requests/7/merge", "refs/merge-requests/7/train"] {
        let found = gitlab_head_pipeline(42, ran, Some(json!([BASE, HEAD]))).await;
        assert!(found.is_some_and(|pipeline| pipeline.passed && pipeline.sha == MERGED_RESULT));
    }
    for ran in ["topic", "refs/merge-requests/8/merge", "refs/merge-requests/7/head"] {
        assert!(gitlab_head_pipeline(42, ran, Some(json!([HEAD]))).await.is_none(), "{ran}");
    }
    assert!(gitlab_head_pipeline(99, "refs/merge-requests/7/merge", None).await.is_none());
}

#[tokio::test]
async fn a_gitlab_merge_counts_as_scheduled_unless_the_provider_says_it_is_not() {
    let cases = [(Some(true), true), (Some(false), false), (None, false)];
    assert_eq!(cases.len(), 3);
    for (answer, scheduled) in cases {
        let scope = account_scope(ProviderKind::GitLab, Deployment::SelfHosted, "1");
        let mut merge = same_project_gitlab_merge(scope.instance());
        merge["labels"] = json!([]);
        merge["reviewers"] = json!([]);
        if let Some(answer) = answer {
            merge["merge_when_pipeline_succeeds"] = json!(answer);
        }
        let project = response(json!({"squash_option":"never"}));
        let transport = ScriptedTransport::new(vec![project, response(merge)]);
        let adapter = GitlabAdapter::new(client(scope.clone(), transport.clone())).unwrap();
        let standing = adapter.change_standing(&identity(&scope), 7).await.unwrap();
        assert_eq!(standing.auto_merge, scheduled, "{answer:?}");
        transport.assert_exhausted(2);
    }
}

#[test]
fn a_gitlab_job_being_cancelled_runs_and_an_unknown_state_is_not_a_result() {
    let job = |status: &str| json!({"id":1,"name":"tests","status":status,"commit":{"id":HEAD}});
    let cancelling = gitlab::parse_job(&job("canceling"), HEAD).unwrap();
    assert_eq!(cancelling.status, CheckStatus::Running);
    let unknown = gitlab::parse_job(&job("waiting_for_callback"), HEAD).unwrap();
    assert_eq!((unknown.status, unknown.conclusion), (CheckStatus::Completed, None));
}

async fn forgejo_scheduled(events: &[&str], cut_off: bool) -> bool {
    const TIMELINE_PAGES: usize = 20;
    let scope = account_scope(ProviderKind::Forgejo, Deployment::SelfHosted, "5");
    let mut pull = github_pull(scope.instance());
    pull["labels"] = json!([]);
    pull["requested_reviewers"] = json!([]);
    pull["html_url"] =
        json!(format!("{}/group/project/pulls/7", scope.instance().web_origin().canonical()));
    let repository = || response(github_repository(scope.instance()));
    let mut replies = vec![repository(), response(pull), repository()];
    let rows: Vec<Value> = events.iter().map(|kind| json!({"type":kind})).collect();
    for _ in 0..if cut_off { TIMELINE_PAGES } else { 1 } {
        let mut reply = response(json!(rows)).unwrap();
        if cut_off {
            reply.headers.insert("x-total-count", HeaderValue::from(rows.len()));
        }
        replies.push(Ok(reply));
    }
    let expected = replies.len();
    let transport = ScriptedTransport::new(replies);
    let adapter = ForgejoAdapter::new(client(scope.clone(), transport.clone())).unwrap();
    let standing = adapter.change_standing(&identity(&scope), 7).await.unwrap();
    transport.assert_exhausted(expected);
    standing.auto_merge
}

#[tokio::test]
async fn a_forgejo_timeline_tells_whether_a_merge_is_scheduled() {
    assert!(forgejo_scheduled(&["pull_scheduled_merge"], false).await);
    let cancelled = ["pull_scheduled_merge", "pull_cancel_scheduled_merge"];
    assert!(!forgejo_scheduled(&cancelled, false).await);
    assert!(forgejo_scheduled(&["pull_cancel_scheduled_merge"], true).await);
}

#[tokio::test]
async fn a_graphql_error_refuses_a_mutation_only_without_its_result() {
    let errors = json!([{"type": "FORBIDDEN", "message": "Resource not accessible"}]);
    let answered = json!({"thread": {"id": "thread-1", "isResolved": true}});
    let scope = account_scope(ProviderKind::GitHub, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(vec![
        response(json!({"data": {"resolveReviewThread": answered}, "errors": errors})),
        response(json!({"data": {"resolveReviewThread": null}, "errors": errors})),
    ]);
    let adapter = GithubAdapter::new(client(scope, transport.clone())).unwrap();

    let applied = adapter.resolve_review_thread("thread-1").await.unwrap();
    let refused = adapter.resolve_review_thread("thread-1").await;

    assert!(matches!(applied, WriteOutcome::Uncertain { .. }));
    assert!(matches!(refused, Err(Error::Dispatch { .. })));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_refuses_a_description_that_would_run_a_command_before_sending() {
    let scope = account_scope(ProviderKind::GitLab, Deployment::Cloud, "1");
    let transport = ScriptedTransport::new(Vec::new());
    let adapter =
        gitlab::GitlabAdapter::new(client(scope.clone(), Arc::clone(&transport))).unwrap();
    let created = adapter
        .create_change_request(&identity(&scope), "topic", "main", "Title", "text\n/merge", false)
        .await;
    assert!(created.is_err(), "{created:?}");
    transport.assert_zero_requests();
}

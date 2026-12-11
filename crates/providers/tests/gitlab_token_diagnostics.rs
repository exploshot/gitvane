use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::dto::{FileChangeKind, RepositorySummary};
use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    RepositoryLocator,
};
use providers::gitlab::{GitlabAdapter, parse_changed_file};
use providers::token_scope::TokenWriteAccess;
use providers::transport::diagnostics::CredentialSource;
use providers::transport::origin::InstanceOrigin;
use providers::transport::resource::{repository_noun, resource_noun};
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, SpendCaller, TransportResult,
};
use reqwest::{
    Request, StatusCode, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::{Value, json};
use shared_errors::{Error, PROVIDER_NOT_FOUND_CODE};

const TOKEN: &str = "fixture-token-never-live";
const API_ORIGIN: &str = "https://gitlab.test/api/v4";
const WEB_ORIGIN: &str = "https://gitlab.test";
const ORIGIN_WITHOUT_API_SUFFIX: &str = "https://gitlab.test/git";
const MOVED_LOCATION: &str = "https://gitlab.test/api/v4/projects/42";
const OWN_ACCOUNT: &str = "7";
const OTHER_ACCOUNT_ID: u64 = 8;
const NOT_FOUND_STATUS: u16 = 404;

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    fn request_paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url().path().to_owned())
            .collect()
    }

    fn assert_exhausted(&self) {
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

fn json_reply(status: StatusCode, value: Value) -> TransportResult {
    Ok(HttpResponse {
        status,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

fn ok(value: Value) -> TransportResult {
    json_reply(StatusCode::OK, value)
}

fn status_only(status: StatusCode) -> TransportResult {
    json_reply(status, json!({}))
}

fn moved(status: StatusCode) -> TransportResult {
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("location"), HeaderValue::from_static(MOVED_LOCATION));
    Ok(HttpResponse { status, headers, body: Vec::new() })
}

fn scope_for(api: &str, web: &str) -> AccountScope {
    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::SelfHosted,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    );
    AccountScope::new(instance, AccountId::new(OWN_ACCOUNT).unwrap())
}

fn scope() -> AccountScope {
    scope_for(API_ORIGIN, WEB_ORIGIN)
}

fn client(scope: &AccountScope, transport: Arc<ScriptedTransport>) -> ApiClient {
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::GitLabPrivateToken,
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}

fn adapter(transport: Arc<ScriptedTransport>) -> GitlabAdapter {
    GitlabAdapter::new(client(&scope(), transport)).unwrap()
}

fn locator() -> RepositoryLocator {
    RepositoryLocator::parse("group/project").unwrap()
}

fn project(access_level: u64) -> Value {
    json!({
        "id": 42,
        "path_with_namespace": "group/project",
        "default_branch": "main",
        "web_url": "https://gitlab.test/group/project",
        "permissions": {"project_access": {"access_level": access_level}}
    })
}

fn token_self(scopes: &[&str]) -> Value {
    json!({"id": 1, "active": true, "scopes": scopes})
}

fn writable(summary: &RepositorySummary) -> [bool; 3] {
    [summary.permissions.write, summary.permissions.review, summary.permissions.administer]
}

#[tokio::test]
async fn a_read_api_token_cannot_write_even_with_a_maintainer_role() {
    let transport = ScriptedTransport::new(vec![ok(project(40)), ok(token_self(&["read_api"]))]);
    let adapter = adapter(transport.clone());

    let summary = adapter.repository_within_token_scope(&locator()).await.unwrap();

    assert!(summary.permissions.read);
    assert_eq!(writable(&summary), [false, false, false]);
    assert_eq!(
        transport.request_paths(),
        ["/api/v4/projects/group%2Fproject", "/api/v4/personal_access_tokens/self"]
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_lookup_by_project_id_is_clamped_to_the_token_scope() {
    let transport = ScriptedTransport::new(vec![ok(project(40)), ok(token_self(&["read_api"]))]);
    let adapter = adapter(transport.clone());

    let summary = adapter
        .repository_by_remote_id_within_token_scope(&RemoteRepositoryId::from_number(42))
        .await
        .unwrap();

    assert!(summary.permissions.read);
    assert_eq!(writable(&summary), [false, false, false]);
    assert_eq!(
        transport.request_paths(),
        ["/api/v4/projects/42", "/api/v4/personal_access_tokens/self"]
    );
    transport.assert_exhausted();
}

#[tokio::test]
async fn an_api_scoped_token_keeps_the_role_derived_permissions() {
    let transport = ScriptedTransport::new(vec![ok(project(40)), ok(token_self(&["api"]))]);
    let adapter = adapter(transport.clone());

    let summary = adapter.repository_within_token_scope(&locator()).await.unwrap();

    assert_eq!(writable(&summary), [true, true, true]);
    transport.assert_exhausted();
}

#[tokio::test]
async fn the_token_scope_probe_is_cached_after_a_known_answer() {
    let transport =
        ScriptedTransport::new(vec![ok(project(30)), ok(token_self(&["api"])), ok(project(30))]);
    let adapter = adapter(transport.clone());

    let first = adapter.repository_within_token_scope(&locator()).await.unwrap();
    let second = adapter.repository_within_token_scope(&locator()).await.unwrap();

    assert_eq!(writable(&first), writable(&second));
    assert_eq!(transport.request_paths().len(), 3);
    assert_eq!(adapter.token_write_access().await.unwrap(), TokenWriteAccess::Granted);
    assert_eq!(transport.request_paths().len(), 3);
    transport.assert_exhausted();
}

#[tokio::test]
async fn an_absent_introspection_endpoint_is_unverifiable_and_cached() {
    let transport = ScriptedTransport::new(vec![
        status_only(StatusCode::NOT_FOUND),
        ok(project(40)),
        ok(project(40)),
    ]);
    let adapter = adapter(transport.clone());

    let first = adapter.token_write_access().await.unwrap();
    assert_eq!(first, TokenWriteAccess::Unverifiable);
    assert!(!first.permits_write());

    let summary = adapter.repository_within_token_scope(&locator()).await.unwrap();
    let again = adapter.repository_within_token_scope(&locator()).await.unwrap();

    assert_eq!(writable(&summary), [false, false, false]);
    assert_eq!(writable(&again), writable(&summary));
    let introspection_probes = transport
        .request_paths()
        .iter()
        .filter(|path| path.ends_with("/personal_access_tokens/self"))
        .count();
    assert_eq!(introspection_probes, 1);
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_rejected_or_forbidden_introspection_request_propagates_and_is_not_cached() {
    let rejections = [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN];
    let transport = ScriptedTransport::new(
        rejections
            .iter()
            .map(|status| status_only(*status))
            .chain([ok(token_self(&["api"]))])
            .collect(),
    );
    let adapter = adapter(transport.clone());
    let mut propagated = Vec::new();

    for _ in rejections {
        let error = adapter.token_write_access().await.unwrap_err();
        let Error::ProviderResponse { status_code, .. } = error else {
            panic!("expected a provider response error, got {error:?}");
        };
        propagated.push(status_code);
    }

    let expected: Vec<u16> = rejections.iter().map(|status| status.as_u16()).collect();
    assert_eq!(propagated, expected);
    assert!(!expected.is_empty());
    assert_eq!(adapter.token_write_access().await.unwrap(), TokenWriteAccess::Granted);
    assert_eq!(transport.request_paths().len(), expected.len() + 1);
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_token_without_the_api_scope_is_read_only() {
    let transport = ScriptedTransport::new(vec![ok(token_self(&["read_api", "read_repository"]))]);

    let access = adapter(transport.clone()).token_write_access().await.unwrap();

    assert_eq!(access, TokenWriteAccess::ReadOnly);
    assert!(!access.permits_write());
    transport.assert_exhausted();
}

#[tokio::test]
async fn a_missing_project_is_a_typed_not_found_naming_the_resource() {
    let transport = ScriptedTransport::new(vec![status_only(StatusCode::NOT_FOUND)]);

    let error = adapter(transport).repository(&locator()).await.unwrap_err();

    let Error::ProviderResponse { status_code, detail, .. } = &error else {
        panic!("expected a provider response error, got {error:?}");
    };
    assert_eq!(*status_code, NOT_FOUND_STATUS);
    assert!(detail.contains("project"), "{detail}");
    assert!(detail.contains("not found"), "{detail}");
    assert_eq!(error.code(), PROVIDER_NOT_FOUND_CODE);
    assert_eq!(error.class(), shared_errors::ErrorClass::NotFound);
}

#[tokio::test]
async fn a_missing_merge_request_names_the_merge_request() {
    let transport = ScriptedTransport::new(vec![status_only(StatusCode::NOT_FOUND)]);
    let adapter = adapter(transport);
    let identity = providers::contract::identity::RepositoryIdentity::new(
        scope(),
        providers::contract::identity::RemoteRepositoryId::from_number(42),
        locator(),
    );

    let error = adapter.change_request(&identity, 99).await.unwrap_err();

    let Error::ProviderResponse { detail, .. } = &error else {
        panic!("expected a provider response error, got {error:?}");
    };
    assert!(detail.contains("merge request"), "{detail}");
}

#[tokio::test]
async fn a_moved_project_is_reported_and_the_redirect_is_not_followed() {
    for status in [StatusCode::MOVED_PERMANENTLY, StatusCode::PERMANENT_REDIRECT] {
        let transport = ScriptedTransport::new(vec![moved(status)]);

        let error = adapter(transport.clone()).repository(&locator()).await.unwrap_err();

        let Error::ProviderResponse { status_code, detail, .. } = &error else {
            panic!("expected a provider response error, got {error:?}");
        };
        assert_eq!(*status_code, status.as_u16());
        assert!(detail.contains("project has moved"), "{detail}");
        assert!(detail.contains("not followed"), "{detail}");
        assert_eq!(transport.request_paths().len(), 1);
        transport.assert_exhausted();
    }
}

#[tokio::test]
async fn a_gitlab_origin_without_the_api_suffix_is_refused_before_any_request() {
    let scope = scope_for(ORIGIN_WITHOUT_API_SUFFIX, WEB_ORIGIN);
    let transport = ScriptedTransport::new(Vec::new());

    let Err(error) = client(&scope, transport.clone()).authenticate().await else {
        panic!("expected a validation error");
    };

    assert!(matches!(error, Error::Validation { .. }), "{error:?}");
    assert_eq!(transport.request_paths().len(), 0);
}

#[tokio::test]
async fn the_rejected_credential_message_names_where_the_credential_came_from() {
    let sources = [CredentialSource::Stored, CredentialSource::Supplied];
    let mut distinct_labels: Vec<&str> = sources.iter().map(|source| source.label()).collect();
    distinct_labels.sort_unstable();
    distinct_labels.dedup();
    assert_eq!(distinct_labels.len(), sources.len());
    assert!(sources.len() > 1);
    for source in sources {
        let transport = ScriptedTransport::new(vec![status_only(StatusCode::UNAUTHORIZED)]);
        let client = client(&scope(), transport).with_credential_source(source).unwrap();

        let Err(error) = client.authenticate().await else {
            panic!("expected a provider response error");
        };

        let Error::ProviderResponse { detail, .. } = &error else {
            panic!("expected a provider response error, got {error:?}");
        };
        assert!(detail.contains(source.label()), "{detail}");
        let other = match source {
            CredentialSource::Stored => CredentialSource::Supplied,
            CredentialSource::Supplied => CredentialSource::Stored,
        };
        assert!(!detail.contains(other.label()), "{detail}");
    }
}

#[tokio::test]
async fn an_account_mismatch_names_the_linked_connection() {
    let transport =
        ScriptedTransport::new(vec![ok(json!({"id": OTHER_ACCOUNT_ID, "username": "someone"}))]);

    let error = adapter(transport).verify_account().await.unwrap_err();

    assert!(matches!(error, Error::ProviderAccountMismatch { .. }), "{error:?}");
    assert!(error.to_string().contains("different account"));
    assert_eq!(error.class(), shared_errors::ErrorClass::Credential);

    let github = providers::token_scope::account_mismatch(ProviderKind::GitHub);
    assert!(matches!(github, Error::ProviderAccountMismatch { .. }));
    assert_eq!(github.class(), shared_errors::ErrorClass::Credential);
}

#[tokio::test]
async fn review_submission_account_mismatch_is_a_credential_error() {
    let transport =
        ScriptedTransport::new(vec![ok(json!({"id": OTHER_ACCOUNT_ID, "username": "someone"}))]);

    let error = adapter(transport).authenticated_user().await.err().expect("account mismatch");

    assert!(matches!(error, Error::ProviderAccountMismatch { .. }), "{error:?}");
    assert!(error.to_string().contains("different account than the linked connection"));
    assert_eq!(error.class(), shared_errors::ErrorClass::Credential);
}

#[test]
fn changed_file_previous_path_exists_only_for_files_that_had_one() {
    let entries = [
        (
            json!({"new_file": true, "renamed_file": false, "deleted_file": false}),
            FileChangeKind::Added,
            false,
        ),
        (
            json!({"new_file": false, "renamed_file": true, "deleted_file": false}),
            FileChangeKind::Renamed,
            true,
        ),
        (
            json!({"new_file": false, "renamed_file": false, "deleted_file": false}),
            FileChangeKind::Modified,
            true,
        ),
        (
            json!({"new_file": false, "renamed_file": false, "deleted_file": true}),
            FileChangeKind::Removed,
            true,
        ),
    ];
    let population = entries.len();
    let mut checked = 0;
    for (flags, kind, has_previous) in entries {
        let mut entry = json!({"new_path": "src/new.rs", "old_path": "src/old.rs", "diff": ""});
        for (key, value) in flags.as_object().into_iter().flatten() {
            entry[key] = value.clone();
        }
        let file = parse_changed_file(&entry).unwrap();
        assert_eq!(file.kind, kind);
        assert_eq!(file.previous_path.is_some(), has_previous, "{kind:?}");
        checked += 1;
    }
    assert!(population > 1);
    assert_eq!(checked, population);
}

#[test]
fn owner_and_repository_segments_are_never_read_as_a_resource_kind() {
    let cases = [
        ("https://api.github.test/repos/acme/issues", "repository"),
        ("https://api.github.test/repos/pulls/jobs/issues/5", "issue"),
        ("https://api.github.test/repos/acme/widgets/pulls/3", "pull request"),
        ("https://gitlab.test/api/v4/projects/acme%2Fissues", "project"),
        ("https://gitlab.test/api/v4/projects/42/merge_requests/9", "merge request"),
    ];
    let population = cases.len();
    let mut checked = 0;
    for (url, noun) in cases {
        let url = Url::parse(url).unwrap();
        assert_eq!(resource_noun(&url), Some(noun), "{url}");
        checked += 1;
    }
    assert_eq!(checked, population);
    assert!(population > 1);

    let owner_named_like_a_kind =
        Url::parse("https://api.github.test/repos/projects/issues").unwrap();
    assert_eq!(repository_noun(&owner_named_like_a_kind), Some("repository"));
}

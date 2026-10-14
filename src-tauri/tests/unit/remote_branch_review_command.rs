use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
};
use providers::github::GithubAdapter;
use providers::transport::{
    ApiClient, HttpResponse, HttpTransport, ResponseFuture, TransportResult, origin::InstanceOrigin,
};
use reqwest::{Request, StatusCode, header::HeaderMap};
use serde_json::{Value, json};

use shared_types::{
    RemoteBranchReviewUnavailableReason, ResolveRemoteBranchReviewRequest,
    ResolveRemoteBranchReviewResolution,
};

use super::*;
use crate::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, remove_repository_grant,
    repository_identity_from_directory,
};
use crate::provider_commands::Connection;
use gitvane_core::provider_adapter::Adapter;
use gitvane_core::repository_provider_links::resolve_remote_branch_review_provider_target_with_accounts;

const REMOTE_ID: &str = "42";
const FULL_PATH: &str = "fixture/repository";
const ACCOUNT_ID: &str = "fixture-account";
const DISCONNECTED_CONNECTION_ID: &str = "disconnected-account";
const SUBSTITUTED_FULL_PATH: &str = "substituted/repository";
const PROVIDER_REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
const SECOND_PAGE_URL: &str = "https://api.github.com/repositories/42/pulls?per_page=100&page=2";
const THIRD_PAGE_URL: &str = "https://api.github.com/repositories/42/pulls?per_page=100&page=3";

struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
}

impl ScriptedTransport {
    fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()) })
    }

    fn assert_exhausted(&self) {
        assert!(self.replies.lock().unwrap().is_empty(), "provider replies remain");
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

struct BlockingTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    pause_at: usize,
    requests: AtomicUsize,
    started: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

impl BlockingTransport {
    fn new(replies: Vec<TransportResult>, pause_at: usize) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            pause_at,
            requests: AtomicUsize::new(0),
            started: tokio::sync::Notify::new(),
            resume: tokio::sync::Notify::new(),
        })
    }

    fn resume(&self) {
        self.resume.notify_one();
    }

    fn assert_exhausted(&self) {
        assert!(self.replies.lock().unwrap().is_empty(), "provider replies remain");
    }
}

impl HttpTransport for BlockingTransport {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            if self.requests.fetch_add(1, Ordering::SeqCst) == self.pause_at {
                self.started.notify_one();
                self.resume.notified().await;
            }
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

fn response(value: Value, next: Option<&str>) -> TransportResult {
    let mut headers = HeaderMap::new();
    if let Some(next) = next {
        headers.insert("link", format!("<{next}>; rel=\"next\"").parse().unwrap());
    }
    Ok(HttpResponse { status: StatusCode::OK, headers, body: serde_json::to_vec(&value).unwrap() })
}

fn provider_repository_response() -> TransportResult {
    response(
        json!({"id":42,"full_name":FULL_PATH,"fork":false,"default_branch":"main","html_url":"https://github.com/fixture/repository"}),
        None,
    )
}

fn pull(number: u64, branch: &str, oid: &str, fork: bool) -> Value {
    let source = if fork {
        json!({"id":99,"full_name":"fork/repository"})
    } else {
        json!({"id":42,"full_name":FULL_PATH})
    };
    json!({
        "id":number, "number":number, "title":"fixture", "body":"fixture", "state":"open", "draft":false,
        "user":{"login":"fixture"}, "head":{"repo":source,"ref":branch,"sha":oid},
        "base":{"repo":{"id":42,"full_name":FULL_PATH},"ref":"main","sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "html_url":format!("https://github.com/fixture/repository/pull/{number}"),
        "created_at":"2026-09-20T12:00:00Z", "updated_at":"2026-09-20T12:00:00Z"
    })
}

fn scope() -> AccountScope {
    let api = InstanceOrigin::parse("https://api.github.com").unwrap();
    let web = InstanceOrigin::parse("https://github.com").unwrap();
    AccountScope::new(
        ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api, web),
        AccountId::new(ACCOUNT_ID).unwrap(),
    )
}

fn connection_id() -> String {
    scope().id()
}

fn connection<T: HttpTransport + 'static>(transport: Arc<T>) -> Arc<Connection> {
    let scope = scope();
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").unwrap(),
    )
    .unwrap();
    let adapter = Adapter::GitHub(
        GithubAdapter::new(ApiClient::new(credential, transport).unwrap()).unwrap(),
    );
    Arc::new(Connection::new(
        shared_types::provider::ProviderAccount {
            connection_id: connection_id(),
            kind: shared_types::provider::ProviderKind::GitHub,
            deployment: shared_types::provider::ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com".to_owned(),
            web_origin: "https://github.com".to_owned(),
            server_version: None,
        },
        adapter,
        true,
    ))
}

fn admitted_tracking_repository() -> (tempfile::TempDir, String, String) {
    let temp = tempfile::TempDir::new().unwrap();
    let repository = git2::Repository::init(temp.path()).unwrap();
    let mut index = repository.index().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.invalid").unwrap();
    let oid =
        repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    repository.remote("origin", "git@github.com:fixture/repository.git").unwrap();
    repository.reference("refs/remotes/origin/topic", oid, true, "fixture").unwrap();
    let path = temp.path().to_str().unwrap().to_string();
    let canonical = temp.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&canonical).unwrap();
    grant_repository_to_scope(identity, &canonical, GrantSource::UserDialog).unwrap();
    (temp, path, oid.to_string())
}

async fn command_context(
    repository_path: &str,
    transport: Arc<impl HttpTransport + 'static>,
) -> (tempfile::TempDir, Arc<store::SqlStore>, Arc<ProviderService>) {
    let database_dir = tempfile::TempDir::new().unwrap();
    let database = Arc::new(store::open_app_sql_store(database_dir.path()).unwrap());
    let account = store::ProviderAccountRecord {
        id: store::RecordId::generate().unwrap(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").unwrap(),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:fixture").unwrap(),
        login: Some("fixture".to_owned()),
    };
    let repository = store::ProviderRepositoryRecord {
        id: store::RecordId::generate().unwrap(),
        provider_account_id: account.id.clone(),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    let common = git_engine::repository_identity(repository_path).unwrap();
    let local = store::RepositoryRecord {
        id: store::RecordId::generate().unwrap(),
        canonical_git_dir: store::LocalDirectoryPath::parse(common.to_str().unwrap()).unwrap(),
        display_name: "fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    database.upsert_provider_account(account.clone()).await.unwrap();
    database.persist_repository_provider_link(local, repository, 1).await.unwrap();
    let provider =
        Arc::new(ProviderService::new(Arc::clone(&database), Arc::clone(&database)).unwrap());
    provider.install_test_connection(connection(transport), account.id).await;
    (database_dir, database, provider)
}

fn request(repo_path: String, observed_oid: String) -> ResolveRemoteBranchReviewRequest {
    ResolveRemoteBranchReviewRequest {
        repo_path,
        remote_ref_name: "refs/remotes/origin/topic".to_owned(),
        expected_oid: observed_oid,
    }
}

#[test]
fn remote_snapshot_uses_the_admitted_git_identity_after_path_substitution() {
    let (_admitted, admitted_path, admitted_oid) = admitted_tracking_repository();
    let (_substituted, substituted_path, _) = admitted_tracking_repository();
    let substituted = git2::Repository::open(&substituted_path).unwrap();
    substituted.remote_set_url("origin", "git@github.com:substituted/repository.git").unwrap();
    let admitted_identity = git_engine::repository_identity(&admitted_path).unwrap();
    let substituted_identity = git_engine::repository_identity(&substituted_path).unwrap();

    let snapshot =
        snapshot_remote_branch_review_at(admitted_identity, "refs/remotes/origin/topic".to_owned())
            .unwrap();
    let RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) = snapshot else {
        panic!("admitted tracking ref must remain available");
    };
    assert_eq!(
        providers::parse_remote_repository_identity(&snapshot.remote_url).unwrap().full_path(),
        FULL_PATH,
    );
    assert_eq!(snapshot.observed_oid, admitted_oid);
    let substituted_snapshot = git_engine::capture_remote_tracking_snapshot(
        substituted_identity.to_str().unwrap(),
        "refs/remotes/origin/topic",
    )
    .unwrap();
    let git_engine::RemoteTrackingSnapshotOutcome::Snapshot(substituted_snapshot) =
        substituted_snapshot
    else {
        panic!("substituted tracking ref must remain available");
    };
    assert_eq!(
        providers::parse_remote_repository_identity(&substituted_snapshot.sanitized_remote_url)
            .unwrap()
            .full_path(),
        SUBSTITUTED_FULL_PATH,
    );
    let admitted_identity =
        repository_identity_from_directory(std::path::Path::new(&admitted_path)).unwrap();
    let substituted_identity =
        repository_identity_from_directory(std::path::Path::new(&substituted_path)).unwrap();
    remove_repository_grant(admitted_identity.as_str()).unwrap();
    remove_repository_grant(substituted_identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_uses_the_observed_tracking_oid_as_a_stale_fence() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let database_dir = tempfile::TempDir::new().unwrap();
    let database = Arc::new(store::open_app_sql_store(database_dir.path()).unwrap());
    let provider = ProviderService::new(Arc::clone(&database), Arc::clone(&database)).unwrap();

    let resolution = resolve_remote_branch_review_impl(
        database.as_ref(),
        &provider,
        ResolveRemoteBranchReviewRequest {
            repo_path: repo_path.clone(),
            remote_ref_name: "refs/remotes/origin/topic".to_owned(),
            expected_oid: format!("{observed_oid}0"),
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::StaleExpectedOid,
        }
    );
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_refuses_when_the_selected_remote_has_no_live_account() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let database_dir = tempfile::TempDir::new().unwrap();
    let database = Arc::new(store::open_app_sql_store(database_dir.path()).unwrap());
    let provider = ProviderService::new(Arc::clone(&database), Arc::clone(&database)).unwrap();

    let resolution = resolve_remote_branch_review_impl(
        database.as_ref(),
        &provider,
        ResolveRemoteBranchReviewRequest {
            repo_path: repo_path.clone(),
            remote_ref_name: "refs/remotes/origin/topic".to_owned(),
            expected_oid: observed_oid,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::DisconnectedAccount,
        }
    );
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_skips_disconnected_extra_accounts() {
    let (_temp, repo_path, _) = admitted_tracking_repository();
    let transport = ScriptedTransport::new(vec![]);
    let (_database_dir, database, provider) = command_context(&repo_path, transport).await;
    let canonical_git_dir = git_engine::repository_identity(&repo_path).unwrap();
    let snapshot =
        snapshot_remote_branch_review_at(canonical_git_dir, "refs/remotes/origin/topic".to_owned())
            .unwrap();
    let RemoteBranchReviewSnapshotOutcome::Snapshot(snapshot) = snapshot else {
        panic!("selected remote must have a tracking snapshot");
    };
    let mut accounts = provider.registered_inbox_accounts().await.unwrap();
    assert_eq!(accounts.len(), 1);
    let remote_identity =
        providers::parse_remote_repository_identity(&snapshot.remote_url).unwrap();
    assert!(matches!(
        resolve_remote_branch_review_provider_target_with_accounts(
            database.as_ref(),
            provider.as_ref(),
            &snapshot,
            remote_identity.clone(),
            accounts.clone(),
        )
        .await,
        Ok(Ok(_))
    ));
    accounts.push(crate::pull_request_inbox_commands::InboxAccountId {
        connection_id: DISCONNECTED_CONNECTION_ID.to_owned(),
        provider_account_id: accounts[0].provider_account_id.clone(),
    });
    let result = resolve_remote_branch_review_provider_target_with_accounts(
        database.as_ref(),
        provider.as_ref(),
        &snapshot,
        remote_identity.clone(),
        accounts.clone(),
    )
    .await;
    assert!(matches!(result, Ok(Ok(_))));
    let stale_only = resolve_remote_branch_review_provider_target_with_accounts(
        database.as_ref(),
        provider.as_ref(),
        &snapshot,
        remote_identity,
        vec![accounts[1].clone()],
    )
    .await;
    assert!(matches!(
        stale_only,
        Ok(Err(RemoteBranchReviewUnavailableReason::DisconnectedAccount))
    ));
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_never_falls_through_to_another_configured_remote() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let repository = git2::Repository::open(&repo_path).unwrap();
    repository.remote("upstream", "not-a-provider-remote").unwrap();
    repository
        .reference(
            "refs/remotes/upstream/topic",
            git2::Oid::from_str(&observed_oid).unwrap(),
            true,
            "fixture",
        )
        .unwrap();
    let database_dir = tempfile::TempDir::new().unwrap();
    let database = Arc::new(store::open_app_sql_store(database_dir.path()).unwrap());
    let provider = ProviderService::new(Arc::clone(&database), Arc::clone(&database)).unwrap();

    let resolution = resolve_remote_branch_review_impl(
        database.as_ref(),
        &provider,
        ResolveRemoteBranchReviewRequest {
            repo_path: repo_path.clone(),
            remote_ref_name: "refs/remotes/upstream/topic".to_owned(),
            expected_oid: observed_oid,
        },
    )
    .await
    .unwrap();

    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::UnrecognizedSelectedRemote,
        }
    );
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_resolves_the_selected_remote_with_another_remote_present() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let repository = git2::Repository::open(&repo_path).unwrap();
    repository.remote("upstream", "git@github.com:other/repository.git").unwrap();
    repository
        .reference(
            "refs/remotes/upstream/topic",
            git2::Oid::from_str(&observed_oid).unwrap(),
            true,
            "fixture",
        )
        .unwrap();
    let transport = ScriptedTransport::new(vec![
        provider_repository_response(),
        response(json!([pull(7, "topic", &observed_oid, false)]), None),
    ]);
    let (_database_dir, database, provider) =
        command_context(&repo_path, Arc::clone(&transport)).await;
    let resolution = resolve_remote_branch_review_impl(
        database.as_ref(),
        provider.as_ref(),
        request(repo_path.clone(), observed_oid),
    )
    .await
    .unwrap();
    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Resolved {
            review: shared_types::WorkspaceReview {
                connection_id: connection_id(),
                remote_id: REMOTE_ID.to_owned(),
                full_path: FULL_PATH.to_owned(),
                number: 7
            },
        }
    );
    transport.assert_exhausted();
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_command_returns_pagination_and_inventory_refusals() {
    let outcomes = [
        (
            vec![
                provider_repository_response(),
                response(json!([]), Some(SECOND_PAGE_URL)),
                provider_repository_response(),
                response(json!([]), Some(THIRD_PAGE_URL)),
                provider_repository_response(),
                response(json!([]), Some(SECOND_PAGE_URL)),
            ],
            RemoteBranchReviewUnavailableReason::RepeatedInventoryCursor,
        ),
        (
            vec![provider_repository_response(), response(json!([]), None)],
            RemoteBranchReviewUnavailableReason::NoMatchingOpenPullRequest,
        ),
    ];
    assert_eq!(outcomes.len(), 2);
    for (replies, reason) in outcomes {
        let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
        let transport = ScriptedTransport::new(replies);
        let (_database_dir, database, provider) =
            command_context(&repo_path, Arc::clone(&transport)).await;
        let resolution = resolve_remote_branch_review_impl(
            database.as_ref(),
            provider.as_ref(),
            request(repo_path.clone(), observed_oid),
        )
        .await
        .unwrap();
        assert_eq!(resolution, ResolveRemoteBranchReviewResolution::Unavailable { reason });
        transport.assert_exhausted();
        let identity =
            repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
        remove_repository_grant(identity.as_str()).unwrap();
    }
}

#[tokio::test]
async fn remote_branch_review_command_refuses_an_exact_fork_match() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let transport = ScriptedTransport::new(vec![
        provider_repository_response(),
        response(json!([pull(7, "topic", &observed_oid, true)]), None),
    ]);
    let (_database_dir, database, provider) =
        command_context(&repo_path, Arc::clone(&transport)).await;
    let resolution = resolve_remote_branch_review_impl(
        database.as_ref(),
        provider.as_ref(),
        request(repo_path.clone(), observed_oid),
    )
    .await
    .unwrap();
    assert_eq!(
        resolution,
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::ForkPullRequest,
        }
    );
    transport.assert_exhausted();
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_refuses_a_tracking_ref_mutated_during_provider_io() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let transport = BlockingTransport::new(
        vec![
            provider_repository_response(),
            response(json!([pull(7, "topic", &observed_oid, false)]), None),
        ],
        0,
    );
    let (_database_dir, database, provider) =
        command_context(&repo_path, Arc::clone(&transport)).await;
    let started = transport.started.notified();
    let requested = request(repo_path.clone(), observed_oid);
    let task = tokio::spawn(async move {
        resolve_remote_branch_review_impl(database.as_ref(), provider.as_ref(), requested).await
    });
    tokio::time::timeout(PROVIDER_REQUEST_DEADLINE, started)
        .await
        .expect("provider request never reached the transport");
    git2::Repository::open(&repo_path)
        .unwrap()
        .find_reference("refs/remotes/origin/topic")
        .unwrap()
        .delete()
        .unwrap();
    transport.resume();
    assert_eq!(
        task.await.unwrap().unwrap(),
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::StaleExpectedOid,
        }
    );
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_refuses_a_connection_disconnected_during_provider_io() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let transport = BlockingTransport::new(
        vec![
            provider_repository_response(),
            response(json!([pull(7, "topic", &observed_oid, false)]), None),
        ],
        0,
    );
    let (_database_dir, database, provider) =
        command_context(&repo_path, Arc::clone(&transport)).await;
    let started = transport.started.notified();
    let requested = request(repo_path.clone(), observed_oid);
    let task = {
        let provider_for_task = Arc::clone(&provider);
        tokio::spawn(async move {
            resolve_remote_branch_review_impl(
                database.as_ref(),
                provider_for_task.as_ref(),
                requested,
            )
            .await
        })
    };
    tokio::time::timeout(PROVIDER_REQUEST_DEADLINE, started)
        .await
        .expect("provider request never reached the transport");
    provider.disconnect_test_connection(&connection_id()).await.unwrap();
    transport.resume();
    assert_eq!(
        task.await.unwrap().unwrap(),
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::DisconnectedAccount,
        }
    );
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

#[tokio::test]
async fn remote_branch_review_refuses_a_repository_grant_revoked_during_provider_io() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let transport = BlockingTransport::new(
        vec![
            provider_repository_response(),
            response(json!([pull(7, "topic", &observed_oid, false)]), None),
        ],
        0,
    );
    let (_database_dir, database, provider) =
        command_context(&repo_path, Arc::clone(&transport)).await;
    let started = transport.started.notified();
    let requested = request(repo_path.clone(), observed_oid);
    let task = tokio::spawn(async move {
        resolve_remote_branch_review_impl(database.as_ref(), provider.as_ref(), requested).await
    });
    tokio::time::timeout(PROVIDER_REQUEST_DEADLINE, started)
        .await
        .expect("provider request never reached the transport");
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
    transport.resume();
    assert!(task.await.unwrap().is_err(), "revoked admission must not return a review");
}

#[tokio::test]
async fn remote_branch_review_refuses_a_removed_provider_link_during_provider_io() {
    let (_temp, repo_path, observed_oid) = admitted_tracking_repository();
    let transport = BlockingTransport::new(
        vec![
            provider_repository_response(),
            response(json!([pull(7, "topic", &observed_oid, false)]), None),
        ],
        0,
    );
    let (_database_dir, database, provider) =
        command_context(&repo_path, Arc::clone(&transport)).await;
    let common = git_engine::repository_identity(&repo_path).unwrap();
    let local = database
        .find_repository_by_canonical_git_dir(
            store::LocalDirectoryPath::parse(common.to_str().unwrap()).unwrap(),
        )
        .await
        .unwrap()
        .expect("command fixture persists its selected local repository");
    let writer = Arc::clone(&database);
    let started = transport.started.notified();
    let requested = request(repo_path.clone(), observed_oid);
    let task = tokio::spawn(async move {
        resolve_remote_branch_review_impl(database.as_ref(), provider.as_ref(), requested).await
    });

    tokio::time::timeout(PROVIDER_REQUEST_DEADLINE, started)
        .await
        .expect("provider request never reached the transport");
    assert_eq!(
        writer.test_delete_repository_provider_link(local.id).await.unwrap(),
        1,
        "the writer must remove exactly the selected repository link"
    );
    transport.resume();

    assert_eq!(
        task.await.unwrap().unwrap(),
        ResolveRemoteBranchReviewResolution::Unavailable {
            reason: RemoteBranchReviewUnavailableReason::RepositoryNotLinked,
        }
    );
    transport.assert_exhausted();
    let identity = repository_identity_from_directory(std::path::Path::new(&repo_path)).unwrap();
    remove_repository_grant(identity.as_str()).unwrap();
}

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::common;
use gitvane_core::provider_adapter::account_git_host;
use gitvane_core::repository_provider_links::{
    RemoteRepositoryIdentitySnapshot, RepositoryLinkDiscovery, partition_remote_identities,
    resolve_forward_link, resolve_remote_forward_link, resolve_reverse_link,
};
use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::{
    GitOperationKind, GrantSource, grant_repository_to_scope, repository_identity_from_directory,
    run_repository_identity_operation,
};
use ngg::repository_provider_link_commands::{
    link_review_tab_repository_impl, repository_link_discovery_error, repository_link_read_error,
    resolve_local_repository_id_impl, resolve_local_repository_provider_link_impl,
};
use ngg::review_draft_commands::compute_anchor_context_hash;
use providers::contract::identity;
use providers::oauth::config::{api_origin, web_origin};
use providers::transport::origin::InstanceOrigin;
use shared_errors::{Error, HistoryIndexRetry, RemoteProtocolRefusal};
use shared_types::repository_insights::OwnershipGaps;
use shared_types::{
    AnchorContextHashRequest, DiffSide, ForwardRepositoryLinkResolution,
    ReverseRepositoryLinkResolution,
};
use store::{
    CredentialReference, LocalDirectoryPath, ProviderAccountRecord, ProviderHost,
    ProviderRepositoryRecord, RecordId, RepositoryRecord, SqlStore, StoredDeployment,
    StoredProviderKind, open_app_sql_store,
};
use tempfile::TempDir;

const GITHUB_HOST: &str = "github.com";
const GITLAB_HOST: &str = "gitlab.com";
const REPO_FULL_PATH: &str = "exploshot/gitvane";
const MIXED_REPO_FULL_PATH: &str = "ExploShot/GitVane";
const RENAMED_FULL_PATH: &str = "exploshot/renamed-gitvane";
const OTHER_FULL_PATH: &str = "exploshot/other-repo";
const FOLDED_FULL_PATH: &str = "gitlab/exploshot/gitvane";
const CLONE_NAME: &str = "gitvane";
const DEFAULT_HTTPS_PORT: u16 = 443;
const DEFAULT_SSH_PORT: u16 = 22;
const CUSTOM_HTTPS_PORT: u16 = 8443;
const CLONE_B_NAME: &str = "gitvane-clone-b";
const LINKED_WORKTREE_NAME: &str = "review";
const BASE_TIMESTAMP: i64 = 1_700_000_000;
const LOCAL_MIRROR_REMOTE_URL: &str = "/srv/mirror.git";
const UNPARSEABLE_REMOTE_URL: &str = "not-a-remote-url";
const OWNERLESS_REMOTE_URL: &str = "https://github.com/mirror.git";
const GITHUB_CLONE_URL: &str = "git@github.com:exploshot/gitvane.git";
const GITHUB_ACCOUNT_ID: &str = "1001";
const ACCOUNT_LOGIN: &str = "exploshot";
const PROVIDER_SQL_DIRECTORY: &str = "provider_sql";
const REPO_REMOTE_NUMBER: u64 = 4_242;
const OTHER_REPO_REMOTE_NUMBER: u64 = 4_243;
const UNADMITTED_LINK_TEST: &str =
    "repository_provider_link_commands::linked_review_repository_without_a_live_grant_is_refused";
const FIXTURE_AUTHOR: &str = "fixture";
const FIXTURE_EMAIL: &str = "fixture@example.invalid";
const FIXTURE_COMMIT_MESSAGE: &str = "fixture";
const ANCHOR_DIGEST_LEN: usize = 64;
const MANY_ACCOUNT_COUNT: usize = 64;
const LINK_LOOKUP_ROUND_TRIPS: u64 = 2;
const FORWARD_LINK_LOOKUP_ROUND_TRIPS: u64 = LINK_LOOKUP_ROUND_TRIPS + 1;
const DISCOVERY_OPERATION: &str = "list_remotes";
const DISCOVERY_FAILURE_DETAIL: &str = "remote configuration cannot be read";
const GUI_RELINK_LEASE_TEST: &str =
    "repository_provider_link_commands::gui_relink_waits_for_cli_repository_submission_guard";
const GUI_AUTO_LINK_LEASE_TEST: &str =
    "repository_provider_link_commands::gui_auto_link_waits_for_cli_repository_submission_guard";
const GUI_FORWARD_LINK_LEASE_TEST: &str =
    "repository_provider_link_commands::gui_forward_link_waits_for_cli_repository_submission_guard";
const GUI_RELINK_LEASE_WAIT: Duration = Duration::from_millis(250);

fn reported(reason: &str) -> String {
    Error::Validation { reason: reason.to_string() }.to_string()
}

#[test]
fn malformed_remote_response_preserves_protocol_error() {
    let malformed =
        IpcError::from(Error::RemoteProtocol { reason: RemoteProtocolRefusal::InvalidEnvelope });

    let error = repository_link_read_error(malformed).expect_err("malformed response must fail");
    assert_eq!(error.code, IpcErrorCode::RemoteProtocol);
    assert!(error.message.contains("remote envelope is malformed"));
}

#[test]
fn missing_remote_grant_remains_an_authorization_error() {
    let missing = IpcError::from(Error::RepositoryNotInSession { path: None });

    let error = repository_link_read_error(missing).expect_err("invalid grant must fail");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[test]
fn vanished_remote_checkout_returns_unavailable_link() {
    let unavailable =
        IpcError::from(Error::RepositoryPathUnavailable { path: PathBuf::from("/repos/missing") });

    let outcome =
        repository_link_read_error(unavailable).expect("a vanished remote checkout is unavailable");
    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::Unavailable);
}

#[test]
fn local_repository_discovery_repo_error_propagates() {
    let discovery_error = IpcError::from(Error::Repo {
        operation: DISCOVERY_OPERATION,
        path: None,
        detail: DISCOVERY_FAILURE_DETAIL.to_string(),
    });
    let message = discovery_error.message.clone();

    let error = repository_link_discovery_error(discovery_error)
        .expect_err("a remote configuration failure must propagate");

    assert_eq!(error.code, IpcErrorCode::Repo);
    assert_eq!(error.message, message);
}

#[cfg(unix)]
#[tokio::test]
async fn picker_grant_and_provider_resolution_use_the_same_common_directory() {
    use std::os::unix::fs::symlink;

    common::initialize_desktop_workers();
    let clone = local_clone(CLONE_NAME);
    let store = open_app_sql_store(&clone.root.path().join(PROVIDER_SQL_DIRECTORY))
        .expect("provider store");
    let alias = clone.root.path().join("picker-alias");
    symlink(clone.root.path(), &alias).expect("symlinked picker parent");
    let picked = format!("{}/", alias.join(CLONE_NAME).display());
    let identity = repository_identity_from_directory(Path::new(&picked)).expect("picker identity");
    workspace_runtime::operational_repository::record_repository_grant(
        &store,
        ngg::ipc::dispatch::repository_scope(),
        identity.clone(),
        Path::new(&picked),
    )
    .expect("picker grant");

    let outcome = resolve_local_repository_provider_link_impl(picked.clone(), Arc::new(store))
        .await
        .expect("remote-less repository resolution");

    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::NoRemote);
    let canonical = clone.worktree.canonicalize().expect("canonical checkout");
    let scope = ngg::ipc::dispatch::repository_scope();
    let picked_common = scope
        .granted_common_for_path(Path::new(&picked))
        .expect("picker grant lookup")
        .expect("picker common directory grant");
    let canonical_common = scope
        .granted_common_for_path(&canonical)
        .expect("canonical grant lookup")
        .expect("canonical common directory grant");
    assert_eq!(picked_common, PathBuf::from(&clone.canonical_git_dir));
    assert_eq!(canonical_common, picked_common);
    assert!(ngg::ipc::dispatch::remove_repository_grant(identity.as_str()).expect("remove grant"));
}

#[tokio::test]
async fn vanished_local_repository_discovery_returns_unavailable() {
    let clone = local_clone(CLONE_NAME);
    let identity = repository_identity_from_directory(&clone.worktree).expect("worktree identity");
    let recorded_identity = identity.as_str().to_string();
    grant_repository_to_scope(identity, &clone.worktree, GrantSource::UserDialog)
        .expect("worktree grant");
    std::fs::remove_dir_all(&clone.worktree).expect("remove admitted worktree");

    let admission_error = run_repository_identity_operation(
        clone.worktree.to_str().expect("UTF-8 worktree path").to_string(),
        GitOperationKind::Read,
        |_| Ok(()),
    )
    .await
    .expect_err("vanished repository must fail admission");
    assert_eq!(admission_error.code, IpcErrorCode::RepositoryPathUnavailable);

    let outcome = repository_link_discovery_error(admission_error)
        .expect("vanished repository is unavailable");
    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::Unavailable);
    assert!(ngg::ipc::dispatch::remove_repository_grant(&recorded_identity).expect("remove grant"));
}

#[tokio::test]
async fn ownership_remotes_preflight_reports_removed_repository() {
    let clone = local_clone(CLONE_NAME);
    let identity = repository_identity_from_directory(&clone.worktree).expect("worktree identity");
    let recorded_identity = identity.as_str().to_string();
    grant_repository_to_scope(identity, &clone.worktree, GrantSource::UserDialog)
        .expect("worktree grant");
    std::fs::remove_dir_all(&clone.worktree).expect("remove admitted worktree");

    let error = ngg::ipc::ownership_gaps_remotes_preflight(
        None,
        clone.worktree.to_str().expect("UTF-8 worktree path").to_string(),
    )
    .await
    .expect_err("removed repository must return typed unavailability");
    let result = ngg::ipc::ownership_gaps_read_error(error)
        .expect("removed repository must return typed unavailability");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
    assert!(ngg::ipc::dispatch::remove_repository_grant(&recorded_identity).expect("remove grant"));
    let source = include_str!("../src/ipc/mod.rs");
    let command = source
        .split_once("pub async fn get_ownership_gaps(")
        .expect("ownership command")
        .1
        .split_once("pub async fn ownership_gaps_remotes_preflight(")
        .expect("ownership preflight boundary")
        .0;
    let preflight = command
        .split_once("let remotes = match ownership_gaps_remotes_preflight(")
        .expect("remotes preflight")
        .1
        .split_once("let provider_kind =")
        .expect("provider resolution")
        .0;
    let remote = command
        .split_once("return match remote_routing::read(")
        .expect("remote history read")
        .1
        .split_once("let query_path =")
        .expect("local history read")
        .0;
    let local =
        command.split_once("match dispatch::run_history_query(").expect("local history query").1;
    assert!(preflight.contains("Err(error) => return ownership_gaps_read_error(error)"));
    assert!(remote.contains("Err(error) => ownership_gaps_read_error(error)"));
    assert!(local.contains("Err(error) => ownership_gaps_read_error(error)"));
}

#[tokio::test]
async fn ownership_remotes_preflight_reports_dangling_worktree_git_file() {
    let clone = local_clone(CLONE_NAME);
    let linked_path = clone.root.path().join(LINKED_WORKTREE_NAME);
    linked_worktree_identity(&clone, LINKED_WORKTREE_NAME);
    let identity = repository_identity_from_directory(&linked_path).expect("worktree identity");
    let recorded_identity = identity.as_str().to_string();
    grant_repository_to_scope(identity, &linked_path, GrantSource::UserDialog)
        .expect("worktree grant");
    let git_directory =
        git2::Repository::open(&linked_path).expect("linked worktree").path().to_path_buf();
    std::fs::remove_dir_all(git_directory).expect("remove linked Git directory");
    assert!(linked_path.join(".git").is_file());

    let error = ngg::ipc::ownership_gaps_remotes_preflight(
        None,
        linked_path.to_str().expect("UTF-8 worktree path").to_string(),
    )
    .await
    .expect_err("dangling worktree must return typed unavailability");
    let result = ngg::ipc::ownership_gaps_read_error(error)
        .expect("dangling worktree must return typed unavailability");
    assert!(matches!(result, OwnershipGaps::RepositoryUnavailable { .. }));
    assert!(ngg::ipc::dispatch::remove_repository_grant(&recorded_identity).expect("remove grant"));
}

#[test]
fn ownership_remotes_preflight_keeps_other_read_failures_scoped_to_ownership() {
    let error = IpcError::from(Error::Repo {
        operation: DISCOVERY_OPERATION,
        path: None,
        detail: DISCOVERY_FAILURE_DETAIL.to_string(),
    });
    let failure = ngg::ipc::ownership_gaps_read_error(error)
        .expect_err("repository discovery failure must remain typed");
    assert_eq!(failure.code, IpcErrorCode::Repo);
    let error =
        IpcError::from(Error::RemoteProtocol { reason: RemoteProtocolRefusal::InvalidEnvelope });
    let failure = ngg::ipc::ownership_gaps_read_error(error)
        .expect_err("malformed remote response must remain typed");
    assert_eq!(failure.code, IpcErrorCode::RemoteProtocol);
    let error = IpcError::from(Error::HistoryIndexRetry { reason: HistoryIndexRetry::WorkersBusy });
    let failure =
        ngg::ipc::ownership_gaps_read_error(error).expect_err("busy history must remain typed");
    assert_eq!(failure.code, IpcErrorCode::Busy);
}

fn provider_host(raw: &str) -> ProviderHost {
    ProviderHost::parse(raw).expect("provider host")
}

fn github_cloud_scope(account: &str) -> identity::AccountScope {
    let kind = identity::ProviderKind::GitHub;
    let api = InstanceOrigin::parse(api_origin(kind)).expect("api origin");
    let web = InstanceOrigin::parse(web_origin(kind)).expect("web origin");
    let instance = identity::ProviderInstance::new(kind, identity::Deployment::Cloud, api, web);
    identity::AccountScope::new(instance, identity::AccountId::new(account).expect("account id"))
}

async fn setup_store() -> (TempDir, Arc<SqlStore>) {
    let temp_dir = TempDir::new().expect("temporary directory");
    let app_data_dir = temp_dir.path().join("app_data");
    let sql_store = Arc::new(open_app_sql_store(&app_data_dir).expect("sql store opened"));
    (temp_dir, sql_store)
}

fn credential(seed: &str) -> CredentialReference {
    let repeated = seed.repeat(64 / seed.len() + 1);
    CredentialReference::parse(&format!("keychain:owner-v1-{}", &repeated[..64]))
        .expect("credential reference")
}

// see NGG-344: G1 - the fixture identity comes from the production chokepoint
// helper, so a canonical_git_dir no production path can produce fails here.
struct LocalClone {
    root: TempDir,
    worktree: PathBuf,
    canonical_git_dir: String,
    display_name: String,
}

fn commit_empty_tree(repository: &git2::Repository) {
    let mut index = repository.index().expect("repository index");
    let tree_id = index.write_tree().expect("empty tree written");
    let tree = repository.find_tree(tree_id).expect("empty tree");
    let signature = git2::Signature::now(FIXTURE_AUTHOR, FIXTURE_EMAIL).expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, FIXTURE_COMMIT_MESSAGE, &tree, &[])
        .expect("initial commit");
}

fn commit_file(repository: &git2::Repository, worktree: &Path, name: &str) -> String {
    std::fs::write(worktree.join(name), "alpha\nbeta\ngamma\n").expect("fixture file written");
    let mut index = repository.index().expect("repository index");
    index.add_path(Path::new(name)).expect("fixture file added");
    index.write().expect("index written");
    let tree_id = index.write_tree().expect("tree written");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now(FIXTURE_AUTHOR, FIXTURE_EMAIL).expect("signature");
    let parent_id = repository.head().expect("head").target().expect("head target");
    let parent = repository.find_commit(parent_id).expect("parent commit");
    repository
        .commit(Some("HEAD"), &signature, &signature, FIXTURE_COMMIT_MESSAGE, &tree, &[&parent])
        .expect("fixture commit")
        .to_string()
}

fn local_clone(name: &str) -> LocalClone {
    let root = TempDir::new().expect("clone root");
    let worktree = root.path().join(name);
    std::fs::create_dir_all(&worktree).expect("clone directory");
    let repository = git2::Repository::init(&worktree).expect("git repository");
    commit_empty_tree(&repository);
    drop(repository);
    let worktree_path = worktree.to_str().expect("utf-8 clone path");
    let identity = git_engine::repository_identity(worktree_path).expect("repository identity");
    let canonical_git_dir = identity.to_str().expect("utf-8 identity path").to_string();
    LocalClone { root, worktree, canonical_git_dir, display_name: name.to_string() }
}

fn linked_worktree_identity(clone: &LocalClone, name: &str) -> String {
    let path = clone.root.path().join(name);
    let repository = git2::Repository::open(&clone.worktree).expect("git repository reopened");
    repository.worktree(name, &path, None).expect("linked worktree added");
    let worktree_path = path.to_str().expect("utf-8 worktree path");
    git_engine::repository_identity(worktree_path)
        .expect("worktree repository identity")
        .to_str()
        .expect("utf-8 identity path")
        .to_string()
}

async fn seed_provider_account(store: &SqlStore, host: &str, remote_account_id: &str) -> RecordId {
    let id = RecordId::generate().expect("record id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: provider_host(host),
            origin: format!("https://{}:443", host),
            remote_account_id: remote_account_id.to_string(),
            credential_reference: credential(remote_account_id),
            login: Some(ACCOUNT_LOGIN.to_string()),
        })
        .await
        .expect("provider account seeded");
    id
}

// see NGG-344: C2 - remote_repository_id carries the provider numeric id and
// full_path carries owner/name, exactly as the production cache writes them.
fn cached_provider_repository(
    provider_account_id: RecordId,
    remote_number: u64,
    full_path: &str,
) -> ProviderRepositoryRecord {
    let remote_id = identity::RemoteRepositoryId::from_number(remote_number);
    ProviderRepositoryRecord {
        id: RecordId::generate().expect("record id"),
        provider_account_id,
        remote_repository_id: remote_id.as_str().to_string(),
        display_name: full_path.to_string(),
        full_path: full_path.to_string(),
    }
}

async fn cache_provider_repository(
    store: &SqlStore,
    provider_account_id: RecordId,
    remote_number: u64,
    full_path: &str,
) {
    store
        .upsert_provider_repository(cached_provider_repository(
            provider_account_id,
            remote_number,
            full_path,
        ))
        .await
        .expect("provider repository cached");
}

async fn register_through_pull_request_cache(
    store: &SqlStore,
    scope: &identity::AccountScope,
    remote_number: u64,
    full_path: &str,
) -> store::RegisteredPullRequestCache {
    let host = account_git_host(scope).expect("derived provider host");
    let remote_id = identity::RemoteRepositoryId::from_number(remote_number);
    store
        .register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host,
            origin: scope.instance().web_origin().canonical(),
            remote_account_id: scope.account().as_str().to_string(),
            credential_reference: credential(scope.account().as_str()),
            login: Some(ACCOUNT_LOGIN.to_string()),
            remote_repository_id: remote_id.as_str().to_string(),
            display_name: full_path.to_string(),
            full_path: full_path.to_string(),
        })
        .await
        .expect("pull request cache registered")
}

fn discovery_at(canonical_git_dir: &str, identities: Vec<(&str, &str)>) -> RepositoryLinkDiscovery {
    RepositoryLinkDiscovery {
        canonical_git_dir: canonical_git_dir.to_string(),
        identities: identities
            .into_iter()
            .map(|(host, full_path)| RemoteRepositoryIdentitySnapshot {
                host: host.to_string(),
                port: DEFAULT_HTTPS_PORT,
                is_ssh: false,
                full_path: full_path.to_string(),
            })
            .collect(),
        failures: Vec::new(),
    }
}

fn discovery_for(clone: &LocalClone, identities: Vec<(&str, &str)>) -> RepositoryLinkDiscovery {
    discovery_at(&clone.canonical_git_dir, identities)
}

#[tokio::test]
async fn resolve_forward_link_matches_single_connected_account_and_persists() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let account_id = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    cache_provider_repository(&store, account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;

    let mut wrong_endpoint = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    wrong_endpoint.identities[0].port = DEFAULT_SSH_PORT;
    let unmatched = resolve_forward_link(&store, wrong_endpoint).await.expect("forward resolution");
    assert_eq!(unmatched.resolution, ForwardRepositoryLinkResolution::UnconnectedHost);

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.host, GITHUB_HOST);
            assert_eq!(repository.full_path, REPO_FULL_PATH);
        }
        other => panic!("expected Resolved, got {other:?}"),
    }

    let local_directory =
        store::LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("canonical git dir");
    let persisted = store
        .find_repository_by_canonical_git_dir(local_directory)
        .await
        .expect("repository lookup")
        .expect("repository row persisted by forward resolution");
    assert_eq!(persisted.canonical_git_dir.as_str(), clone.canonical_git_dir);
}

#[tokio::test]
async fn remote_forward_link_resolves_cached_provider_without_creating_local_repository() {
    let (_temp_dir, store) = setup_store().await;
    let account_id = seed_provider_account(&store, GITHUB_HOST, GITHUB_ACCOUNT_ID).await;
    cache_provider_repository(&store, account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;
    let remotes = [git_engine::RemoteEntry {
        name: "origin".to_string(),
        sanitized_url: GITHUB_CLONE_URL.to_string(),
    }];

    let outcome =
        resolve_remote_forward_link(&store, &remotes).await.expect("remote forward resolution");
    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.host, GITHUB_HOST);
            assert_eq!(repository.full_path, REPO_FULL_PATH);
        }
        other => panic!("expected remote provider link, got {other:?}"),
    }
    let repositories = store.list_repositories().await.expect("local repositories listed");
    assert!(repositories.is_empty(), "remote link must not create a local repository row");
}

#[tokio::test]
async fn remote_forward_link_without_cached_provider_is_unverified() {
    let (_temp_dir, store) = setup_store().await;
    seed_provider_account(&store, GITHUB_HOST, GITHUB_ACCOUNT_ID).await;
    let remotes = [git_engine::RemoteEntry {
        name: "origin".to_string(),
        sanitized_url: GITHUB_CLONE_URL.to_string(),
    }];

    let outcome =
        resolve_remote_forward_link(&store, &remotes).await.expect("remote forward resolution");
    assert!(matches!(outcome.resolution, ForwardRepositoryLinkResolution::Unverified { .. }));
}

#[tokio::test]
async fn resolve_links_fold_repository_path_case_in_both_directions() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let registered = register_through_pull_request_cache(
        &store,
        &scope,
        REPO_REMOTE_NUMBER,
        MIXED_REPO_FULL_PATH,
    )
    .await;
    assert_eq!(registered.repository.full_path, MIXED_REPO_FULL_PATH);

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let forward = resolve_forward_link(&store, discovery).await.expect("forward resolution");
    match forward.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.provider_account_id, registered.account.id.as_str());
            assert_eq!(repository.full_path, MIXED_REPO_FULL_PATH);
        }
        other => panic!("expected mixed-case path to resolve, got {other:?}"),
    }

    let reverse = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");
    match reverse {
        ReverseRepositoryLinkResolution::Resolved { local_repository_id } => {
            let id = RecordId::parse(&local_repository_id).expect("opaque local repository id");
            let repository = store
                .find_repository(id)
                .await
                .expect("repository lookup")
                .expect("stored repository");
            assert_eq!(repository.canonical_git_dir.as_str(), clone.canonical_git_dir);
        }
        other => panic!("expected mixed-case reverse path to resolve, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_forward_link_narrows_many_accounts_to_the_cached_owner() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let mut cached_owner = None;
    for index in 0..MANY_ACCOUNT_COUNT {
        let account = seed_provider_account(&store, GITHUB_HOST, &index.to_string()).await;
        if index + 1 == MANY_ACCOUNT_COUNT {
            cache_provider_repository(&store, account.clone(), REPO_REMOTE_NUMBER, REPO_FULL_PATH)
                .await;
            cached_owner = Some(account);
        }
    }
    let accounts = store
        .find_provider_accounts_by_host(provider_host(GITHUB_HOST))
        .await
        .expect("provider accounts listed");
    assert_eq!(accounts.len(), MANY_ACCOUNT_COUNT, "all candidate accounts must exist");
    let cached_owner = cached_owner.expect("the loop must seed one cached owner");

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");
    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.provider_account_id, cached_owner.as_str());
        }
        other => panic!("expected cached owner after many candidates, got {other:?}"),
    }

    let reverse = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");
    match reverse {
        ReverseRepositoryLinkResolution::Resolved { local_repository_id } => {
            let id = RecordId::parse(&local_repository_id).expect("opaque local repository id");
            let repository = store
                .find_repository(id)
                .await
                .expect("repository lookup")
                .expect("stored repository");
            assert_eq!(repository.canonical_git_dir.as_str(), clone.canonical_git_dir);
        }
        other => panic!("expected linked owner after many candidates, got {other:?}"),
    }
}

#[tokio::test]
async fn link_resolution_round_trips_do_not_grow_with_candidate_accounts() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    for index in 0..MANY_ACCOUNT_COUNT {
        seed_provider_account(&store, GITHUB_HOST, &index.to_string()).await;
    }
    let accounts = store
        .find_provider_accounts_by_host(provider_host(GITHUB_HOST))
        .await
        .expect("candidate accounts listed");
    assert!(accounts.len() >= 2, "the probe needs multiple candidate accounts");
    assert_eq!(accounts.len(), MANY_ACCOUNT_COUNT);

    let before_forward = store.dispatched_round_trips();
    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let forward = resolve_forward_link(&store, discovery).await.expect("forward resolution");
    let forward_round_trips = store.dispatched_round_trips() - before_forward;
    assert!(matches!(forward.resolution, ForwardRepositoryLinkResolution::Ambiguous { .. }));
    assert_eq!(forward_round_trips, FORWARD_LINK_LOOKUP_ROUND_TRIPS);

    let before_reverse = store.dispatched_round_trips();
    let reverse = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");
    let reverse_round_trips = store.dispatched_round_trips() - before_reverse;
    assert_eq!(reverse, ReverseRepositoryLinkResolution::NotLocal);
    assert_eq!(reverse_round_trips, LINK_LOOKUP_ROUND_TRIPS);
}

#[tokio::test]
async fn provider_rename_refreshes_the_existing_local_repository_display_name() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let linked_worktree = linked_worktree_identity(&clone, LINKED_WORKTREE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let first =
        register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, REPO_FULL_PATH)
            .await;

    let initial =
        resolve_forward_link(&store, discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]))
            .await
            .expect("initial resolution");
    assert!(matches!(initial.resolution, ForwardRepositoryLinkResolution::Resolved { .. }));
    let local_directory = LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("local path");
    let before = store
        .find_repository_by_canonical_git_dir(local_directory.clone())
        .await
        .expect("initial repository lookup")
        .expect("initial repository row");
    assert_eq!(before.display_name, REPO_FULL_PATH);

    let renamed =
        register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, RENAMED_FULL_PATH)
            .await;
    assert_eq!(renamed.repository.id, first.repository.id);
    let refreshed = resolve_forward_link(
        &store,
        discovery_at(&linked_worktree, vec![(GITHUB_HOST, RENAMED_FULL_PATH)]),
    )
    .await
    .expect("renamed resolution");
    assert!(matches!(refreshed.resolution, ForwardRepositoryLinkResolution::Resolved { .. }));

    let after = store
        .find_repository_by_canonical_git_dir(local_directory)
        .await
        .expect("renamed repository lookup")
        .expect("renamed repository row");
    assert_eq!(after.id, before.id);
    assert_eq!(after.display_name, RENAMED_FULL_PATH);
    let repositories = store.list_repositories().await.expect("repositories listed");
    assert_eq!(repositories.len(), 1, "both worktrees must retain one repository row");
}

#[tokio::test]
async fn stale_clone_remote_never_resolves_offline_to_a_project_cached_at_another_path() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let first =
        register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, REPO_FULL_PATH)
            .await;
    let initial =
        resolve_forward_link(&store, discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]))
            .await
            .expect("initial resolution");
    assert!(matches!(initial.resolution, ForwardRepositoryLinkResolution::Resolved { .. }));
    register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, RENAMED_FULL_PATH)
        .await;

    let stale =
        resolve_forward_link(&store, discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]))
            .await
            .expect("stale remote resolution");

    let expected_remote_id = identity::RemoteRepositoryId::from_number(REPO_REMOTE_NUMBER);
    match stale.resolution {
        ForwardRepositoryLinkResolution::Unverified { repository, linked_remote_id } => {
            assert_eq!(repository.full_path, REPO_FULL_PATH);
            assert_eq!(linked_remote_id.as_deref(), Some(expected_remote_id.as_str()));
        }
        other => panic!("expected Unverified, got {other:?}"),
    }
    let local_directory =
        LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("canonical git dir");
    let repository = store
        .find_repository_by_canonical_git_dir(local_directory)
        .await
        .expect("repository lookup")
        .expect("the persisted link must survive the cache path rewrite");
    let link = store
        .find_repository_provider_link_by_local_repository(repository.id)
        .await
        .expect("link lookup")
        .expect("the link row must survive the cache path rewrite");
    assert_eq!(link.provider_repository_id, first.repository.id);
    let provider_repository = store
        .find_provider_repository(link.provider_repository_id)
        .await
        .expect("provider repository lookup")
        .expect("provider repository row");
    assert_eq!(provider_repository.full_path, RENAMED_FULL_PATH);
}

#[tokio::test]
async fn stale_clone_remote_without_a_persisted_link_carries_no_linked_remote_id() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, RENAMED_FULL_PATH)
        .await;

    let stale =
        resolve_forward_link(&store, discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]))
            .await
            .expect("stale remote resolution");

    match stale.resolution {
        ForwardRepositoryLinkResolution::Unverified { repository, linked_remote_id } => {
            assert_eq!(repository.full_path, REPO_FULL_PATH);
            assert_eq!(linked_remote_id, None);
        }
        other => panic!("expected Unverified, got {other:?}"),
    }
    let local_directory =
        LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("canonical git dir");
    let persisted = store
        .find_repository_by_canonical_git_dir(local_directory)
        .await
        .expect("repository lookup");
    assert!(persisted.is_none(), "a stale remote must not persist a link");
}

// see NGG-344: M5 containment - a single candidate with no cached
// provider-repository row must refuse, not silently trust the folding.
#[tokio::test]
async fn resolve_forward_link_with_single_uncached_candidate_is_unverified() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    seed_provider_account(&store, GITHUB_HOST, "1001").await;

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Unverified { repository, linked_remote_id } => {
            assert_eq!(repository.full_path, REPO_FULL_PATH);
            assert_eq!(linked_remote_id, None);
        }
        other => panic!("expected Unverified, got {other:?}"),
    }

    let local_directory =
        store::LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("canonical git dir");
    let persisted = store
        .find_repository_by_canonical_git_dir(local_directory)
        .await
        .expect("repository lookup");
    assert!(persisted.is_none(), "an unverified resolution must not persist a link");
}

// see NGG-347: M2 containment - a folded full_path from discovery must not
// match a cache row keyed by the unfolded path; refuse instead of resolving.
#[tokio::test]
async fn resolve_forward_link_with_folded_full_path_mismatch_against_cache_is_unverified() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let account_id = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    cache_provider_repository(&store, account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, FOLDED_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Unverified { repository, .. } => {
            assert_eq!(repository.full_path, FOLDED_FULL_PATH);
        }
        other => panic!("expected Unverified, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_forward_link_with_no_remotes_reports_no_remote() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);

    let discovery = discovery_for(&clone, vec![]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::NoRemote);
    assert!(outcome.unrecognized_remotes.is_empty());
    assert!(outcome.unconnected_hosts.is_empty());
}

#[tokio::test]
async fn resolve_forward_link_with_unparseable_remotes_reports_unrecognized_remotes() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);

    let remotes = vec![
        git_engine::RemoteEntry {
            name: "mirror".to_string(),
            sanitized_url: LOCAL_MIRROR_REMOTE_URL.to_string(),
        },
        git_engine::RemoteEntry {
            name: "broken".to_string(),
            sanitized_url: UNPARSEABLE_REMOTE_URL.to_string(),
        },
    ];
    let (identities, failures) = partition_remote_identities(&remotes);
    assert!(identities.is_empty(), "no remote in this table is parseable");
    assert_eq!(failures.len(), remotes.len(), "every remote must be reported as a failure");

    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: clone.canonical_git_dir.clone(),
        identities,
        failures,
    };
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::UnrecognizedRemotes);
    assert_eq!(outcome.unrecognized_remotes.len(), remotes.len());
    let reported: Vec<&str> =
        outcome.unrecognized_remotes.iter().map(|remote| remote.sanitized_url.as_str()).collect();
    assert!(reported.contains(&LOCAL_MIRROR_REMOTE_URL));
    assert!(reported.contains(&UNPARSEABLE_REMOTE_URL));
    assert!(outcome.unrecognized_remotes.iter().all(|remote| !remote.reason.is_empty()));
}

// see NGG-344: M1 - the failure reason reaches the caller verbatim instead of
// collapsing into a count derived by subtraction.
#[tokio::test]
async fn resolve_forward_link_carries_each_failure_reason_verbatim() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);

    let remotes = vec![git_engine::RemoteEntry {
        name: "ownerless".to_string(),
        sanitized_url: OWNERLESS_REMOTE_URL.to_string(),
    }];
    let (identities, failures) = partition_remote_identities(&remotes);
    assert!(identities.is_empty(), "an owner-less remote path must not parse");
    assert_eq!(failures.len(), remotes.len(), "every remote must be reported as a failure");
    assert_eq!(failures[0].reason, reported(providers::MALFORMED_REMOTE_PATH));

    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: clone.canonical_git_dir.clone(),
        identities,
        failures: failures.clone(),
    };
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::UnrecognizedRemotes);
    assert_eq!(outcome.unrecognized_remotes, failures);
}

// see NGG-344: M3 - one unreadable remote must not block an otherwise
// unambiguous link; it is reported alongside the resolution instead.
#[tokio::test]
async fn resolve_forward_link_resolves_and_reports_when_some_remotes_fail_to_parse() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let account_id = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    cache_provider_repository(&store, account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;

    let remotes = vec![
        git_engine::RemoteEntry {
            name: "origin".to_string(),
            sanitized_url: format!("https://{GITHUB_HOST}/{REPO_FULL_PATH}"),
        },
        git_engine::RemoteEntry {
            name: "mirror".to_string(),
            sanitized_url: LOCAL_MIRROR_REMOTE_URL.to_string(),
        },
    ];
    let (identities, failures) = partition_remote_identities(&remotes);
    assert_eq!(identities.len(), 1, "exactly one remote should parse");
    assert_eq!(failures.len(), 1, "exactly one remote should fail to parse");
    assert_eq!(failures[0].sanitized_url, LOCAL_MIRROR_REMOTE_URL);
    assert_eq!(
        failures[0].reason,
        reported(git_engine::UNSUPPORTED_REMOTE_SCHEME),
        "the failure reason must be the production rejection, not a paraphrase"
    );

    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: clone.canonical_git_dir.clone(),
        identities,
        failures,
    };
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match &outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.full_path, REPO_FULL_PATH);
        }
        other => panic!("expected Resolved despite one unreadable remote, got {other:?}"),
    }
    assert_eq!(
        outcome.unrecognized_remotes.len(),
        1,
        "the unreadable remote must stay visible in the success path"
    );
    assert_eq!(outcome.unrecognized_remotes[0].sanitized_url, LOCAL_MIRROR_REMOTE_URL);
}

#[tokio::test]
async fn resolve_forward_link_with_unconnected_host_reports_unconnected_hosts() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);

    let discovery = discovery_for(&clone, vec![(GITLAB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    assert_eq!(outcome.resolution, ForwardRepositoryLinkResolution::UnconnectedHost);
    assert_eq!(outcome.unconnected_hosts, vec![GITLAB_HOST.to_string()]);
}

// see NGG-344: M4 - an unconnected host alongside a connected one must be
// reported with the resolution, not dropped because something else matched.
#[tokio::test]
async fn resolve_forward_link_reports_an_unconnected_host_alongside_a_resolution() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let account_id = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    cache_provider_repository(&store, account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;

    let discovery =
        discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH), (GITLAB_HOST, OTHER_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match &outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.host, GITHUB_HOST);
        }
        other => panic!("expected Resolved against the connected host, got {other:?}"),
    }
    assert_eq!(
        outcome.unconnected_hosts,
        vec![GITLAB_HOST.to_string()],
        "the unconnected host must stay visible in the success path"
    );
}

#[tokio::test]
async fn resolve_forward_link_with_multiple_candidates_is_ambiguous() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    seed_provider_account(&store, GITHUB_HOST, "1001").await;
    seed_provider_account(&store, GITHUB_HOST, "1002").await;

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            assert_eq!(candidates.len(), 2);
        }
        other => panic!("expected Ambiguous, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_forward_link_deduplicates_identical_candidates_across_remotes() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let account_id = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    cache_provider_repository(&store, account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;

    let discovery =
        discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH), (GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.full_path, REPO_FULL_PATH);
        }
        other => panic!("expected Resolved, got {other:?}"),
    }
}

// see NGG-344: two remotes resolving to two genuinely different provider
// repositories under one account must be Ambiguous, not deduplicated away.
#[tokio::test]
async fn resolve_forward_link_with_two_remotes_to_different_provider_repositories_is_ambiguous() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    seed_provider_account(&store, GITHUB_HOST, "1001").await;

    let discovery =
        discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH), (GITHUB_HOST, OTHER_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            assert_eq!(candidates.len(), 2);
            let mut paths: Vec<&str> = candidates.iter().map(|c| c.full_path.as_str()).collect();
            paths.sort_unstable();
            assert_eq!(paths, vec![REPO_FULL_PATH, OTHER_FULL_PATH]);
        }
        other => panic!("expected Ambiguous, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_forward_link_uses_cached_provider_repository_to_disambiguate() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let cached_account = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    seed_provider_account(&store, GITHUB_HOST, "1002").await;
    cache_provider_repository(&store, cached_account.clone(), REPO_REMOTE_NUMBER, REPO_FULL_PATH)
        .await;

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.provider_account_id, cached_account.as_str());
        }
        other => panic!("expected Resolved via cache disambiguation, got {other:?}"),
    }
}

async fn seed_known_clone(store: &SqlStore, clone: &LocalClone) {
    let account_id = seed_provider_account(store, GITHUB_HOST, "1001").await;
    let repository_id = RecordId::generate().expect("record id");
    store
        .persist_repository_provider_link(
            RepositoryRecord {
                id: repository_id,
                canonical_git_dir: store::LocalDirectoryPath::parse(&clone.canonical_git_dir)
                    .expect("canonical git dir"),
                display_name: clone.display_name.clone(),
                last_opened_at: BASE_TIMESTAMP,
                pinned_rank: None,
            },
            cached_provider_repository(account_id, REPO_REMOTE_NUMBER, REPO_FULL_PATH),
            BASE_TIMESTAMP,
        )
        .await
        .expect("link seeded");
}

#[tokio::test]
async fn resolve_forward_link_reports_already_linked_elsewhere() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    seed_known_clone(&store, &clone).await;
    let account_id = store
        .find_provider_accounts_by_host(provider_host(GITHUB_HOST))
        .await
        .expect("accounts lookup")
        .remove(0)
        .id;
    cache_provider_repository(&store, account_id, OTHER_REPO_REMOTE_NUMBER, OTHER_FULL_PATH).await;

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, OTHER_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::AlreadyLinkedElsewhere { repository } => {
            assert_eq!(repository.full_path, OTHER_FULL_PATH);
        }
        other => panic!("expected AlreadyLinkedElsewhere, got {other:?}"),
    }
}

// see NGG-344: M3 - a different local clone (clone B) resolving to a
// provider repository already linked to a different local clone (clone A)
// must be typed, not a raw store validation error.
#[tokio::test]
async fn resolve_forward_link_reports_provider_repository_already_linked_from_a_different_clone() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let clone_b = local_clone(CLONE_B_NAME);
    seed_known_clone(&store, &clone).await;
    assert_ne!(
        clone_b.canonical_git_dir, clone.canonical_git_dir,
        "two independent clones must not share a repository identity"
    );

    let discovery = discovery_for(&clone_b, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::ProviderRepositoryAlreadyLinked { repository } => {
            assert_eq!(repository.full_path, REPO_FULL_PATH);
        }
        other => panic!("expected ProviderRepositoryAlreadyLinked, got {other:?}"),
    }

    let clone_b_directory = store::LocalDirectoryPath::parse(&clone_b.canonical_git_dir)
        .expect("clone b canonical git dir");
    let persisted = store
        .find_repository_by_canonical_git_dir(clone_b_directory)
        .await
        .expect("repository lookup");
    assert!(persisted.is_none(), "a refused link must leave no repository row behind");
}

#[tokio::test]
async fn resolve_reverse_link_finds_known_clone() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    seed_known_clone(&store, &clone).await;

    let outcome = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");

    match outcome {
        ReverseRepositoryLinkResolution::Resolved { local_repository_id } => {
            let id = RecordId::parse(&local_repository_id).expect("opaque local repository id");
            let repository = store
                .find_repository(id)
                .await
                .expect("repository lookup")
                .expect("stored repository");
            assert_eq!(repository.canonical_git_dir.as_str(), clone.canonical_git_dir);
            let response = serde_json::to_value(ReverseRepositoryLinkResolution::Resolved {
                local_repository_id,
            })
            .expect("serialized resolution");
            assert!(response.get("repoPath").is_none());
        }
        other => panic!("expected Resolved, got {other:?}"),
    }
}

#[tokio::test]
async fn reverse_link_id_resolves_only_through_an_admitted_worktree() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    seed_known_clone(&store, &clone).await;
    let resolution = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");
    let ReverseRepositoryLinkResolution::Resolved { local_repository_id } = resolution else {
        panic!("known clone must resolve to its opaque id");
    };
    assert_ne!(local_repository_id, clone.canonical_git_dir);

    let denied = resolve_local_repository_id_impl(&store, local_repository_id.clone())
        .await
        .expect_err("a stored id alone must not disclose a path");
    assert_eq!(denied.code, IpcErrorCode::RepositoryPathUnavailable);
    assert!(!denied.message.contains(&clone.canonical_git_dir));

    let missing = RecordId::generate().expect("missing id");
    let unknown = resolve_local_repository_id_impl(&store, missing.as_str().to_string()).await;
    assert!(unknown.is_err(), "an id without a repository row must fail");
    let forged = resolve_local_repository_id_impl(&store, clone.canonical_git_dir.clone()).await;
    assert!(forged.is_err(), "a path cannot be used as a repository id");

    let admitted_worktree = clone.worktree.canonicalize().expect("worktree root");
    let identity = repository_identity_from_directory(&admitted_worktree).expect("identity");
    grant_repository_to_scope(identity, &admitted_worktree, GrantSource::UserDialog)
        .expect("worktree grant");
    let resolved =
        resolve_local_repository_id_impl(&store, local_repository_id).await.expect("admitted root");
    assert_eq!(resolved, admitted_worktree.to_str().expect("UTF-8 root"));
    assert_ne!(resolved, clone.canonical_git_dir);
}

#[tokio::test]
async fn resolve_local_repository_id_preserves_unreadable_grant_errors() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_B_NAME);
    seed_known_clone(&store, &clone).await;
    let identity = repository_identity_from_directory(&clone.worktree).expect("worktree identity");
    let recorded_identity = identity.as_str().to_string();
    grant_repository_to_scope(identity, &clone.worktree, GrantSource::UserDialog)
        .expect("worktree grant");
    let local_directory =
        LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("canonical git directory");
    let repository = store
        .find_repository_by_canonical_git_dir(local_directory)
        .await
        .expect("repository query")
        .expect("repository record");
    std::fs::remove_dir_all(&clone.worktree).expect("remove admitted worktree");

    let error = resolve_local_repository_id_impl(&store, repository.id.as_str().to_string())
        .await
        .expect_err("an unreadable grant must preserve its admission error");

    assert_eq!(error.code, IpcErrorCode::RepositoryPathUnavailable);
    assert!(ngg::ipc::dispatch::remove_repository_grant(&recorded_identity).expect("remove grant"));
}

#[tokio::test]
async fn resolve_reverse_link_reports_not_local_when_repository_is_uncached() {
    let (_temp_dir, store) = setup_store().await;
    seed_provider_account(&store, GITHUB_HOST, "1001").await;

    let outcome = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");

    assert_eq!(outcome, ReverseRepositoryLinkResolution::NotLocal);

    let mismatched_port = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        CUSTOM_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("port-mismatched resolution");
    assert!(matches!(mismatched_port, ReverseRepositoryLinkResolution::UnconnectedHost { .. }));

    let https_on_ssh_port = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_SSH_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("HTTPS on port 22 resolves separately");
    assert!(matches!(https_on_ssh_port, ReverseRepositoryLinkResolution::UnconnectedHost { .. }));

    let ssh_default = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_SSH_PORT,
        true,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("SSH default port maps to the provider account");
    assert_eq!(ssh_default, ReverseRepositoryLinkResolution::NotLocal);
}

#[tokio::test]
async fn resolve_reverse_link_reports_unconnected_host_when_no_account_matches() {
    let (_temp_dir, store) = setup_store().await;

    let outcome = resolve_reverse_link(
        &store,
        provider_host(GITLAB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");

    match outcome {
        ReverseRepositoryLinkResolution::UnconnectedHost { host } => {
            assert_eq!(host, GITLAB_HOST);
        }
        other => panic!("expected UnconnectedHost, got {other:?}"),
    }
}

// see NGG-344: C1 - the account host is derived through the production path,
// never seeded as a literal, so an API-origin regression fails this test.
#[tokio::test]
async fn resolve_forward_link_matches_a_github_cloud_account_seeded_through_production_derivation()
{
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let derived_host = account_git_host(&scope).expect("derived provider host");

    let account_id = RecordId::generate().expect("record id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: derived_host.clone(),
            origin: format!("https://{}:443", derived_host.as_str()),
            remote_account_id: scope.account().as_str().to_string(),
            credential_reference: credential(GITHUB_ACCOUNT_ID),
            login: Some(ACCOUNT_LOGIN.to_string()),
        })
        .await
        .expect("provider account seeded");

    let remotes = vec![git_engine::RemoteEntry {
        name: "origin".to_string(),
        sanitized_url: GITHUB_CLONE_URL.to_string(),
    }];
    let (identities, failures) = partition_remote_identities(&remotes);
    assert_eq!(identities.len(), remotes.len(), "the clone URL must parse into one identity");
    assert!(failures.is_empty(), "the clone URL must not be reported as unrecognized");
    assert_eq!(
        provider_host(&identities[0].host),
        derived_host,
        "the git remote host and the derived account host must be the same key"
    );

    cache_provider_repository(
        &store,
        account_id.clone(),
        REPO_REMOTE_NUMBER,
        &identities[0].full_path,
    )
    .await;

    let full_path = identities[0].full_path.clone();
    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: clone.canonical_git_dir.clone(),
        identities,
        failures,
    };
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.provider_account_id, account_id.as_str());
            assert_eq!(repository.full_path, full_path);
        }
        other => panic!("expected Resolved against the derived account host, got {other:?}"),
    }
    assert!(outcome.unconnected_hosts.is_empty(), "the clone host must resolve to an account");
}

// see NGG-344: M3 - several cached matches narrow the ambiguity; the wider
// unverified candidate list must not be handed back in their place.
#[tokio::test]
async fn resolve_forward_link_with_several_cached_matches_offers_only_the_narrowed_candidates() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let first_cached = seed_provider_account(&store, GITHUB_HOST, "1001").await;
    let second_cached = seed_provider_account(&store, GITHUB_HOST, "1002").await;
    seed_provider_account(&store, GITHUB_HOST, "1003").await;
    for account in [first_cached.clone(), second_cached.clone()] {
        cache_provider_repository(&store, account, REPO_REMOTE_NUMBER, REPO_FULL_PATH).await;
    }

    let connected = store
        .find_provider_accounts_by_host(provider_host(GITHUB_HOST))
        .await
        .expect("accounts lookup");
    assert_eq!(connected.len(), 3, "the narrowing must have a wider set to narrow from");

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Ambiguous { candidates } => {
            let mut offered: Vec<&str> =
                candidates.iter().map(|entry| entry.provider_account_id.as_str()).collect();
            offered.sort_unstable();
            let mut expected = vec![first_cached.as_str(), second_cached.as_str()];
            expected.sort_unstable();
            assert_eq!(offered, expected, "only the cache-narrowed accounts may be offered");
        }
        other => panic!("expected Ambiguous over the narrowed set, got {other:?}"),
    }
}

// see NGG-344: C2 - the row under test is written by the production cache
// registration with a numeric remote id, never by a fixture literal.
#[tokio::test]
async fn resolve_links_a_provider_repository_registered_through_the_pull_request_cache() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let registered =
        register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, REPO_FULL_PATH)
            .await;
    assert_eq!(registered.repository.full_path, REPO_FULL_PATH);
    assert!(
        !registered.repository.remote_repository_id.contains('/'),
        "the cache must persist the provider numeric id, not an owner/name"
    );
    identity::RemoteRepositoryId::new(&registered.repository.remote_repository_id)
        .expect("the persisted remote id must satisfy the provider contract");

    let remotes = vec![git_engine::RemoteEntry {
        name: "origin".to_string(),
        sanitized_url: GITHUB_CLONE_URL.to_string(),
    }];
    let (identities, failures) = partition_remote_identities(&remotes);
    assert_eq!(identities.len(), remotes.len(), "the clone URL must parse into one identity");
    assert!(failures.is_empty(), "the clone URL must not be reported as unrecognized");
    assert_eq!(
        identities[0].full_path, REPO_FULL_PATH,
        "the git remote and the registered repository must fold to one full path"
    );

    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: clone.canonical_git_dir.clone(),
        identities,
        failures,
    };
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");

    match outcome.resolution {
        ForwardRepositoryLinkResolution::Resolved { repository } => {
            assert_eq!(repository.provider_account_id, registered.account.id.as_str());
            assert_eq!(repository.full_path, REPO_FULL_PATH);
        }
        other => panic!("expected Resolved from the cache-registered row, got {other:?}"),
    }

    let reverse = resolve_reverse_link(
        &store,
        provider_host(GITHUB_HOST),
        DEFAULT_HTTPS_PORT,
        false,
        REPO_FULL_PATH.to_string(),
    )
    .await
    .expect("reverse resolution");
    match reverse {
        ReverseRepositoryLinkResolution::Resolved { local_repository_id } => {
            let id = RecordId::parse(&local_repository_id).expect("opaque local repository id");
            let repository = store
                .find_repository(id)
                .await
                .expect("repository lookup")
                .expect("stored repository");
            assert_eq!(repository.canonical_git_dir.as_str(), clone.canonical_git_dir);
        }
        other => panic!("expected the reverse link to resolve, got {other:?}"),
    }
}

// see NGG-344: C2 - an uncached remote must stay Unverified instead of
// fabricating a provider repository row keyed by owner/name.
#[tokio::test]
async fn no_forward_resolution_persists_an_owner_name_as_a_remote_repository_id() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let registered =
        register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, REPO_FULL_PATH)
            .await;

    let discovery = discovery_for(&clone, vec![(GITHUB_HOST, OTHER_FULL_PATH)]);
    let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");
    match outcome.resolution {
        ForwardRepositoryLinkResolution::Unverified { repository, .. } => {
            assert_eq!(repository.full_path, OTHER_FULL_PATH);
        }
        other => panic!("expected Unverified for an uncached remote, got {other:?}"),
    }

    let listing = store
        .list_provider_repositories(registered.account.id.clone())
        .await
        .expect("provider repositories listed");
    assert!(!listing.has_more, "the fixture must fit inside one page");
    assert_eq!(
        listing.repositories.len(),
        1,
        "an unverified resolution must not fabricate a provider repository row"
    );
    for record in &listing.repositories {
        assert!(
            !record.remote_repository_id.contains('/'),
            "a persisted remote repository id must never carry an owner/name"
        );
        identity::RemoteRepositoryId::new(&record.remote_repository_id)
            .expect("every persisted remote id must satisfy the provider contract");
    }
}

// see NGG-344: G1 - both worktrees of one repository share the admitted
// common dir, so they resolve to one repository row and one link.
#[tokio::test]
async fn two_worktrees_of_one_repository_resolve_to_one_repository_row_and_one_link() {
    let (_temp_dir, store) = setup_store().await;
    let clone = local_clone(CLONE_NAME);
    let linked_worktree = linked_worktree_identity(&clone, LINKED_WORKTREE_NAME);
    assert_eq!(
        linked_worktree, clone.canonical_git_dir,
        "every worktree of one repository must report the same identity"
    );

    let scope = github_cloud_scope(GITHUB_ACCOUNT_ID);
    let registered =
        register_through_pull_request_cache(&store, &scope, REPO_REMOTE_NUMBER, REPO_FULL_PATH)
            .await;

    let worktrees = [clone.canonical_git_dir.clone(), linked_worktree];
    assert_eq!(worktrees.len(), 2, "the test must resolve both worktrees");
    for canonical_git_dir in worktrees {
        let discovery = discovery_at(&canonical_git_dir, vec![(GITHUB_HOST, REPO_FULL_PATH)]);
        let outcome = resolve_forward_link(&store, discovery).await.expect("forward resolution");
        match outcome.resolution {
            ForwardRepositoryLinkResolution::Resolved { repository } => {
                assert_eq!(repository.full_path, REPO_FULL_PATH);
            }
            other => panic!("expected Resolved for every worktree, got {other:?}"),
        }
    }

    let repositories = store.list_repositories().await.expect("repositories listed");
    assert_eq!(repositories.len(), 1, "two worktrees must share one repository row");
    assert_eq!(repositories[0].canonical_git_dir.as_str(), clone.canonical_git_dir);

    let link = store
        .find_repository_provider_link_by_provider_repository(registered.repository.id.clone())
        .await
        .expect("link lookup")
        .expect("the registered provider repository must be linked");
    assert_eq!(link.local_repository_id, repositories[0].id);
}

use ngg::provider_commands::ProviderService;
use ngg::repository_provider_link_commands::resolve_review_tab_repository_impl;
use providers::contract::auth::{ApiCredentialStore, ApiToken};
use providers::contract::identity::AccountScope;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};

#[derive(Default)]
struct Credentials {
    present: std::sync::Mutex<std::collections::HashSet<String>>,
    loaded: std::sync::Mutex<Vec<String>>,
}
impl ApiCredentialStore for Credentials {
    fn load(&self, scope: &AccountScope) -> shared_errors::Result<ApiToken> {
        self.loaded.lock().unwrap().push(scope.id());
        if !self.present.lock().unwrap().contains(&scope.id()) {
            return Err(shared_errors::Error::Provider {
                provider: "fixture".into(),
                detail: "API credential is not connected".into(),
            });
        }
        ApiToken::new("fixture-credential-never-in-profile")
    }
    fn save(&self, scope: &AccountScope, _token: &ApiToken) -> shared_errors::Result<()> {
        self.present.lock().unwrap().insert(scope.id());
        Ok(())
    }
    fn disconnect(&self, scope: &AccountScope) -> shared_errors::Result<()> {
        self.present.lock().unwrap().remove(&scope.id());
        Ok(())
    }
}

async fn setup_provider(temp_dir: &tempfile::TempDir, connection_id: &str) -> ProviderService {
    let app_data_dir = temp_dir.path().join("app_data");
    let database =
        Arc::new(store::open_peer_sql_store(&app_data_dir).expect("provider durable store opened"));
    let credentials = Arc::new(Credentials::default());
    credentials
        .present
        .lock()
        .expect("credentials lock")
        .insert(github_cloud_scope(GITHUB_ACCOUNT_ID).id());

    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: connection_id.to_string(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: GITHUB_ACCOUNT_ID.into(),
            login: ACCOUNT_LOGIN.into(),
            api_origin: InstanceOrigin::parse(api_origin(
                providers::contract::identity::ProviderKind::GitHub,
            ))
            .expect("api origin")
            .canonical(),
            web_origin: InstanceOrigin::parse(web_origin(
                providers::contract::identity::ProviderKind::GitHub,
            ))
            .expect("web origin")
            .canonical(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::OAuth,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(database.as_ref(), &profile).expect("provider profile inserted");

    let service = ProviderService::with_credentials(
        database,
        Arc::new(
            open_app_sql_store(&temp_dir.path().join(PROVIDER_SQL_DIRECTORY))
                .expect("provider sql store opened"),
        ),
        credentials,
    )
    .expect("provider service created");
    service.restore().await.expect("provider service restored");
    service
}

#[tokio::test]
async fn resolved_review_repository_computes_an_anchor_from_its_admitted_worktree() {
    let (root, store) = setup_store().await;
    let connection_id = github_cloud_scope(GITHUB_ACCOUNT_ID).id();
    let remote_id = "remote-123";
    let provider = setup_provider(&root, &connection_id).await;

    let account = ProviderAccountRecord {
        id: RecordId::generate().expect("record id"),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: provider_host(GITHUB_HOST),
        origin: format!("https://{}:443", GITHUB_HOST),
        remote_account_id: GITHUB_ACCOUNT_ID.into(),
        credential_reference: credential(GITHUB_ACCOUNT_ID),
        login: Some(ACCOUNT_LOGIN.into()),
    };
    store.upsert_provider_account(account.clone()).await.expect("account inserted");

    let repo_id = RecordId::generate().expect("record id");
    let provider_repository = ProviderRepositoryRecord {
        id: repo_id.clone(),
        provider_account_id: account.id,
        remote_repository_id: remote_id.into(),
        display_name: "gitvane".into(),
        full_path: REPO_FULL_PATH.into(),
    };
    store
        .upsert_provider_repository(provider_repository.clone())
        .await
        .expect("provider repository inserted");

    let clone = local_clone(CLONE_NAME);
    let repository = git2::Repository::open(&clone.worktree).expect("git repository reopened");
    repository.remote("origin", GITHUB_CLONE_URL).expect("matching remote configured");
    let head_oid = commit_file(&repository, &clone.worktree, "review.txt");
    drop(repository);
    let admitted_worktree = clone.worktree.canonicalize().expect("canonical worktree");
    let identity =
        repository_identity_from_directory(&admitted_worktree).expect("worktree identity");
    grant_repository_to_scope(identity, &admitted_worktree, GrantSource::UserDialog)
        .expect("worktree admitted");

    let local = RepositoryRecord {
        id: RecordId::generate().expect("record id"),
        canonical_git_dir: LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("path"),
        display_name: clone.display_name.clone(),
        last_opened_at: 0,
        pinned_rank: None,
    };

    store
        .persist_repository_provider_link(local.clone(), provider_repository, BASE_TIMESTAMP)
        .await
        .expect("link inserted");

    let resolution = resolve_review_tab_repository_impl(
        &store,
        &provider,
        connection_id.clone(),
        remote_id.into(),
    )
    .await
    .expect("resolution successful");

    assert_eq!(resolution.local_repository_id, local.id.as_str());
    assert_eq!(resolution.repo_path, admitted_worktree.to_str().expect("utf-8 worktree"));
    assert_ne!(resolution.repo_path, clone.canonical_git_dir);

    let persisted = store
        .find_repository(local.id.clone())
        .await
        .expect("repository lookup")
        .expect("persisted repository");
    assert_eq!(persisted.canonical_git_dir.as_str(), clone.canonical_git_dir);

    let line = NonZeroU32::new(2).expect("non-zero line");
    let digest = compute_anchor_context_hash(AnchorContextHashRequest {
        repo_path: resolution.repo_path,
        file_path: "review.txt".into(),
        side: DiffSide::New,
        line_start: line,
        line_end: line,
        base_oid: head_oid.clone(),
        head_oid,
    })
    .await
    .expect("anchor hash");
    assert_eq!(digest.len(), ANCHOR_DIGEST_LEN);
}

#[tokio::test]
async fn gui_relink_waits_for_cli_repository_submission_guard() {
    if common::delegated_to_isolated_process(GUI_RELINK_LEASE_TEST) {
        return;
    }
    common::initialize_desktop_workers();
    let (_root, store) = setup_store().await;
    let account_id = RecordId::generate().expect("account id");
    let origin = InstanceOrigin::parse("https://github.com").expect("provider origin");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: provider_host(GITHUB_HOST),
            origin: origin.canonical(),
            remote_account_id: GITHUB_ACCOUNT_ID.to_owned(),
            credential_reference: credential(GITHUB_ACCOUNT_ID),
            login: Some(ACCOUNT_LOGIN.to_owned()),
        })
        .await
        .expect("provider account stored");
    let first = ProviderRepositoryRecord {
        id: RecordId::generate().expect("first repository id"),
        provider_account_id: account_id.clone(),
        remote_repository_id: "first".to_owned(),
        display_name: "first".to_owned(),
        full_path: OTHER_FULL_PATH.to_owned(),
    };
    let second = ProviderRepositoryRecord {
        id: RecordId::generate().expect("second repository id"),
        provider_account_id: account_id,
        remote_repository_id: "second".to_owned(),
        display_name: "second".to_owned(),
        full_path: REPO_FULL_PATH.to_owned(),
    };
    store.upsert_provider_repository(first.clone()).await.expect("first cached");
    store.upsert_provider_repository(second.clone()).await.expect("second cached");
    let clone = local_clone(CLONE_NAME);
    let git_repository = git2::Repository::open(&clone.worktree).expect("checkout reopened");
    git_repository.remote("origin", GITHUB_CLONE_URL).expect("matching remote configured");
    let local = RepositoryRecord {
        id: RecordId::generate().expect("local repository id"),
        canonical_git_dir: LocalDirectoryPath::parse(&clone.canonical_git_dir)
            .expect("local directory"),
        display_name: CLONE_NAME.to_owned(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: None,
    };
    store
        .persist_repository_provider_link(local.clone(), first, BASE_TIMESTAMP)
        .await
        .expect("initial link");
    let admitted = clone.worktree.canonicalize().expect("checkout canonicalized");
    let repository_identity =
        repository_identity_from_directory(&admitted).expect("checkout identity");
    grant_repository_to_scope(repository_identity, &admitted, GrantSource::UserDialog)
        .expect("GUI grant");
    let cli = gitvane_cli::target::Local::open(
        admitted.clone(),
        admitted.clone(),
        admitted.clone(),
        false,
        false,
        None,
    )
    .expect("CLI repository");
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let blocker = tokio::spawn(async move {
        cli.stack_mutation(
            workspace_runtime::jobs::MutationInterruption::Unsupported,
            move |_, _| -> shared_errors::Result<()> {
                started.send(()).expect("lease acquired");
                held.recv().expect("lease released");
                Ok(())
            },
        )
        .await
    });
    ready.await.expect("CLI mutation started");
    let identity = gitvane_core::review_drafts::ConnectedAccountIdentity {
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: provider_host(GITHUB_HOST),
        origin,
        remote_account_id: GITHUB_ACCOUNT_ID.to_owned(),
    };
    let repo_path = admitted.to_str().expect("checkout path").to_owned();
    let mut relink = tokio::spawn(link_review_tab_repository_impl(
        repo_path,
        "connection".to_owned(),
        second.remote_repository_id.clone(),
        Arc::clone(&store),
        identity,
    ));
    let blocked = tokio::time::timeout(GUI_RELINK_LEASE_WAIT, &mut relink).await.is_err();
    let current = store
        .find_repository_provider_link_by_local_repository(local.id.clone())
        .await
        .expect("link lookup")
        .expect("link retained");
    let unchanged = current.provider_repository_id != second.id;
    release.send(()).expect("release CLI mutation");
    blocker.await.expect("CLI task").expect("CLI mutation");
    relink.await.expect("GUI task").expect("GUI relink");
    assert!(blocked, "GUI relink crossed the CLI repository guard");
    assert!(unchanged, "GUI relink wrote before the CLI guard was released");
    let current = store
        .find_repository_provider_link_by_local_repository(local.id)
        .await
        .expect("relinked lookup")
        .expect("relinked checkout");
    assert_eq!(current.provider_repository_id, second.id);
}

#[tokio::test]
async fn gui_auto_link_waits_for_cli_repository_submission_guard() {
    if common::delegated_to_isolated_process(GUI_AUTO_LINK_LEASE_TEST) {
        return;
    }
    common::initialize_desktop_workers();
    let (root, store) = setup_store().await;
    let connection_id = github_cloud_scope(GITHUB_ACCOUNT_ID).id();
    let provider = Arc::new(setup_provider(&root, &connection_id).await);
    let account_id = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: provider_host(GITHUB_HOST),
            origin: InstanceOrigin::parse("https://github.com")
                .expect("provider origin")
                .canonical(),
            remote_account_id: GITHUB_ACCOUNT_ID.to_owned(),
            credential_reference: credential(GITHUB_ACCOUNT_ID),
            login: Some(ACCOUNT_LOGIN.to_owned()),
        })
        .await
        .expect("provider account stored");
    let cached = ProviderRepositoryRecord {
        id: RecordId::generate().expect("provider repository id"),
        provider_account_id: account_id,
        remote_repository_id: "auto-link".to_owned(),
        display_name: CLONE_NAME.to_owned(),
        full_path: REPO_FULL_PATH.to_owned(),
    };
    store.upsert_provider_repository(cached.clone()).await.expect("provider repository cached");
    let clone = local_clone(CLONE_NAME);
    let git_repository = git2::Repository::open(&clone.worktree).expect("checkout reopened");
    git_repository.remote("origin", GITHUB_CLONE_URL).expect("matching remote configured");
    let local = RepositoryRecord {
        id: RecordId::generate().expect("local repository id"),
        canonical_git_dir: LocalDirectoryPath::parse(&clone.canonical_git_dir)
            .expect("local directory"),
        display_name: CLONE_NAME.to_owned(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: None,
    };
    store.upsert_repository(local.clone()).await.expect("local repository stored");
    store::record_authorized_repository(
        &store,
        store::DurableGrantee::Gui,
        &clone.canonical_git_dir,
        clone.worktree.to_str().expect("checkout path"),
    )
    .expect("GUI grant stored");
    let admitted = clone.worktree.canonicalize().expect("checkout canonicalized");
    let repository_identity =
        repository_identity_from_directory(&admitted).expect("checkout identity");
    grant_repository_to_scope(repository_identity, &admitted, GrantSource::UserDialog)
        .expect("GUI grant");
    let cli = gitvane_cli::target::Local::open(
        admitted.clone(),
        admitted.clone(),
        admitted.clone(),
        false,
        false,
        None,
    )
    .expect("CLI repository");
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let blocker = tokio::spawn(async move {
        cli.stack_mutation(
            workspace_runtime::jobs::MutationInterruption::Unsupported,
            move |_, _| -> shared_errors::Result<()> {
                started.send(()).expect("lease acquired");
                held.recv().expect("lease released");
                Ok(())
            },
        )
        .await
    });
    ready.await.expect("CLI mutation started");
    let mut link = tokio::spawn({
        let store = Arc::clone(&store);
        let provider = Arc::clone(&provider);
        let remote_id = cached.remote_repository_id.clone();
        async move {
            resolve_review_tab_repository_impl(&store, &provider, connection_id, remote_id).await
        }
    });
    let blocked = tokio::time::timeout(GUI_RELINK_LEASE_WAIT, &mut link).await.is_err();
    let unchanged = store
        .find_repository_provider_link_by_provider_repository(cached.id.clone())
        .await
        .expect("link lookup")
        .is_none();
    release.send(()).expect("release CLI mutation");
    blocker.await.expect("CLI task").expect("CLI mutation");
    let resolved = link.await.expect("GUI task").expect("auto link");
    assert!(blocked, "GUI auto link crossed the CLI repository guard");
    assert!(unchanged, "GUI auto link wrote before the CLI guard was released");
    assert_eq!(resolved.local_repository_id, local.id.as_str());
    let persisted = store
        .find_repository_provider_link_by_provider_repository(cached.id)
        .await
        .expect("persisted link lookup")
        .expect("auto link persisted");
    assert_eq!(persisted.local_repository_id, local.id);
}

#[tokio::test]
async fn gui_forward_link_waits_for_cli_repository_submission_guard() {
    if common::delegated_to_isolated_process(GUI_FORWARD_LINK_LEASE_TEST) {
        return;
    }
    common::initialize_desktop_workers();
    let (_root, store) = setup_store().await;
    let account_id = RecordId::generate().expect("account id");
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: account_id.clone(),
            provider_kind: StoredProviderKind::GitHub,
            deployment: StoredDeployment::Cloud,
            host: provider_host(GITHUB_HOST),
            origin: InstanceOrigin::parse("https://github.com")
                .expect("provider origin")
                .canonical(),
            remote_account_id: GITHUB_ACCOUNT_ID.to_owned(),
            credential_reference: credential(GITHUB_ACCOUNT_ID),
            login: Some(ACCOUNT_LOGIN.to_owned()),
        })
        .await
        .expect("provider account stored");
    let cached = ProviderRepositoryRecord {
        id: RecordId::generate().expect("provider repository id"),
        provider_account_id: account_id,
        remote_repository_id: "forward-link".to_owned(),
        display_name: CLONE_NAME.to_owned(),
        full_path: REPO_FULL_PATH.to_owned(),
    };
    store.upsert_provider_repository(cached.clone()).await.expect("provider repository cached");
    let clone = local_clone(CLONE_NAME);
    let git_repository = git2::Repository::open(&clone.worktree).expect("checkout reopened");
    git_repository.remote("origin", GITHUB_CLONE_URL).expect("matching remote configured");
    let local = RepositoryRecord {
        id: RecordId::generate().expect("local repository id"),
        canonical_git_dir: LocalDirectoryPath::parse(&clone.canonical_git_dir)
            .expect("local directory"),
        display_name: CLONE_NAME.to_owned(),
        last_opened_at: BASE_TIMESTAMP,
        pinned_rank: None,
    };
    store.upsert_repository(local.clone()).await.expect("local repository stored");
    let admitted = clone.worktree.canonicalize().expect("checkout canonicalized");
    let repository_identity =
        repository_identity_from_directory(&admitted).expect("checkout identity");
    grant_repository_to_scope(repository_identity, &admitted, GrantSource::UserDialog)
        .expect("GUI grant");
    let cli = gitvane_cli::target::Local::open(
        admitted.clone(),
        admitted.clone(),
        admitted.clone(),
        false,
        false,
        None,
    )
    .expect("CLI repository");
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let blocker = tokio::spawn(async move {
        cli.stack_mutation(
            workspace_runtime::jobs::MutationInterruption::Unsupported,
            move |_, _| -> shared_errors::Result<()> {
                started.send(()).expect("lease acquired");
                held.recv().expect("lease released");
                Ok(())
            },
        )
        .await
    });
    ready.await.expect("CLI mutation started");
    let mut link = tokio::spawn(resolve_local_repository_provider_link_impl(
        admitted.to_str().expect("checkout path").to_owned(),
        Arc::clone(&store),
    ));
    let blocked = tokio::time::timeout(GUI_RELINK_LEASE_WAIT, &mut link).await.is_err();
    let unchanged = store
        .find_repository_provider_link_by_provider_repository(cached.id.clone())
        .await
        .expect("link lookup")
        .is_none();
    release.send(()).expect("release CLI mutation");
    blocker.await.expect("CLI task").expect("CLI mutation");
    let resolved = link.await.expect("GUI task").expect("forward link");
    assert!(blocked, "GUI forward link crossed the CLI repository guard");
    assert!(unchanged, "GUI forward link wrote before the CLI guard was released");
    assert!(matches!(resolved.resolution, ForwardRepositoryLinkResolution::Resolved { .. }));
    let persisted = store
        .find_repository_provider_link_by_provider_repository(cached.id)
        .await
        .expect("persisted link lookup")
        .expect("forward link persisted");
    assert_eq!(persisted.local_repository_id, local.id);
}

#[tokio::test]
async fn linked_review_repository_without_a_live_grant_is_refused() {
    if common::delegated_to_isolated_process(UNADMITTED_LINK_TEST) {
        return;
    }
    let (root, store) = setup_store().await;
    let connection_id = github_cloud_scope(GITHUB_ACCOUNT_ID).id();
    let remote_id = "remote-unadmitted";
    let provider = setup_provider(&root, &connection_id).await;

    let account = ProviderAccountRecord {
        id: RecordId::generate().expect("record id"),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: provider_host(GITHUB_HOST),
        origin: format!("https://{}:443", GITHUB_HOST),
        remote_account_id: GITHUB_ACCOUNT_ID.into(),
        credential_reference: credential(GITHUB_ACCOUNT_ID),
        login: Some(ACCOUNT_LOGIN.into()),
    };
    store.upsert_provider_account(account.clone()).await.expect("account inserted");

    let provider_repository = ProviderRepositoryRecord {
        id: RecordId::generate().expect("record id"),
        provider_account_id: account.id,
        remote_repository_id: remote_id.into(),
        display_name: "gitvane".into(),
        full_path: REPO_FULL_PATH.into(),
    };
    store
        .upsert_provider_repository(provider_repository.clone())
        .await
        .expect("provider repository inserted");

    let other = local_clone("admitted-other");
    let other_worktree = other.worktree.canonicalize().expect("canonical worktree");
    let other_identity =
        repository_identity_from_directory(&other_worktree).expect("worktree identity");
    grant_repository_to_scope(other_identity, &other_worktree, GrantSource::UserDialog)
        .expect("other worktree admitted");

    let clone = local_clone("unadmitted");
    let local = RepositoryRecord {
        id: RecordId::generate().expect("record id"),
        canonical_git_dir: LocalDirectoryPath::parse(&clone.canonical_git_dir).expect("path"),
        display_name: clone.display_name,
        last_opened_at: 0,
        pinned_rank: None,
    };
    store
        .persist_repository_provider_link(local, provider_repository, BASE_TIMESTAMP)
        .await
        .expect("link inserted");

    let error =
        resolve_review_tab_repository_impl(&store, &provider, connection_id, remote_id.into())
            .await
            .expect_err("unadmitted repository refused");

    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
}

#[tokio::test]
async fn resolve_review_tab_repository_fails_when_repository_not_local() {
    let (root, store) = setup_store().await;
    let connection_id = github_cloud_scope(GITHUB_ACCOUNT_ID).id();
    let remote_id = "remote-123";
    let provider = setup_provider(&root, &connection_id).await;

    let account = ProviderAccountRecord {
        id: RecordId::generate().expect("record id"),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: provider_host(GITHUB_HOST),
        origin: format!("https://{}:443", GITHUB_HOST),
        remote_account_id: GITHUB_ACCOUNT_ID.into(),
        credential_reference: credential(GITHUB_ACCOUNT_ID),
        login: Some(ACCOUNT_LOGIN.into()),
    };
    store.upsert_provider_account(account.clone()).await.expect("account inserted");

    store
        .upsert_provider_repository(ProviderRepositoryRecord {
            id: RecordId::generate().expect("record id"),
            provider_account_id: account.id,
            remote_repository_id: remote_id.into(),
            display_name: "gitvane".into(),
            full_path: REPO_FULL_PATH.into(),
        })
        .await
        .expect("provider repository inserted");

    let error = resolve_review_tab_repository_impl(
        &store,
        &provider,
        connection_id.clone(),
        remote_id.into(),
    )
    .await
    .expect_err("resolution should fail");

    assert!(
        error
            .message
            .contains(gitvane_core::repository_provider_links::REVIEW_TAB_RESOLUTION_OPERATION)
    );
    assert!(
        error.message.contains(gitvane_core::repository_provider_links::REVIEW_TAB_NO_LOCAL_LINK)
    );
}

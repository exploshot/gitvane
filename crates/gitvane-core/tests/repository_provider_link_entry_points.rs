#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use gitvane_core::provider_service::ProviderService;
use gitvane_core::repository_provider_links::resolve_ownership_provider_kind;
use gitvane_core::repository_provider_links::{
    LocalRepositoryIdResolution, RemoteBranchReviewSnapshot, resolve_local_repository_id,
    snapshot_remote_branch_review_at,
};
#[cfg(unix)]
use gitvane_core::repository_provider_links::{
    checked_admitted_repository_link_discovery, checked_relink_repository_link_discovery,
    discover_admitted_repository_link, repository_link_discovery,
};
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::RemoteBranchReviewUnavailableReason;
use shared_types::provider::ProviderKind;
use std::sync::Arc;
use store::{LocalDirectoryPath, RecordId, RepositoryRecord, open_app_sql_store};
#[cfg(unix)]
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const REMOTE_URL: &str = "https://github.com/team/project.git";
const LOCAL_REPOSITORY_WORKTREE_UNAVAILABLE: &str = "local repository has no available worktree";
const INVALID_REMOTE_REF: &str = "refs/heads/topic";
#[cfg(unix)]
const REPLACED_CHECKOUT: &str = "checkout";
#[cfg(unix)]
const DISPLACED_CHECKOUT: &str = "displaced";
#[cfg(unix)]
const REMOTE_NAME: &str = "origin";
#[cfg(unix)]
const FOREIGN_REMOTE_URL: &str = "https://github.com/foreign/checkout.git";
const UNRECOGNIZED_REMOTE_URL: &str = "not-a-provider-remote";
const CUSTOM_GITLAB_REMOTE_URL: &str = "https://gitlab.corp.test/team/project.git";
const CUSTOM_GITLAB_ORIGIN: &str = "https://gitlab.corp.test:443";
const CREDENTIAL_REFERENCE: &str =
    "keychain:owner-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test]
async fn ownership_provider_kind_uses_connected_self_hosted_account() {
    let directory = tempfile::tempdir().expect("temporary store directory");
    let store = open_app_sql_store(directory.path()).expect("store opened");
    store
        .upsert_provider_account(store::ProviderAccountRecord {
            id: RecordId::generate().expect("account id"),
            provider_kind: store::StoredProviderKind::GitLab,
            deployment: store::StoredDeployment::SelfHosted,
            host: store::ProviderHost::parse("gitlab.corp.test").expect("provider host"),
            origin: CUSTOM_GITLAB_ORIGIN.to_owned(),
            remote_account_id: "team".to_owned(),
            credential_reference: store::CredentialReference::parse(CREDENTIAL_REFERENCE)
                .expect("credential reference"),
            login: None,
        })
        .await
        .expect("account stored");
    let remote = [shared_types::RemoteEntry {
        name: "origin".to_owned(),
        sanitized_url: CUSTOM_GITLAB_REMOTE_URL.to_owned(),
    }];
    assert_eq!(
        resolve_ownership_provider_kind(&store, &remote).await.expect("account kind resolved"),
        Some(ProviderKind::GitLab)
    );
    let conflicting = [
        remote[0].clone(),
        shared_types::RemoteEntry {
            name: "mirror".to_owned(),
            sanitized_url: REMOTE_URL.to_owned(),
        },
    ];
    assert_eq!(
        resolve_ownership_provider_kind(&store, &conflicting)
            .await
            .expect("mixed account and cloud remotes resolved"),
        None
    );
}

#[cfg(unix)]
#[test]
fn relink_discovery_uses_checked_directory_when_checkout_swaps_before_git_open() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let checkout = directory.path().join(REPLACED_CHECKOUT);
    let displaced = directory.path().join(DISPLACED_CHECKOUT);
    let foreign = directory.path().join("foreign");
    let repository = git2::Repository::init(&checkout).expect("repository initialized");
    repository.remote(REMOTE_NAME, REMOTE_URL).expect("remote configured");
    let replacement = git2::Repository::init(&foreign).expect("foreign repository initialized");
    replacement.remote(REMOTE_NAME, FOREIGN_REMOTE_URL).expect("foreign remote configured");
    let expected_git_dir = repository.path().canonicalize().expect("git directory");
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&checkout).expect("checkout identity");
    scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("checkout granted");
    let admission = scope.admit(&checkout).expect("checkout admitted");
    drop(repository);
    drop(replacement);

    let remotes = admission
        .with_checked_directory(|checked_directory| {
            std::fs::rename(&checkout, &displaced).expect("admitted checkout displaced");
            std::fs::rename(&foreign, &checkout).expect("foreign checkout installed");
            git_engine::list_remote_url_views_pinned(checked_directory).map(|views| views.effective)
        })
        .expect("pinned remotes discovered");
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, REMOTE_NAME);
    assert_eq!(remotes[0].sanitized_url, REMOTE_URL);
    assert!(matches!(
        discover_admitted_repository_link(&admission, &expected_git_dir),
        Err(Error::RepositoryPathUnavailable { path }) if path == checkout
    ));

    std::fs::rename(&checkout, &foreign).expect("foreign checkout restored");
    std::fs::rename(&displaced, &checkout).expect("admitted checkout restored");
    let restored =
        checked_admitted_repository_link_discovery(&scope, &admission, &expected_git_dir)
            .expect("restored checkout discovered");
    assert_eq!(restored.identities.len(), 1);
    assert_eq!(restored.identities[0].full_path, "team/project");
}

#[cfg(unix)]
#[test]
fn relink_recheck_refuses_replaced_worktree_with_the_original_git_directory() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let checkout = directory.path().join(REPLACED_CHECKOUT);
    let displaced = directory.path().join(DISPLACED_CHECKOUT);
    let repository = git2::Repository::init(&checkout).expect("repository initialized");
    repository.remote(REMOTE_NAME, REMOTE_URL).expect("remote configured");
    let expected_git_dir = repository.path().canonicalize().expect("git directory");
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&checkout).expect("checkout identity");
    scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("checkout granted");
    let admission = scope.admit(&checkout).expect("checkout admitted");
    let admitted = checked_relink_repository_link_discovery(&scope, &checkout, &expected_git_dir)
        .expect("admitted checkout discovery");
    assert_eq!(admitted.identities.len(), 1);
    drop(repository);

    std::fs::rename(&checkout, &displaced).expect("admitted directory displaced");
    std::fs::create_dir(&checkout).expect("replacement directory created");
    std::fs::rename(displaced.join(".git"), checkout.join(".git"))
        .expect("original git directory moved into replacement");

    let unchecked = repository_link_discovery(
        &checkout,
        &git_engine::repository_identity(checkout.to_str().expect("checkout path"))
            .expect("replacement repository identity"),
    )
    .expect("unadmitted replacement remains discoverable");
    assert_eq!(unchecked.identities.len(), 1);
    assert!(matches!(
        checked_admitted_repository_link_discovery(&scope, &admission, &expected_git_dir),
        Err(Error::RepositoryNotInSession { .. })
    ));
    assert!(matches!(
        checked_relink_repository_link_discovery(&scope, &checkout, &expected_git_dir),
        Err(Error::RepositoryNotInSession { .. })
    ));
}

#[tokio::test]
async fn local_id_resolution_validates_the_stored_repository_worktree() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let repository =
        git2::Repository::init(directory.path().join("project")).expect("repository initialized");
    let id = RecordId::generate().expect("repository id");
    let git_dir = LocalDirectoryPath::parse(repository.path().to_str().expect("git directory"))
        .expect("local directory");
    store
        .seed_repository(RepositoryRecord {
            id: id.clone(),
            canonical_git_dir: git_dir,
            display_name: "project".to_string(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("repository stored");

    let resolved = resolve_local_repository_id(&store, id.as_str()).await.expect("resolved path");
    drop(repository);
    std::fs::remove_dir_all(directory.path().join("project")).expect("remove worktree");
    let unavailable =
        resolve_local_repository_id(&store, id.as_str()).await.expect("unavailable resolution");

    assert_eq!(
        unavailable,
        LocalRepositoryIdResolution::Unavailable { reason: LOCAL_REPOSITORY_WORKTREE_UNAVAILABLE }
    );
    assert_eq!(
        serde_json::to_value(&unavailable).expect("serialized resolution"),
        serde_json::json!({"kind": "unavailable", "reason": LOCAL_REPOSITORY_WORKTREE_UNAVAILABLE})
    );
    assert_eq!(
        resolved,
        LocalRepositoryIdResolution::Resolved {
            repo_path: directory.path().join("project").to_str().expect("path").to_string()
        }
    );
}

#[test]
fn invalid_remote_reference_is_a_typed_unavailable_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository initialized");

    let snapshot =
        snapshot_remote_branch_review_at(repository.path(), INVALID_REMOTE_REF.to_string())
            .expect("snapshot resolution");

    assert!(matches!(
        snapshot,
        gitvane_core::repository_provider_links::RemoteBranchReviewSnapshotOutcome::Unavailable(
            RemoteBranchReviewUnavailableReason::InvalidRemoteReference
        )
    ));
}

#[tokio::test]
async fn provider_target_resolution_uses_the_selected_remote_and_registered_accounts() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let provider =
        ProviderService::new(Arc::clone(&store), Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("provider service");
    let mut snapshot = RemoteBranchReviewSnapshot {
        canonical_git_dir: String::new(),
        remote_ref_name: String::new(),
        remote_url: REMOTE_URL.to_owned(),
        source_branch: String::new(),
        observed_oid: String::new(),
    };

    let recognized =
        gitvane_core::repository_provider_links::resolve_remote_branch_review_provider_target(
            &store, &provider, &snapshot,
        )
        .await;
    let identity = providers::parse_remote_repository_identity(&snapshot.remote_url)
        .expect("recognized remote identity");
    let with_accounts = gitvane_core::repository_provider_links::resolve_remote_branch_review_provider_target_with_accounts(
        &store,
        &provider,
        &snapshot,
        identity,
        Vec::new(),
    )
    .await;

    assert!(matches!(
        recognized,
        Ok(Err(RemoteBranchReviewUnavailableReason::DisconnectedAccount))
    ));
    assert!(matches!(
        with_accounts,
        Ok(Err(RemoteBranchReviewUnavailableReason::DisconnectedAccount))
    ));

    snapshot.remote_url = UNRECOGNIZED_REMOTE_URL.to_owned();
    let unrecognized =
        gitvane_core::repository_provider_links::resolve_remote_branch_review_provider_target(
            &store, &provider, &snapshot,
        )
        .await;

    assert!(matches!(
        unrecognized,
        Ok(Err(RemoteBranchReviewUnavailableReason::UnrecognizedSelectedRemote))
    ));
}

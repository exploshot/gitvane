#![cfg(unix)]

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use git2::{Repository, Signature, WorktreeAddOptions};
use shared_errors::Error;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::repository_watch::RepositoryWatchService;

const WATCH_EVENT_DEADLINE: Duration = Duration::from_secs(10);
const EXPECTED_WORKTREES: usize = 2;

#[tokio::test]
async fn linked_worktree_commit_refreshes_selected_repository_and_loss_is_unavailable() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let linked = root.path().join("linked");
    let repository = Repository::init(&checkout).expect("repository");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("tree lookup");
    let initial = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let parent = repository.find_commit(initial).expect("initial lookup");
    let branch = repository.branch("linked", &parent, false).expect("linked branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");

    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&checkout).expect("repository identity");
    scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("repository grant");
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let services = ReadServices::default();
    let initial_token = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        checkout.clone(),
        ReadOperation::ChangeToken {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("initial token")
    .into_change_token()
    .expect("token result");

    let (sender, receiver) = mpsc::channel();
    let watcher = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| Error::Ipc { detail: error.to_string() })
    });
    watcher.reset_owner("main", "main").expect("watch owner");
    let request =
        watcher.begin_subscription("main", "main").expect("watch request").expect("active owner");
    watcher
        .subscribe("main", request, checkout.to_str().expect("checkout path"), 1)
        .expect("watch subscription");

    let linked_repository = Repository::open(&linked).expect("linked repository");
    let tree = linked_repository.find_tree(tree_id).expect("linked tree");
    let parent = linked_repository.find_commit(initial).expect("linked parent");
    let updated = linked_repository
        .commit(Some("HEAD"), &signature, &signature, "linked update", &tree, &[&parent])
        .expect("linked commit");
    let event = receiver.recv_timeout(WATCH_EVENT_DEADLINE).expect("watch invalidation");
    assert!(event.error.is_none());
    assert!(event.unavailable_reason.is_none());

    let refreshed_token = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        checkout.clone(),
        ReadOperation::ChangeToken {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("refreshed token")
    .into_change_token()
    .expect("refreshed token result");
    assert_ne!(initial_token, refreshed_token);

    let worktrees = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        checkout.clone(),
        ReadOperation::Worktrees {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("refreshed worktrees")
    .into_list_worktrees()
    .expect("worktree result");
    assert_eq!(worktrees.len(), EXPECTED_WORKTREES);
    let linked_record = worktrees
        .iter()
        .find(|record| record.path == linked.to_str().expect("linked path"))
        .expect("linked record");
    let updated_sha = updated.to_string();
    assert_eq!(linked_record.head_oid.as_deref(), Some(updated_sha.as_str()));

    std::fs::rename(checkout.join(".git"), root.path().join("moved.git"))
        .expect("move selected repository git directory");
    let unavailable = execute_read(
        scope,
        &scheduler,
        services,
        checkout,
        ReadOperation::ChangeToken {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await;
    assert!(matches!(unavailable, Err(Error::RepositoryPathUnavailable { .. })));
    watcher.shutdown().expect("watch shutdown");
}

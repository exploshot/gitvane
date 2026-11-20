#![cfg(unix)]

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use git2::{Repository, Signature, WorktreeAddOptions};
use shared_errors::Error;
use shared_types::DiffTarget;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{
    ReadOperation, ReadServices, execute_read, execute_read_with_retry_hook,
    retry_automatic_refresh,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::repository_watch::RepositoryWatchService;

const WATCH_EVENT_DEADLINE: Duration = Duration::from_secs(10);
const EXPECTED_WORKTREES: usize = 2;
const EXPECTED_DIFF_FILES: usize = 1;
const METADATA_CHANGES_BEFORE_SUCCESS: usize = 3;
const EXPECTED_REFRESH_ATTEMPTS: usize = METADATA_CHANGES_BEFORE_SUCCESS + 1;
const LINKED_FILE: &str = "linked.txt";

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
    execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        checkout.clone(),
        ReadOperation::DiffFiles {
            target: DiffTarget::TreeToTree {
                old_sha: initial.to_string(),
                new_sha: initial.to_string(),
            },
            tracked_only: true,
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("baseline diff")
    .into_diff_files()
    .expect("baseline diff result");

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

    let (updated_sender, updated_receiver) = mpsc::channel();
    let read_attempts = Arc::new(AtomicUsize::new(0));
    let linked_during_read = linked.clone();
    let parked_during_read = root.path().join("parked-during-read");
    let attempts_during_read = Arc::clone(&read_attempts);
    let before_read_attempt = Arc::new(move || {
        if attempts_during_read.fetch_add(1, Ordering::SeqCst) != 0 {
            return Ok(());
        }
        let writer_path = linked_during_read.clone();
        let updated = std::thread::spawn(move || {
            let repository = Repository::open(&writer_path).expect("linked repository");
            let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
            std::fs::write(writer_path.join(LINKED_FILE), b"linked content\n")
                .expect("linked file");
            let mut index = repository.index().expect("linked index");
            index.add_path(Path::new(LINKED_FILE)).expect("stage linked file");
            index.write().expect("write linked index");
            let tree_id = index.write_tree().expect("linked tree id");
            let tree = repository.find_tree(tree_id).expect("linked tree");
            let parent = repository.find_commit(initial).expect("linked parent");
            repository
                .commit(Some("HEAD"), &signature, &signature, "linked update", &tree, &[&parent])
                .expect("linked commit")
        })
        .join()
        .expect("linked writer");
        updated_sender.send(updated).expect("updated commit channel");
        let metadata =
            git_engine::repository_metadata(linked_during_read.to_str().expect("linked path"))
                .expect("linked metadata");
        std::fs::rename(&linked_during_read, &parked_during_read)
            .expect("park linked checkout during read");
        std::fs::create_dir(&linked_during_read).expect("replace linked checkout during read");
        let failure =
            git_engine::with_repository_binding(&linked_during_read, &metadata, || Ok(()));
        std::fs::remove_dir(&linked_during_read).expect("remove replacement checkout");
        std::fs::rename(&parked_during_read, &linked_during_read)
            .expect("restore linked checkout after read");
        failure
    });
    let state_paths = vec![
        checkout.to_str().expect("checkout path").to_owned(),
        linked.to_str().expect("linked path").to_owned(),
    ];
    let concurrent_states = execute_read_with_retry_hook(
        Arc::clone(&scope),
        &scheduler,
        ReadServices::default(),
        checkout.clone(),
        ReadOperation::WorktreeStates { paths: state_paths.clone() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        before_read_attempt,
    )
    .await
    .expect("linked metadata retry in execute_read")
    .into_get_worktree_states()
    .expect("concurrent linked states");
    assert_eq!(read_attempts.load(Ordering::SeqCst), 2);
    let updated = updated_receiver.recv_timeout(WATCH_EVENT_DEADLINE).expect("linked commit");
    let updated_sha = updated.to_string();
    assert_eq!(concurrent_states.len(), state_paths.len());
    assert!(!concurrent_states.is_empty());
    assert!(concurrent_states.iter().all(|row| row.error.is_none()));
    assert_eq!(
        concurrent_states[1].state.as_ref().expect("linked state").worktree.head_oid.as_deref(),
        Some(updated_sha.as_str())
    );
    let event = receiver.recv_timeout(WATCH_EVENT_DEADLINE).expect("watch invalidation");
    assert!(event.error.is_none());
    assert!(event.unavailable_reason.is_none());

    let admission = scope.admit(&checkout).expect("selected repository admission");
    let linked_metadata = git_engine::repository_metadata(linked.to_str().expect("linked path"))
        .expect("linked metadata");
    let parked = root.path().join("parked-linked");
    std::fs::rename(&linked, &parked).expect("park linked checkout");
    std::fs::create_dir(&linked).expect("replace linked checkout during metadata read");
    let metadata_failure =
        git_engine::with_repository_binding(&linked, &linked_metadata, || Ok(()));
    assert!(matches!(metadata_failure, Err(Error::RepositoryMetadataChanged { .. })));
    let metadata_attempts = Cell::new(0);
    let recovered = retry_automatic_refresh(
        || {
            metadata_attempts.set(metadata_attempts.get() + 1);
            if metadata_attempts.get() == EXPECTED_REFRESH_ATTEMPTS {
                std::fs::remove_dir(&linked).expect("remove transient linked checkout");
                std::fs::rename(&parked, &linked).expect("restore linked checkout");
            }
            git_engine::with_repository_binding(&linked, &linked_metadata, || {
                git_engine::repository_metadata(linked.to_str().expect("linked path"))
            })
        },
        || scope.validate_repository_admission(&admission),
        || Ok(()),
    )
    .expect("refresh after linked metadata changes");
    assert_eq!(metadata_attempts.get(), EXPECTED_REFRESH_ATTEMPTS);
    assert_eq!(recovered.gitdir(), linked_metadata.gitdir());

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
    assert_eq!(linked_record.head_oid.as_deref(), Some(updated_sha.as_str()));
    let files = execute_read(
        Arc::clone(&scope),
        &scheduler,
        services.clone(),
        checkout.clone(),
        ReadOperation::DiffFiles {
            target: DiffTarget::TreeToTree { old_sha: initial.to_string(), new_sha: updated_sha },
            tracked_only: true,
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("linked commit diff")
    .into_diff_files()
    .expect("linked diff result");
    assert_eq!(files.len(), EXPECTED_DIFF_FILES);
    assert_eq!(files[0].new_path.as_deref(), Some(LINKED_FILE));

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

#[test]
fn metadata_refresh_retries_then_reports_transient_contention() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    Repository::init(&checkout).expect("repository");
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&checkout).expect("repository identity");
    scope
        .grant_repository_identity(identity, &checkout, GrantSource::UserDialog)
        .expect("repository grant");
    let admission = scope.admit(&checkout).expect("admission");
    let changed =
        || Error::RepositoryMetadataChanged { role: "Git directory", path: checkout.join(".git") };

    let attempts = Cell::new(0);
    let refreshed = retry_automatic_refresh(
        || {
            attempts.set(attempts.get() + 1);
            if attempts.get() <= METADATA_CHANGES_BEFORE_SUCCESS {
                Err(changed())
            } else {
                Ok("refreshed")
            }
        },
        || scope.validate_repository_admission(&admission),
        || Ok(()),
    )
    .expect("refresh after contention");
    assert_eq!(refreshed, "refreshed");
    assert_eq!(attempts.get(), EXPECTED_REFRESH_ATTEMPTS);

    attempts.set(0);
    let busy = retry_automatic_refresh::<()>(
        || {
            attempts.set(attempts.get() + 1);
            Err(changed())
        },
        || scope.validate_repository_admission(&admission),
        || Ok(()),
    );
    assert!(matches!(busy, Err(Error::RepositoryScopeBusy)));
    assert_eq!(attempts.get(), EXPECTED_REFRESH_ATTEMPTS);

    attempts.set(0);
    let admission = retry_automatic_refresh(
        || {
            attempts.set(attempts.get() + 1);
            if attempts.get() <= METADATA_CHANGES_BEFORE_SUCCESS {
                Err(changed())
            } else {
                scope.admit(&checkout)
            }
        },
        || Ok(()),
        || Ok(()),
    )
    .expect("admission after metadata contention");
    assert_eq!(attempts.get(), EXPECTED_REFRESH_ATTEMPTS);
    scope.validate_repository_admission(&admission).expect("admission remains valid");

    attempts.set(0);
    let validations = Cell::new(0);
    let busy_during_validation = retry_automatic_refresh::<()>(
        || {
            attempts.set(attempts.get() + 1);
            Err(changed())
        },
        || {
            validations.set(validations.get() + 1);
            Err(changed())
        },
        || Ok(()),
    );
    assert!(matches!(busy_during_validation, Err(Error::RepositoryScopeBusy)));
    assert_eq!(attempts.get(), EXPECTED_REFRESH_ATTEMPTS);
    assert_eq!(validations.get(), EXPECTED_REFRESH_ATTEMPTS);

    attempts.set(0);
    std::fs::rename(checkout.join(".git"), root.path().join("moved.git"))
        .expect("move selected Git directory");
    let unavailable = retry_automatic_refresh::<()>(
        || {
            attempts.set(attempts.get() + 1);
            Err(changed())
        },
        || scope.validate_repository_admission(&admission),
        || Ok(()),
    );
    assert!(matches!(unavailable, Err(Error::RepositoryPathUnavailable { .. })));
    assert_eq!(attempts.get(), 1);
}

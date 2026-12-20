use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use workspace_runtime::repository_watch::RepositoryWatchService;
use workspace_runtime::status_cache::{StatusLookup, read_status};

const INVALIDATION_DEADLINE: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const UNTRACKED_FILE: &str = "untracked.txt";
const TRACKED_FILE: &str = "tracked.txt";

fn read(path: &Path, lookup: StatusLookup, reads: &Cell<usize>) -> shared_types::RepositoryStatus {
    let path = path.to_str().expect("utf8 path");
    read_status(path, lookup, || {
        reads.set(reads.get() + 1);
        git_engine::get_repository_status(path)
    })
    .expect("status")
}

fn watched(path: &Path) -> RepositoryWatchService {
    let (sender, _receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").expect("owner");
    let request = service.begin_subscription("main", "main").expect("begin").expect("request");
    service.subscribe("main", request, path.to_str().expect("utf8 path"), 1).expect("subscribe");
    service
}

#[test]
fn quiet_reads_are_served_from_cache_and_untracked_files_invalidate() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("init");
    let reads = Cell::new(0);

    read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), 2);

    let service = watched(&repository);
    let baseline = reads.get();
    let clean = read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), baseline + 1);
    assert!(clean.entries.is_empty());

    read(&repository, StatusLookup::Bypass, &reads);
    assert_eq!(reads.get(), baseline + 2);

    std::fs::write(repository.join(UNTRACKED_FILE), "new").expect("write");
    let deadline = Instant::now() + INVALIDATION_DEADLINE;
    let mut dirty = clean;
    while dirty.entries.is_empty() && Instant::now() < deadline {
        std::thread::sleep(POLL_INTERVAL);
        dirty = read(&repository, StatusLookup::Use, &reads);
    }
    assert_eq!(dirty.entries.len(), 1);
    assert!(reads.get() >= baseline + 3);
    service.shutdown().expect("shutdown");
}

fn repository_with_tracked_file(directory: &Path) -> std::path::PathBuf {
    let repository = directory.join("repository");
    let git = git2::Repository::init(&repository).expect("init");
    std::fs::write(repository.join(TRACKED_FILE), "one").expect("write");
    let mut index = git.index().expect("index");
    index.add_path(Path::new(TRACKED_FILE)).expect("add");
    index.write().expect("index write");
    let tree = git.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let signature = git2::Signature::now("test", "test@example.invalid").expect("signature");
    git.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).expect("commit");
    repository
}

#[test]
fn editing_a_tracked_file_without_touching_the_index_invalidates() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = repository_with_tracked_file(directory.path());
    let reads = Cell::new(0);
    let service = watched(&repository);
    let clean = read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), 1);
    assert!(clean.entries.is_empty());

    std::fs::write(repository.join(TRACKED_FILE), "two plus more").expect("edit");
    let deadline = Instant::now() + INVALIDATION_DEADLINE;
    let mut dirty = clean;
    while dirty.entries.is_empty() && Instant::now() < deadline {
        std::thread::sleep(POLL_INTERVAL);
        dirty = read(&repository, StatusLookup::Use, &reads);
    }
    assert_eq!(dirty.entries.len(), 1);
    assert!(reads.get() >= 2);
    service.shutdown().expect("shutdown");
}

#[test]
fn reads_recompute_once_the_watcher_has_ended() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = repository_with_tracked_file(directory.path());
    let reads = Cell::new(0);
    let service = watched(&repository);
    read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), 1);

    service.shutdown().expect("shutdown");
    let before = reads.get();
    for _ in 0..3 {
        read(&repository, StatusLookup::Use, &reads);
    }
    assert_eq!(reads.get(), before + 3);
}

#[test]
fn reading_a_removed_directory_reports_the_path_unavailable_while_watching() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = repository_with_tracked_file(directory.path());
    let service = watched(&repository);
    let removed = directory.path().join("removed");
    let removed_path = removed.to_str().expect("utf8 path");

    let outcome = read_status(removed_path, StatusLookup::Use, || {
        git_engine::get_repository_status(removed_path)
    });

    service.shutdown().expect("shutdown");
    match outcome {
        Err(shared_errors::Error::RepositoryPathUnavailable { path }) => assert_eq!(path, removed),
        other => panic!("expected RepositoryPathUnavailable, got {other:?}"),
    }
}

#[test]
fn access_events_do_not_invalidate_but_changes_and_errors_do() {
    use notify::event::{AccessKind, AccessMode, DataChange, ModifyKind};
    use notify::{Event, EventKind};
    use workspace_runtime::status_cache::event_invalidates;

    let access = [
        EventKind::Access(AccessKind::Open(AccessMode::Any)),
        EventKind::Access(AccessKind::Close(AccessMode::Read)),
    ];
    let changes = [
        EventKind::Modify(ModifyKind::Data(DataChange::Any)),
        EventKind::Create(notify::event::CreateKind::File),
        EventKind::Remove(notify::event::RemoveKind::File),
        EventKind::Access(AccessKind::Close(AccessMode::Write)),
    ];
    for kind in access {
        assert!(!event_invalidates(&Ok(Event::new(kind))));
    }
    for kind in changes {
        assert!(event_invalidates(&Ok(Event::new(kind))));
    }
    assert!(event_invalidates(&Err(notify::Error::generic("watch failed"))));
}

async fn linked_head_sha(
    scope: &std::sync::Arc<workspace_runtime::repository_scope::RepositoryScope>,
    scheduler: &workspace_runtime::jobs::GitScheduler,
    checkout: &Path,
    linked: &Path,
) -> Option<String> {
    let paths = vec![linked.to_str().expect("utf8 path").to_owned()];
    let states = workspace_runtime::reads::execute_read(
        std::sync::Arc::clone(scope),
        scheduler,
        workspace_runtime::reads::ReadServices::default(),
        checkout.to_path_buf(),
        workspace_runtime::reads::ReadOperation::WorktreeStates { paths: paths.clone() },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .expect("worktree states")
    .into_get_worktree_states()
    .expect("worktree states result");
    assert_eq!(states.len(), paths.len());
    states[0].state.as_ref().expect("linked state").status.head_sha.clone()
}

#[tokio::test]
async fn nested_ref_update_from_the_main_checkout_refreshes_linked_worktree_status() {
    let directory = tempfile::tempdir().expect("directory");
    let checkout = repository_with_tracked_file(directory.path());
    let linked = directory.path().join("linked");
    let git = git2::Repository::open(&checkout).expect("open");
    let initial = git.head().expect("head").peel_to_commit().expect("initial");
    let branch = git.branch("fix/x", &initial, false).expect("nested branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    git.worktree("linked", &linked, Some(&options)).expect("linked worktree");

    let scope =
        std::sync::Arc::new(workspace_runtime::repository_scope::RepositoryScope::default());
    let identity =
        workspace_runtime::repository_scope::repository_identity_from_directory(&checkout)
            .expect("identity");
    scope
        .grant_repository_identity(
            identity,
            &checkout,
            workspace_runtime::repository_scope::GrantSource::UserDialog,
        )
        .expect("grant");
    let scheduler =
        workspace_runtime::jobs::GitScheduler::new(Default::default()).expect("scheduler");
    let service = watched(&checkout);
    let initial_sha = initial.id().to_string();
    for _ in 0..2 {
        let head = linked_head_sha(&scope, &scheduler, &checkout, &linked).await;
        assert_eq!(head.as_deref(), Some(initial_sha.as_str()));
    }

    let signature = git2::Signature::now("test", "test@example.invalid").expect("signature");
    let tree = initial.tree().expect("tree");
    let updated = git
        .commit(None, &signature, &signature, "nested update", &tree, &[&initial])
        .expect("commit");
    git.reference("refs/heads/fix/x", updated, true, "update-ref").expect("update-ref");
    let updated_sha = updated.to_string();
    let deadline = Instant::now() + INVALIDATION_DEADLINE;
    let mut head = linked_head_sha(&scope, &scheduler, &checkout, &linked).await;
    while head.as_deref() != Some(updated_sha.as_str()) && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
        head = linked_head_sha(&scope, &scheduler, &checkout, &linked).await;
    }
    assert_eq!(head.as_deref(), Some(updated_sha.as_str()));
    service.shutdown().expect("shutdown");
}

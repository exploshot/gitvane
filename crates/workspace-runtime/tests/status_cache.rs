use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use workspace_runtime::repository_watch::{RepositoryWatchEvent, RepositoryWatchService};
use workspace_runtime::status_cache::{StatusLookup, read_pause, read_status};

const UNTRACKED_FILE: &str = "untracked.txt";
const TRACKED_FILE: &str = "tracked.txt";
const SLOW_READ: Duration = Duration::from_millis(200);

fn read(path: &Path, lookup: StatusLookup, reads: &Cell<usize>) -> shared_types::RepositoryStatus {
    let path = path.to_str().expect("utf8 path");
    read_status(path, lookup, || {
        reads.set(reads.get() + 1);
        git_engine::get_repository_status(path)
    })
    .expect("status")
}

fn watched(path: &Path) -> (RepositoryWatchService, mpsc::Receiver<RepositoryWatchEvent>) {
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").expect("owner");
    let request = service.begin_subscription("main", "main").expect("begin").expect("request");
    service.subscribe("main", request, path.to_str().expect("utf8 path"), 1).expect("subscribe");
    (service, receiver)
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

    let (service, events) = watched(&repository);
    let baseline = reads.get();
    let clean = read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), baseline + 1);
    assert!(clean.entries.is_empty());

    read(&repository, StatusLookup::Bypass, &reads);
    assert_eq!(reads.get(), baseline + 2);

    std::fs::write(repository.join(UNTRACKED_FILE), "new").expect("write");
    let mut dirty = clean;
    while dirty.entries.is_empty() {
        let event = events.recv().expect("watch invalidation");
        assert!(event.error.is_none());
        dirty = read(&repository, StatusLookup::Use, &reads);
    }
    assert_eq!(dirty.entries.len(), 1);
    assert!(reads.get() >= baseline + 3);
    service.shutdown().expect("shutdown");
}

#[test]
fn reads_of_one_checkout_never_overlap_and_a_slow_one_earns_a_longer_pause() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = repository_with_tracked_file(directory.path());
    let root = repository.canonicalize().expect("root");
    let path = repository.to_str().expect("utf8 path");
    let (reads, running, peak) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let (started, first_started) = mpsc::channel();
    let slow_read = |started: Option<mpsc::Sender<()>>| {
        read_status(path, StatusLookup::Bypass, || {
            reads.fetch_add(1, Ordering::SeqCst);
            peak.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            if let Some(started) = started {
                started.send(()).expect("signal");
            }
            std::thread::sleep(SLOW_READ);
            running.fetch_sub(1, Ordering::SeqCst);
            git_engine::get_repository_status(path)
        })
        .expect("status")
    };

    std::thread::scope(|scope| {
        scope.spawn(|| slow_read(Some(started)));
        first_started.recv().expect("first read");
        assert!(read_pause(&root).expect("pause").is_some());
        slow_read(None);
    });

    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert_eq!(peak.load(Ordering::SeqCst), 1);
    assert!(read_pause(&root).expect("pause").is_some_and(|left| left > SLOW_READ));
}

fn repository_with_tracked_file(directory: &Path) -> std::path::PathBuf {
    let repository = directory.join("repository");
    let git = git2::Repository::init(&repository).expect("init");
    let signature = git_fixtures::signature("test", "test@example.invalid");
    git_fixtures::commit_path(&git, TRACKED_FILE, "one", "initial", &signature);
    repository
}

#[test]
fn editing_a_tracked_file_without_touching_the_index_invalidates() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = repository_with_tracked_file(directory.path());
    let reads = Cell::new(0);
    let (service, events) = watched(&repository);
    let clean = read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), 1);
    assert!(clean.entries.is_empty());

    std::fs::write(repository.join(TRACKED_FILE), "two plus more").expect("edit");
    let mut dirty = clean;
    while dirty.entries.is_empty() {
        let event = events.recv().expect("watch invalidation");
        assert!(event.error.is_none());
        dirty = read(&repository, StatusLookup::Use, &reads);
    }
    assert_eq!(dirty.entries.len(), 1);
    assert!(reads.get() >= 2);
    service.shutdown().expect("shutdown");
}

#[test]
fn reading_a_removed_directory_reports_the_path_unavailable_while_watching() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = repository_with_tracked_file(directory.path());
    let (service, _events) = watched(&repository);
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
    let (service, events) = watched(&checkout);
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
    let mut head = linked_head_sha(&scope, &scheduler, &checkout, &linked).await;
    while head.as_deref() != Some(updated_sha.as_str()) {
        let event = events.recv().expect("watch invalidation");
        assert!(event.error.is_none());
        head = linked_head_sha(&scope, &scheduler, &checkout, &linked).await;
    }
    assert_eq!(head.as_deref(), Some(updated_sha.as_str()));
    service.shutdown().expect("shutdown");
}

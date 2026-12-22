use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use workspace_runtime::repository_watch::RepositoryWatchEvent;
use workspace_runtime::repository_watch::RepositoryWatchService;
use workspace_runtime::repository_watch::TopologyScope;
use workspace_runtime::repository_watch::WatchProfile;
use workspace_runtime::repository_watch::topology_invalidated;

const WATCH_DEADLINE: Duration = Duration::from_secs(10);

fn fixture() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new("git").arg("-C").arg(directory.path()).arg("init").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    std::fs::create_dir_all(directory.path().join("existing/nested")).unwrap();
    std::fs::write(directory.path().join("existing/nested/file.txt"), "initial").unwrap();
    directory
}

fn subscribe(
    path: &Path,
    profile: WatchProfile,
) -> (Arc<RepositoryWatchService>, Receiver<RepositoryWatchEvent>) {
    let (sender, receiver) = mpsc::channel();
    let service = Arc::new(RepositoryWatchService::with_profile(profile, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    }));
    service.reset_owner("session", "grant").unwrap();
    let request = service.begin_subscription("session", "grant").unwrap().unwrap();
    let subscription = service.subscribe("session", request, path.to_str().unwrap(), 17).unwrap();
    assert!(subscription.watched_directories >= 1);
    (service, receiver)
}

#[cfg(target_os = "linux")]
fn assert_terminal(
    service: &Arc<RepositoryWatchService>,
    receiver: &Receiver<RepositoryWatchEvent>,
    path: &Path,
) {
    let deadline = std::time::Instant::now() + WATCH_DEADLINE;
    let terminal = loop {
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .expect("topology resync deadline");
        let event = receiver.recv_timeout(remaining).expect("native topology invalidation");
        if event.error.is_some() {
            break event;
        }
    };
    assert_eq!(terminal.generation, 17);
    assert!(terminal.sequence > 0);
    assert!(terminal.error.as_deref().unwrap().contains("resynchronization required"));
    std::fs::create_dir_all(path.join("after/nested")).unwrap();
    std::fs::write(path.join("after/nested/changed.txt"), "must not emit old epoch").unwrap();
    std::fs::write(path.join("top-level.txt"), "old watcher also stopped").unwrap();
    while service.attach_if_running(terminal.subscription, || Ok(true)).unwrap() {
        assert!(std::time::Instant::now() < deadline, "old watcher did not exit");
        std::thread::yield_now();
    }
    service.unsubscribe("session", "grant", terminal.subscription).unwrap();
    assert!(matches!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

#[cfg(target_os = "linux")]
#[test]
fn remote_new_nested_directory_requires_resync_and_stops_old_subscription() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    std::fs::create_dir_all(directory.path().join("new/deep/nested")).unwrap();
    std::fs::write(directory.path().join("new/deep/nested/file.txt"), "new").unwrap();
    assert_terminal(&service, &receiver, directory.path());
    service.shutdown().unwrap();
}

#[test]
fn remote_removed_git_content_root_requires_resync_but_descendant_churn_does_not() {
    use notify::event::{ModifyKind, RemoveKind, RenameMode};

    let root = std::path::PathBuf::from("repository/.git/objects");
    let removed_root =
        notify::Event::new(notify::EventKind::Remove(RemoveKind::Folder)).add_path(root.clone());
    let root_invalidated = topology_invalidated(
        &removed_root,
        TopologyScope {
            watched: &HashSet::new(),
            git_dir: std::path::Path::new("repository/.git"),
            content_roots: std::slice::from_ref(&root),
            expected_creation: &[],
            recovery_ancestors: &[],
        },
        |_| Ok(true),
        |_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    )
    .expect("removed content root does not require metadata");
    assert!(root_invalidated);

    let descendant = root.join("pack");
    let removed_content =
        notify::Event::new(notify::EventKind::Remove(RemoveKind::File)).add_path(descendant);
    let content_invalidated = topology_invalidated(
        &removed_content,
        TopologyScope {
            watched: &HashSet::new(),
            git_dir: std::path::Path::new("repository/.git"),
            content_roots: std::slice::from_ref(&root),
            expected_creation: &[],
            recovery_ancestors: &[],
        },
        |_| Ok(true),
        |_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    )
    .expect("content removal does not require metadata");
    assert!(!content_invalidated);

    let renamed_root =
        notify::Event::new(notify::EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
            .add_path(root.clone());
    let rename_invalidated = topology_invalidated(
        &renamed_root,
        TopologyScope {
            watched: &HashSet::new(),
            git_dir: std::path::Path::new("repository/.git"),
            content_roots: &[root],
            expected_creation: &[],
            recovery_ancestors: &[],
        },
        |_| Ok(true),
        |_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    )
    .expect("renamed content root does not require metadata");
    assert!(rename_invalidated);
}

#[test]
fn remote_index_lock_rename_preserves_subscription_and_later_edits_arrive() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    let output = Command::new("git")
        .arg("-C")
        .arg(directory.path())
        .args(["add", "existing"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let first = receiver.recv_timeout(WATCH_DEADLINE).unwrap();
    assert!(first.error.is_none(), "{:?}", first.error);
    while let Ok(event) = receiver.recv_timeout(Duration::from_millis(300)) {
        assert!(event.error.is_none(), "{:?}", event.error);
    }
    std::fs::write(directory.path().join("existing/nested/file.txt"), "after git add").unwrap();
    let later = receiver.recv_timeout(WATCH_DEADLINE).unwrap();
    assert!(later.error.is_none(), "{:?}", later.error);
    assert_eq!(later.subscription, first.subscription);
    assert!(later.sequence > first.sequence);
    service.shutdown().unwrap();
}

fn create_linked_worktree(path: &Path, destination: &Path) {
    let commit = Command::new("git")
        .arg("-C")
        .arg(path)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ])
        .output()
        .unwrap();
    assert!(commit.status.success(), "{}", String::from_utf8_lossy(&commit.stderr));
    let worktree = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["worktree", "add", "--detach"])
        .arg(destination)
        .output()
        .unwrap();
    assert!(worktree.status.success(), "{}", String::from_utf8_lossy(&worktree.stderr));
}

#[test]
fn linked_worktree_index_lock_is_ignored_but_rename_to_index_invalidates() {
    const QUIET_WINDOW: Duration = Duration::from_secs(1);
    const SETTLE_WINDOW: Duration = Duration::from_millis(300);

    // see NGG-4296
    let directory = fixture();
    let linked_directory = tempfile::tempdir().unwrap();
    create_linked_worktree(directory.path(), &linked_directory.path().join("linked"));
    let metadata: Vec<_> = std::fs::read_dir(directory.path().join(".git/worktrees"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(metadata.len(), 1);
    let index = metadata[0].join("index");
    let lock = metadata[0].join("index.lock");
    assert!(index.is_file());
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    while let Ok(event) = receiver.recv_timeout(SETTLE_WINDOW) {
        assert!(event.error.is_none(), "{:?}", event.error);
    }
    std::fs::copy(&index, &lock).unwrap();
    assert!(lock.is_file());
    assert!(matches!(receiver.recv_timeout(QUIET_WINDOW), Err(mpsc::RecvTimeoutError::Timeout)));
    std::fs::rename(&lock, &index).unwrap();
    let event = receiver.recv_timeout(WATCH_DEADLINE).unwrap();
    assert!(event.error.is_none(), "{:?}", event.error);
    assert_eq!(event.generation, 17);
    assert!(event.sequence > 0);
    service.shutdown().unwrap();
}

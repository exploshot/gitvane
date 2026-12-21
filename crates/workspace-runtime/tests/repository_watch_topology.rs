use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use workspace_runtime::repository_watch::{
    RepositoryWatchEvent, RepositoryWatchService, TopologyScope, WatchProfile, topology_invalidated,
};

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
    service.wait_for_subscription_completion(terminal.subscription).unwrap();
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

#[cfg(target_os = "linux")]
#[test]
fn remote_renamed_watched_directory_requires_resync() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    std::fs::rename(directory.path().join("existing"), directory.path().join("renamed")).unwrap();
    assert_terminal(&service, &receiver, directory.path());
    service.shutdown().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn remote_removed_watched_directory_requires_resync_without_statting_deleted_path() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    std::fs::remove_dir_all(directory.path().join("existing")).unwrap();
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

#[cfg(target_os = "linux")]
#[test]
fn remote_rename_metadata_permission_error_propagates_for_resync() {
    let removed = notify::Event::new(notify::EventKind::Remove(notify::event::RemoveKind::File))
        .add_path(std::path::PathBuf::from("removed-file"));
    let invalidated = topology_invalidated(
        &removed,
        TopologyScope {
            watched: &HashSet::new(),
            git_dir: std::path::Path::new("repository/.git"),
            content_roots: &[],
            expected_creation: &[],
            recovery_ancestors: &[],
        },
        |_| Ok(true),
        |_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    )
    .expect("removed file is absent at inspection time");
    assert!(!invalidated);

    let vanished = notify::Event::new(notify::EventKind::Create(notify::event::CreateKind::File))
        .add_path(std::path::PathBuf::from("vanished-lock"));
    let invalidated = topology_invalidated(
        &vanished,
        TopologyScope {
            watched: &HashSet::new(),
            git_dir: std::path::Path::new("repository/.git"),
            content_roots: &[],
            expected_creation: &[],
            recovery_ancestors: &[],
        },
        |_| Ok(true),
        |_| Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    )
    .expect("transient created file is absent at inspection time");
    assert!(!invalidated);

    let path = std::path::PathBuf::from("inaccessible-renamed-path");
    let event = notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Name(
        notify::event::RenameMode::Both,
    )))
    .add_path(path.clone());
    let error = topology_invalidated(
        &event,
        TopologyScope {
            watched: &HashSet::new(),
            git_dir: std::path::Path::new("repository/.git"),
            content_roots: &[],
            expected_creation: &[],
            recovery_ancestors: &[],
        },
        |_| Ok(true),
        |_| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
    )
    .expect_err("metadata permission errors must be surfaced");
    assert!(matches!(
        error,
        shared_errors::Error::Repo { operation: "inspect repository watcher event path", .. }
    ));
}

#[test]
fn local_topology_event_remains_nonterminal_and_later_file_edits_arrive() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Local);
    std::fs::create_dir_all(directory.path().join("new/deep")).unwrap();
    let first = receiver.recv_timeout(WATCH_DEADLINE).unwrap();
    assert!(first.error.is_none());
    std::thread::sleep(Duration::from_millis(300));
    while receiver.try_recv().is_ok() {}
    std::fs::write(directory.path().join("existing/nested/file.txt"), "later change").unwrap();
    let later = receiver.recv_timeout(WATCH_DEADLINE).unwrap();
    assert!(later.error.is_none());
    assert_eq!(later.subscription, first.subscription);
    assert!(later.sequence > first.sequence);
    service.shutdown().unwrap();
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

    // see NGG-4296; crates/git-engine/src/watch_paths.rs:132-137.
    let directory = fixture();
    let linked_directory = tempfile::tempdir().unwrap();
    create_linked_worktree(directory.path(), &linked_directory.path().join("linked"));
    let metadata: Vec<_> = std::fs::read_dir(directory.path().join(".git/worktrees"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(!metadata.is_empty());
    assert_eq!(metadata.len(), 1);
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    let mut observed = Vec::new();
    for path in &metadata {
        let index = path.join("index");
        let lock = path.join("index.lock");
        assert!(index.is_file());
        std::fs::copy(&index, &lock).unwrap();
        assert!(lock.is_file());
        assert!(matches!(
            receiver.recv_timeout(QUIET_WINDOW),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        std::fs::rename(&lock, &index).unwrap();
        let event = receiver.recv_timeout(WATCH_DEADLINE).unwrap();
        assert!(event.error.is_none(), "{:?}", event.error);
        assert_eq!(event.generation, 17);
        assert!(event.sequence > 0);
        observed.push(path);
    }
    assert!(!observed.is_empty());
    assert_eq!(observed.len(), metadata.len());
    service.shutdown().unwrap();
}

#[test]
fn remote_ref_classifier_distinguishes_ref_locks_and_full_scan_paths() {
    let cases = [
        ("packed-refs", None, true),
        ("packed-refs.lock", Some(Vec::new()), true),
        ("refs/heads/topic", Some(vec!["refs/heads/topic".to_owned()]), true),
        ("refs/heads/topic.lock", Some(Vec::new()), true),
        ("HEAD.lock", Some(Vec::new()), true),
        ("index", Some(Vec::new()), true),
        ("ORIG_HEAD", Some(Vec::new()), true),
        ("logs", Some(Vec::new()), true),
        ("worktrees/x/HEAD", Some(Vec::new()), true),
        ("worktrees/", None, true),
        ("worktrees/x", None, true),
        ("unrecognized", None, true),
        ("source.txt", Some(Vec::new()), false),
    ];
    let mut observed = Vec::new();
    for (relative, expected, within_common) in &cases {
        let directory = fixture();
        let _linked_directory = if relative.starts_with("worktrees/x/") {
            let linked_directory = tempfile::tempdir().unwrap();
            create_linked_worktree(directory.path(), &linked_directory.path().join("x"));
            Some(linked_directory)
        } else {
            None
        };
        if *relative == "worktrees/x" {
            std::fs::create_dir(directory.path().join(".git/worktrees")).unwrap();
        }
        let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
        let path = if *within_common {
            directory.path().join(".git").join(relative.trim_end_matches('/'))
        } else {
            directory.path().join(*relative)
        };
        if *relative == "logs" {
            std::fs::create_dir(&path).unwrap();
        } else {
            std::fs::write(&path, "fixture change").unwrap();
        }
        let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(event.error.is_none(), "{relative}: {:?}", event.error);
        assert_eq!(event.ref_changes.as_ref(), expected.as_ref(), "{relative}");
        observed.push(*relative);
        service.shutdown().unwrap();
    }
    assert!(!observed.is_empty());
    assert_eq!(observed.len(), cases.len());
}

#[test]
fn worktree_classifier_has_no_result_fallback() {
    let source = include_str!("../src/repository_watch.rs");
    assert!(!source.contains("Err(_) => relative"));
}

#[test]
fn production_watcher_comment_lines_are_ticket_pointers() {
    let source = include_str!("../src/repository_watch.rs");
    assert!(!source.contains("/*"));
    assert!(!source.contains("*/"));
    let comment_lines: Vec<_> =
        source.lines().map(str::trim).filter(|line| line.starts_with("//")).collect();
    assert!(!comment_lines.is_empty());
    assert!(comment_lines.iter().all(|line| {
        line.strip_prefix("// see NGG-").is_some_and(|tickets| {
            tickets.split("/NGG-").all(|ticket| {
                !ticket.is_empty() && ticket.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
    }));
}

#[test]
fn local_watch_does_not_collect_ref_changes() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Local);
    std::fs::write(directory.path().join(".git").join("index"), "fixture change").unwrap();
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(event.error.is_none());
    assert!(event.ref_changes.is_none());
    service.shutdown().unwrap();
}

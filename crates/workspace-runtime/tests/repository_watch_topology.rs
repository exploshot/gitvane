use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use workspace_runtime::repository_watch::{
    RepositoryWatchEvent, RepositoryWatchService, WatchProfile,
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
    let request = service.begin_subscription("grant").unwrap().unwrap();
    let subscription = service.subscribe(request, path.to_str().unwrap(), 17).unwrap();
    assert!(subscription.watched_directories >= 4);
    (service, receiver)
}

fn assert_terminal(
    service: &Arc<RepositoryWatchService>,
    receiver: &Receiver<RepositoryWatchEvent>,
    path: &Path,
) {
    let deadline = Instant::now() + WATCH_DEADLINE;
    let terminal = loop {
        let remaining =
            deadline.checked_duration_since(Instant::now()).expect("topology resync deadline");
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
    let (completed, finished) = mpsc::channel();
    let worker_service = Arc::clone(service);
    let worker = std::thread::spawn(move || {
        completed
            .send(worker_service.wait_for_subscription_completion(terminal.subscription))
            .unwrap();
    });
    finished.recv_timeout(WATCH_DEADLINE).unwrap().unwrap();
    worker.join().unwrap();
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
}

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
fn remote_renamed_watched_directory_requires_resync() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    std::fs::rename(directory.path().join("existing"), directory.path().join("renamed")).unwrap();
    assert_terminal(&service, &receiver, directory.path());
    service.shutdown().unwrap();
}

#[test]
fn remote_removed_watched_directory_requires_resync_without_statting_deleted_path() {
    let directory = fixture();
    let (service, receiver) = subscribe(directory.path(), WatchProfile::Remote);
    std::fs::remove_dir_all(directory.path().join("existing")).unwrap();
    assert_terminal(&service, &receiver, directory.path());
    service.shutdown().unwrap();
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

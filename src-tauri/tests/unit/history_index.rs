use super::*;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

fn git(path: &Path, arguments: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(arguments).output().expect("git");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

async fn settled(service: &HistoryIndexService) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let finished = service
            .entries
            .lock()
            .expect("entries")
            .values()
            .all(|entry| entry.worker.as_ref().is_none_or(JoinHandle::is_finished));
        if finished {
            return;
        }
        assert!(Instant::now() < deadline, "index worker did not finish");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn failed_worker_latches_until_explicit_retry_and_resumes_nonempty_rows() {
    let root = tempfile::tempdir().expect("repo directory");
    let path = root.path().canonicalize().expect("canonical repo");
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Index fixture"]);
    git(&path, &["config", "user.email", "index@example.test"]);
    for message in ["one", "two", "three"] {
        git(&path, &["commit", "--allow-empty", "-m", message]);
    }
    crate::ipc::dispatch::grant_repository_identity(
        crate::ipc::dispatch::repository_identity_from_directory(&path).expect("identity"),
        &path,
        crate::ipc::dispatch::GrantSource::UserDialog,
    )
    .expect("grant");
    let repo = path.to_str().expect("repo text").to_owned();
    let database = tempfile::tempdir().expect("store directory");
    let db = Arc::new(store::open_or_create(&database.path().join("state.redb")).expect("store"));
    let deliveries = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&deliveries);
    let service = HistoryIndexService::with_progress(
        db,
        Arc::new(move |_| {
            if observed.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("injected progress delivery failure after durable append");
            }
        }),
    );
    let snapshot =
        git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
    let token = snapshot.identity().to_owned();
    let mut expected = Vec::new();
    let population = git_engine::stream_commit_history(
        &snapshot,
        BATCH_SIZE,
        || Ok(()),
        |_, nodes| {
            expected.extend_from_slice(nodes);
            Ok(())
        },
    )
    .expect("uninterrupted history");
    assert_eq!(population, 3);
    let admission = crate::ipc::dispatch::admit_history(repo.clone()).await.expect("admission");
    service.start(repo.clone(), None, snapshot, admission, false).expect("start");
    settled(&service).await;
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    for _ in 0..3 {
        let snapshot =
            git_engine::capture_commit_history_snapshot(&repo, None, || Ok(())).expect("snapshot");
        let admission = crate::ipc::dispatch::admit_history(repo.clone()).await.expect("admission");
        let error = service
            .start(repo.clone(), None, snapshot, admission, false)
            .expect_err("latched failure");
        assert!(error.to_string().contains("Git command worker did not complete"));
    }
    assert_eq!(deliveries.load(Ordering::SeqCst), 1);
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("retry snapshot");
    let admission =
        crate::ipc::dispatch::admit_history(repo.clone()).await.expect("retry admission");
    let partial =
        service.start(repo.clone(), None, snapshot, admission, true).expect("explicit retry");
    assert_eq!(partial.indexed_count, population);
    assert!(!partial.is_complete);
    settled(&service).await;
    let range = service.range(&repo, &token, 0, 10).expect("completed range");
    assert!(range.is_complete);
    assert_eq!(range.nodes.len(), 3);
    assert_eq!(range.indexed_count, population);
    assert_eq!(
        serde_json::to_value(&range.nodes).expect("actual"),
        serde_json::to_value(&expected).expect("expected")
    );
    assert_eq!(deliveries.load(Ordering::SeqCst), 2);
    let key = service.entries.lock().expect("entries").keys().next().expect("index key").clone();
    service.shutdown();

    let prefix_directory = tempfile::tempdir().expect("prefix store directory");
    let prefix_db = Arc::new(
        store::open_or_create(&prefix_directory.path().join("state.redb")).expect("prefix store"),
    );
    store::begin_commit_index(&prefix_db, &key, &token).expect("prefix begin");
    let prefix = store::append_indexed_commits(&prefix_db, &key, &token, 0, &expected[..1])
        .expect("persist one of three");
    assert_eq!(prefix.indexed_count, 1);
    let prefix_service = HistoryIndexService::with_progress(prefix_db, Arc::new(|_| {}));
    let snapshot = git_engine::capture_commit_history_snapshot(&repo, None, || Ok(()))
        .expect("prefix snapshot");
    let admission =
        crate::ipc::dispatch::admit_history(repo.clone()).await.expect("prefix admission");
    let resumed = prefix_service
        .start(repo.clone(), None, snapshot, admission, false)
        .expect("resume prefix");
    assert_eq!(resumed.indexed_count, 1);
    assert!(!resumed.is_complete);
    settled(&prefix_service).await;
    let range = prefix_service.range(&repo, &token, 0, 10).expect("prefix completed range");
    assert!(range.is_complete);
    assert_eq!(range.indexed_count, population);
    assert_eq!(range.nodes.len(), 3);
    assert_eq!(
        serde_json::to_value(&range.nodes).expect("prefix actual"),
        serde_json::to_value(&expected).expect("uninterrupted expected")
    );
    prefix_service.shutdown();
}

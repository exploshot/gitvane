use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

const ASYNC_RESPONSE_DEADLINE: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "current_thread")]
async fn blocking_filesystem_work_leaves_the_async_runtime_responsive() {
    let directory = tempfile::tempdir().expect("repository directory");
    let path = directory.path().to_str().expect("UTF-8 directory").to_owned();
    let expected = directory.path().canonicalize().expect("canonical directory");
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let timed_out = Arc::new(AtomicBool::new(false));
    let watchdog_timed_out = Arc::clone(&timed_out);
    let watchdog_release = release_tx.clone();
    let watchdog = std::thread::spawn(move || {
        if done_rx.recv_timeout(ASYNC_RESPONSE_DEADLINE).is_err() {
            watchdog_timed_out.store(true, Ordering::SeqCst);
            watchdog_release.send(()).expect("release blocking work after timeout");
        }
    });
    let work = tokio::spawn(async move {
        ngg::ipc::blocking_ipc(move || {
            started_tx.send(()).expect("signal blocking work started");
            release_rx.recv().expect("wait for filesystem work");
            Ok(())
        })
        .await
    });

    started_rx.await.expect("blocking work started");
    let resolved = ngg::ipc::canonicalize_repository_path(path)
        .await
        .expect("unrelated path handler completed");
    assert_eq!(resolved, expected.to_str().expect("UTF-8 canonical directory"));
    release_tx.send(()).expect("release blocking work");
    done_tx.send(()).expect("stop watchdog");
    watchdog.join().expect("watchdog joined");
    assert!(!timed_out.load(Ordering::SeqCst));

    work.await.expect("blocking task joined").expect("blocking task succeeded");
}

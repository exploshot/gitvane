use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(10);
struct ShutdownStarted(mpsc::Sender<()>);
impl Drop for ShutdownStarted {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[test]
fn uncertain_drain_retains_runtime_lock_until_executor_workers_exit() {
    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().canonicalize().unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    let path = parent.join("runtime");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let repository = parent.join("repository");
    fs::create_dir(&repository).unwrap();
    fs::write(repository.join("populated"), b"fixture population").unwrap();
    assert_eq!(fs::read_dir(&repository).unwrap().count(), 1);
    fs::write(path.join("config.json"), serde_json::to_vec(&serde_json::json!({"version":1,"repositories":[{"label":"Held worker","path":repository}]})).unwrap()).unwrap();
    fs::write(path.join("token"), [71; 32]).unwrap();
    for name in ["config.json", "token"] {
        fs::set_permissions(path.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
    let mut runtime = owned_runtime::Runtime::claim(&path, true).unwrap();
    runtime.work_started();
    let executor =
        tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let (async_ready, async_entered) = mpsc::channel();
    let (shutdown_started, shutdown_observed) = mpsc::channel();
    executor.spawn(async move {
        let _guard = ShutdownStarted(shutdown_started);
        async_ready.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let (worker_ready, worker_entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    executor.spawn_blocking(move || {
        worker_ready.send(()).unwrap();
        released.recv_timeout(DEADLINE).unwrap();
    });
    async_entered.recv_timeout(DEADLINE).unwrap();
    worker_entered.recv_timeout(DEADLINE).unwrap();
    let (completed, result) = mpsc::channel();
    let finisher = std::thread::spawn(move || {
        drop(executor);
        completed.send(runtime.finish(Err(shared_errors::DaemonBootstrapError::Conflict))).unwrap();
    });
    shutdown_observed.recv_timeout(DEADLINE).unwrap();
    assert!(matches!(
        owned_runtime::Runtime::claim(&path, true),
        Err(shared_errors::DaemonBootstrapError::Conflict)
    ));
    assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
    release.send(()).unwrap();
    let outcome = result.recv_timeout(DEADLINE).unwrap();
    finisher.join().unwrap();
    match outcome {
        Err(shared_errors::DaemonBootstrapError::CleanupFailed { primary, cleanup }) => {
            assert!(matches!(*primary, shared_errors::DaemonBootstrapError::Conflict));
            assert!(matches!(
                *cleanup,
                shared_errors::DaemonBootstrapError::Io { operation: "runtime_not_drained", .. }
            ));
        }
        other => panic!("unexpected retained-runtime result: {other:?}"),
    }
    assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
    let reclaimed = owned_runtime::Runtime::claim(&path, true).unwrap();
    reclaimed.finish(Ok(())).unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn shutdown_propagates_connection_failures_and_tolerates_abort_cancellation() {
    let mut failed = tokio::task::JoinSet::new();
    let failed_task = failed.spawn(async {
        Err(shared_errors::Error::Validation { reason: "connection failed".to_owned() })
    });
    while !failed_task.is_finished() {
        tokio::task::yield_now().await;
    }
    let failure = owned_runtime::abort_and_join_connections(&mut failed).await;
    assert!(matches!(
        failure,
        Err(shared_errors::DaemonBootstrapError::ConnectionTaskFailed { .. })
    ));

    let mut panicked = tokio::task::JoinSet::new();
    let panicked_task = panicked.spawn(async { panic!("connection task panicked") });
    while !panicked_task.is_finished() {
        tokio::task::yield_now().await;
    }
    let failure = owned_runtime::abort_and_join_connections(&mut panicked).await;
    assert!(matches!(
        failure,
        Err(shared_errors::DaemonBootstrapError::ConnectionTaskFailed { .. })
    ));

    let mut cancelled = tokio::task::JoinSet::new();
    cancelled.spawn(std::future::pending::<shared_errors::Result<()>>());
    assert!(owned_runtime::abort_and_join_connections(&mut cancelled).await.is_ok());
}

use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(10);
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;
const TOKEN_LENGTH: usize = 32;
const CONFIG_VERSION: u8 = 1;

#[test]
fn next_claim_succeeds_after_vm_data_is_written_outside_owned_runtime() {
    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().canonicalize().unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE)).unwrap();
    let runtime = parent.join("runtime");
    let repository = parent.join("repository");
    fs::create_dir(&repository).unwrap();
    fs::write(repository.join("populated"), b"fixture").unwrap();
    assert_eq!(fs::read_dir(&repository).unwrap().count(), 1);
    let config = serde_json::to_vec(&serde_json::json!({
        "version": CONFIG_VERSION,
        "repositories": [{"label": "Held worker", "path": repository}]
    }))
    .unwrap();
    for _ in 0..2 {
        fs::create_dir(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE)).unwrap();
        fs::write(runtime.join("config.json"), &config).unwrap();
        fs::write(runtime.join("token"), [71; TOKEN_LENGTH]).unwrap();
        for name in ["config.json", "token"] {
            fs::set_permissions(runtime.join(name), fs::Permissions::from_mode(PRIVATE_FILE_MODE))
                .unwrap();
        }
        assert_eq!(fs::read_dir(&runtime).unwrap().count(), 2);
        let claimed = owned_runtime::Runtime::claim(&runtime, true).unwrap();
        let data = parent.join("gitvane-data");
        fs::create_dir_all(data.join("microvm-runtime")).unwrap();
        fs::create_dir_all(data.join("microvm-scratch")).unwrap();
        fs::write(data.join("microvm-runtime/rootfs.img"), b"vm disk").unwrap();
        claimed.finish(Ok(())).unwrap();
        assert!(!runtime.exists());
    }
}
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
async fn shutdown_ignores_typed_client_close() {
    let mut closed = tokio::task::JoinSet::new();
    let closed_task = closed.spawn(async { Err(shared_errors::Error::RemotePeerClosed) });
    while !closed_task.is_finished() {
        tokio::task::yield_now().await;
    }
    assert!(!closed.is_empty());
    assert!(owned_runtime::abort_and_join_connections(&mut closed).await.is_ok());
}

#[tokio::test]
async fn shutdown_propagates_completed_connection_failure() {
    let mut failed = tokio::task::JoinSet::new();
    let failed_task = failed.spawn(async {
        Err(shared_errors::Error::Validation { reason: "watch setup failed".to_owned() })
    });
    while !failed_task.is_finished() {
        tokio::task::yield_now().await;
    }
    assert!(!failed.is_empty());
    let failure = owned_runtime::abort_and_join_connections(&mut failed).await;
    match failure {
        Err(shared_errors::DaemonBootstrapError::Io { source, .. }) => {
            assert!(matches!(
                source.get_ref().and_then(|error| error.downcast_ref::<shared_errors::Error>()),
                Some(shared_errors::Error::Validation { reason }) if reason == "watch setup failed"
            ));
        }
        other => panic!("unexpected connection failure: {other:?}"),
    }
}

#[tokio::test]
async fn shutdown_reports_panics_and_tolerates_abort_cancellation() {
    let mut panicked = tokio::task::JoinSet::new();
    let panicked_task = panicked.spawn(async { panic!("connection task panicked") });
    while !panicked_task.is_finished() {
        tokio::task::yield_now().await;
    }
    assert!(!panicked.is_empty());
    let failure = owned_runtime::abort_and_join_connections(&mut panicked).await;
    assert!(matches!(
        failure,
        Err(shared_errors::DaemonBootstrapError::ConnectionTaskFailed { .. })
    ));

    let mut cancelled = tokio::task::JoinSet::new();
    cancelled.spawn(std::future::pending::<shared_errors::Result<()>>());
    assert!(!cancelled.is_empty());
    assert!(owned_runtime::abort_and_join_connections(&mut cancelled).await.is_ok());
}

#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_millis(50);
#[cfg(unix)]
const WORKER_TIMEOUT: Duration = Duration::from_secs(1);

#[cfg(unix)]
#[test]
fn gui_and_cli_share_a_per_account_inbox_lock() {
    use std::sync::mpsc;

    let directory = tempfile::tempdir().unwrap();
    let gui = store::open_app_sql_store(directory.path()).unwrap();
    let cli = store::open_peer_sql_store(directory.path()).unwrap();
    let account = store::RecordId::generate().unwrap();
    let unrelated_account = store::RecordId::generate().unwrap();
    let gui_lock = gui.pull_request_inbox_lock();
    let cli_lock = cli.pull_request_inbox_lock();
    let held = gui_lock.acquire(&account).unwrap();
    drop(gui_lock.acquire(&unrelated_account).unwrap());

    let (started_tx, started_rx) = mpsc::channel();
    let (acquired_tx, acquired_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let guard = cli_lock.acquire(&account).unwrap();
        acquired_tx.send(()).unwrap();
        drop(guard);
    });
    started_rx.recv_timeout(WORKER_TIMEOUT).unwrap();
    assert!(acquired_rx.recv_timeout(LOCK_WAIT_TIMEOUT).is_err());
    drop(held);
    acquired_rx.recv_timeout(WORKER_TIMEOUT).unwrap();
    worker.join().unwrap();
}

#[cfg(unix)]
#[test]
fn inbox_and_refresh_locks_use_separate_namespaces() {
    use std::sync::mpsc;

    let directory = tempfile::tempdir().unwrap();
    let gui = store::open_app_sql_store(directory.path()).unwrap();
    let account = store::RecordId::generate().unwrap();
    let held = gui.pull_request_inbox_lock().acquire(&account).unwrap();
    let refresh_lock = gui.provider_refresh_lock();
    let owner_id = account.as_str().to_owned();
    let (acquired_tx, acquired_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let guard = refresh_lock.acquire(&owner_id).unwrap();
        acquired_tx.send(()).unwrap();
        drop(guard);
    });
    acquired_rx.recv_timeout(WORKER_TIMEOUT).unwrap();
    drop(held);
    worker.join().unwrap();
}

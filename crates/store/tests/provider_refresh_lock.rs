#[cfg(unix)]
#[test]
fn gui_and_cli_share_a_per_account_refresh_lock() {
    use std::sync::mpsc;
    use std::time::Duration;

    let directory = tempfile::tempdir().unwrap();
    let gui = store::open_app_sql_store(directory.path()).unwrap();
    let cli = store::open_peer_sql_store(directory.path()).unwrap();
    let gui_lock = gui.provider_refresh_lock();
    let cli_lock = cli.provider_refresh_lock();
    let held = gui_lock.acquire("account-a").unwrap();
    let other = cli_lock.acquire("account-b").unwrap();
    drop(other);

    let (started_tx, started_rx) = mpsc::channel();
    let (acquired_tx, acquired_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let guard = cli_lock.acquire("account-a").unwrap();
        acquired_tx.send(()).unwrap();
        drop(guard);
    });
    started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(acquired_rx.recv_timeout(Duration::from_millis(50)).is_err());
    drop(held);
    acquired_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    worker.join().unwrap();
}

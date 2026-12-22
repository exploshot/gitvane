use std::sync::Arc;
use std::time::Duration;

use store::engine::{PROBE_SYNCED, RecordKey, WriteSet};
use tokio::sync::watch;

const DEADLINE: Duration = Duration::from_secs(5);

async fn changed<T: Clone>(receiver: &mut watch::Receiver<T>) {
    tokio::time::timeout(DEADLINE, receiver.changed()).await.unwrap().unwrap();
    receiver.borrow_and_update();
}

fn commit(engine: &store::engine::Engine) {
    let mut writes = WriteSet::new();
    writes.put(&PROBE_SYNCED, &RecordKey::new().u64(1), &"changed".to_owned()).unwrap();
    engine.submit(writes).unwrap().wait().unwrap();
}

#[tokio::test]
async fn second_handle_commit_wakes_profile_subscriber() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let bus = store.bus().unwrap();
    let peer = store::engine::Engine::open(
        &store::durable_engine_path(root.path()),
        store::engine::DEFAULT_COMMIT_LIMITS,
    )
    .unwrap();
    let mut changes = store.profile_changes();
    bus.activate_profile_changes();
    changed(&mut changes).await;
    commit(&peer);
    changed(&mut changes).await;
    assert!(store.profile_change_status().borrow().is_ok());
    bus.deactivate_profile_changes();
    peer.close().unwrap();
}

#[tokio::test]
async fn profile_watcher_reports_faults_and_recovers_on_ensure() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let bus = store.bus().unwrap();
    let mut status = store.profile_change_status();
    let mut changes = store.profile_changes();
    store.fail_next_profile_change_attempts_for_test(1);
    bus.activate_profile_changes();
    changed(&mut status).await;
    assert!(status.borrow().is_err());
    assert_eq!(*changes.borrow(), 0);
    bus.ensure_profile_changes();
    changed(&mut changes).await;
    assert!(status.borrow().is_ok());
    bus.deactivate_profile_changes();
}

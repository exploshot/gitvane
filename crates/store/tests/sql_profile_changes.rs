use std::sync::Arc;
use std::time::Duration;

use store::engine::{PROBE_SYNCED, RecordKey, RecordVersion, WriteSet};
use tokio::sync::watch;

const DEADLINE: Duration = Duration::from_secs(5);
const IDLE_WINDOW: Duration = Duration::from_millis(750);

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
async fn idle_profile_subscriber_does_not_poll() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let bus = store.bus().unwrap();
    let mut attempts = store.profile_change_attempts_for_test();
    let mut changes = store.profile_changes();
    bus.activate_profile_changes();
    changed(&mut attempts).await;
    changed(&mut changes).await;
    assert!(*attempts.borrow() > 0);
    assert!(tokio::time::timeout(IDLE_WINDOW, attempts.changed()).await.is_err());
    assert!(!changes.has_changed().unwrap());
    bus.deactivate_profile_changes();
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
async fn profile_watcher_consumes_a_change_sent_before_it_subscribes() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let bus = store.bus().unwrap();
    let (source, mut receiver) = watch::channel(RecordVersion::ABSENT);
    let mut changes = store.profile_changes();
    source.send_replace(RecordVersion::ABSENT);
    receiver.mark_unchanged();
    assert!(!receiver.has_changed().unwrap());
    store.override_profile_change_source_for_test(receiver).unwrap();
    bus.activate_profile_changes();
    changed(&mut changes).await;
    source.send_replace(RecordVersion::ABSENT);
    changed(&mut changes).await;
    assert!(store.profile_change_status().borrow().is_ok());
    bus.deactivate_profile_changes();
}

#[tokio::test]
async fn closed_engine_sender_reports_once_and_can_recover() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let bus = store.bus().unwrap();
    let (source, receiver) = watch::channel(RecordVersion::ABSENT);
    store.override_profile_change_source_for_test(receiver).unwrap();
    let mut status = store.profile_change_status();
    let mut changes = store.profile_changes();
    bus.activate_profile_changes();
    changed(&mut changes).await;
    drop(source);
    changed(&mut status).await;
    assert!(status.borrow().is_err());
    assert!(tokio::time::timeout(IDLE_WINDOW, status.changed()).await.is_err());
    bus.ensure_profile_changes();
    changed(&mut status).await;
    assert!(status.borrow().is_ok());
    changed(&mut changes).await;
    bus.deactivate_profile_changes();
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

#[tokio::test]
async fn idle_profile_watcher_shutdown_joins_without_an_engine_commit() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let bus = store.bus().unwrap();
    let mut changes = store.profile_changes();
    bus.activate_profile_changes();
    changed(&mut changes).await;
    let (done, finished) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        drop(bus);
        drop(store);
        done.send(()).unwrap();
    });
    tokio::time::timeout(DEADLINE, finished).await.unwrap().unwrap();
}

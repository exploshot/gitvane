use std::sync::Arc;
use std::time::Duration;

use store::engine::{RecordKey, STACK_PLAN_TITLES, WriteSet};
use tokio::sync::watch;

const DEADLINE: Duration = Duration::from_secs(5);

async fn changed<T: Clone>(receiver: &mut watch::Receiver<T>) {
    tokio::time::timeout(DEADLINE, receiver.changed()).await.unwrap().unwrap();
    receiver.borrow_and_update();
}

fn commit(engine: &store::engine::Engine) {
    let mut writes = WriteSet::new();
    writes.put(&STACK_PLAN_TITLES, &RecordKey::new().u64(1), &"changed".to_owned()).unwrap();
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

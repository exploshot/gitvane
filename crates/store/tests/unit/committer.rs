use super::super::{
    DEFAULT_COMMIT_LIMITS, Engine, PendingCommit, RecordKey, STACK_PLAN_TITLES, WriteSet,
};
use shared_errors::Error;
use std::time::Duration;

const BUSY_WAIT: Duration = Duration::from_millis(50);

fn submit(engine: &Engine, key: &RecordKey) -> PendingCommit {
    let mut set = WriteSet::new();
    set.put(&STACK_PLAN_TITLES, key, &"value".to_owned()).unwrap();
    engine.submit(set).unwrap()
}

#[test]
fn a_write_that_timed_out_behind_another_writer_never_lands() {
    let engine =
        Engine::open_on_backend(redb::backends::InMemoryBackend::new(), DEFAULT_COMMIT_LIMITS)
            .unwrap();
    let withdrawn = RecordKey::new().text("withdrawn");
    let retried = RecordKey::new().text("retried");
    let blocking = engine.database.begin_write().unwrap();
    let refused = submit(&engine, &withdrawn).wait_within(BUSY_WAIT);
    assert!(matches!(refused, Err(Error::StoreBusy { .. })), "{refused:?}");
    blocking.abort().unwrap();
    submit(&engine, &retried).wait().unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert!(snapshot.get(&STACK_PLAN_TITLES, &retried).unwrap().is_some());
    assert!(snapshot.get(&STACK_PLAN_TITLES, &withdrawn).unwrap().is_none());
    drop(snapshot);
    engine.close().unwrap();
}

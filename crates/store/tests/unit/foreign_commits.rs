use super::*;

#[test]
fn overflow_without_paths_requests_a_refresh() {
    let signals = Signals::default();
    signals.deliver(
        Ok(Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)),
        OsStr::new("engine.redb"),
    );
    assert!(signals.pending.load(Ordering::Acquire));
}

#[tokio::test]
async fn notify_error_refreshes_closes_subscribers_and_allows_clean_shutdown() {
    use super::super::{
        RecordVersion,
        table::{ENGINE_RECORDS, write_commit_counter},
    };
    use std::time::Duration;

    let engine = super::super::Engine::open_on_backend(
        redb::backends::InMemoryBackend::new(),
        super::super::DEFAULT_COMMIT_LIMITS,
    )
    .unwrap();
    let write_counter = |counter| {
        let transaction = engine.database.begin_write().unwrap();
        write_commit_counter(&mut transaction.open_table(ENGINE_RECORDS).unwrap(), counter)
            .unwrap();
        transaction.commit().unwrap();
    };
    let initial = engine.snapshot().unwrap().commit_counter().unwrap().successor().unwrap();
    write_counter(initial);
    let (sender, mut receiver) = tokio::sync::watch::channel(RecordVersion::ABSENT);
    let published = Arc::new(PublishedCounter::new(sender));
    let signals = Arc::new(Signals::default());
    let observer = {
        let signals = Arc::clone(&signals);
        let database = Arc::clone(&engine.database);
        let published = Arc::clone(&published);
        thread::spawn(move || observe(&signals, &database, &published))
    };
    signals.observer.set(observer.thread().clone()).unwrap();
    let watch =
        ForeignCommitWatch { signals: signals.clone(), watcher: None, observer: Some(observer) };
    const WAIT: Duration = Duration::from_secs(5);
    tokio::time::timeout(WAIT, receiver.changed()).await.unwrap().unwrap();
    assert_eq!(*receiver.borrow_and_update(), initial);
    let recovered = initial.successor().unwrap();
    write_counter(recovered);
    signals.deliver(Err(notify::Error::generic("transient")), OsStr::new("engine.redb"));
    tokio::time::timeout(WAIT, async { while receiver.changed().await.is_ok() {} }).await.unwrap();
    assert_eq!(*receiver.borrow(), recovered);
    assert!(!signals.pending.load(Ordering::Acquire));
    watch.stop().unwrap();
    engine.close().unwrap();
}

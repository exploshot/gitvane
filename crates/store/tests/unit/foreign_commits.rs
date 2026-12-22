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

#[test]
fn transient_notify_error_refreshes_and_keeps_publication_open() {
    let engine = super::super::Engine::open_on_backend(
        redb::backends::InMemoryBackend::new(),
        super::super::DEFAULT_COMMIT_LIMITS,
    )
    .unwrap();
    let (sender, receiver) = tokio::sync::watch::channel(*engine.subscribe().borrow());
    let published = PublishedCounter::new(sender);
    let signals = Signals::default();
    signals.deliver(Err(notify::Error::generic("transient")), OsStr::new("engine.redb"));
    assert!(signals.pending.load(Ordering::Acquire));
    signals.stopped.store(true, Ordering::Release);
    thread::current().unpark();
    observe(&signals, &engine.database, &published).unwrap();
    assert!(matches!(receiver.has_changed(), Ok(false)));
    assert!(signals.failure.get().is_some());
}

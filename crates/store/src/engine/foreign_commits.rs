use std::{
    ffi::OsStr,
    fs,
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle, Thread},
};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use redb::Database;
use shared_errors::Error;

use super::{published::PublishedCounter, snapshot::Snapshot, table::ENGINE_SUBJECT};
use crate::error::{store_err, store_failure};

const OBSERVER_THREAD: &str = "gitvane-store-observer";

#[derive(Default)]
struct Signals {
    pending: AtomicBool,
    stopped: AtomicBool,
    failure: OnceLock<Error>,
    observer: OnceLock<Thread>,
}

impl Signals {
    fn wake(&self) {
        if let Some(observer) = self.observer.get() {
            observer.unpark();
        }
    }

    fn deliver(&self, event: notify::Result<Event>, file_name: &OsStr) {
        let changed = match event {
            Ok(event) => modifies(&event, file_name),
            Err(error) => {
                self.failure.get_or_init(|| store_err("watch", ENGINE_SUBJECT)(error));
                true
            }
        };
        if changed {
            self.pending.store(true, Ordering::Release);
            self.wake();
        }
    }
}

pub(super) struct ForeignCommitWatch {
    signals: Arc<Signals>,
    watcher: Option<RecommendedWatcher>,
    observer: Option<JoinHandle<Result<(), Error>>>,
}

impl ForeignCommitWatch {
    pub(super) fn start(
        path: &Path,
        database: Arc<Database>,
        published: Arc<PublishedCounter>,
    ) -> Result<Self, Error> {
        let location = fs::canonicalize(path).map_err(store_err("resolve", ENGINE_SUBJECT))?;
        let file_name = location.file_name().map(ToOwned::to_owned).ok_or_else(|| {
            store_failure("watch", ENGINE_SUBJECT, "engine path has no file name")
        })?;
        let signals = Arc::new(Signals::default());
        let observer = {
            let signals = Arc::clone(&signals);
            thread::Builder::new()
                .name(OBSERVER_THREAD.to_owned())
                .spawn(move || observe(&signals, &database, &published))
                .map_err(store_err("spawn_observer", ENGINE_SUBJECT))?
        };
        signals.observer.get_or_init(|| observer.thread().clone());
        let mut watch =
            Self { signals: Arc::clone(&signals), watcher: None, observer: Some(observer) };
        let mut watcher =
            notify::recommended_watcher(move |event| signals.deliver(event, &file_name))
                .map_err(store_err("watch", ENGINE_SUBJECT))?;
        watcher
            .watch(&location, RecursiveMode::NonRecursive)
            .map_err(store_err("watch", ENGINE_SUBJECT))?;
        watch.watcher = Some(watcher);
        Ok(watch)
    }

    pub(super) fn stop(mut self) -> Result<(), Error> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<(), Error> {
        drop(self.watcher.take());
        self.signals.stopped.store(true, Ordering::Release);
        self.signals.wake();
        match self.observer.take() {
            Some(observer) => {
                observer.join().map_err(|_panic| {
                    store_failure("close", ENGINE_SUBJECT, "observer thread panicked")
                })??;
                match self.signals.failure.get() {
                    Some(error) => Err(error.clone()),
                    None => Ok(()),
                }
            }
            None => Ok(()),
        }
    }
}

impl Drop for ForeignCommitWatch {
    fn drop(&mut self) {
        drop(self.shutdown());
    }
}

fn observe(
    signals: &Signals,
    database: &Database,
    published: &PublishedCounter,
) -> Result<(), Error> {
    match follow(signals, database, published) {
        Ok(()) => Ok(()),
        Err(error) => published.close().and(Err(error)),
    }
}

fn follow(
    signals: &Signals,
    database: &Database,
    published: &PublishedCounter,
) -> Result<(), Error> {
    refresh(database, published)?;
    loop {
        thread::park();
        if signals.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        if signals.pending.swap(false, Ordering::AcqRel) {
            refresh(database, published)?;
        }
    }
}

fn refresh(database: &Database, published: &PublishedCounter) -> Result<(), Error> {
    published.advance(Snapshot::begin(database)?.commit_counter()?)
}

fn modifies(event: &Event, file_name: &OsStr) -> bool {
    event.need_rescan()
        || matches!(
            event.kind,
            EventKind::Modify(_) | EventKind::Create(_) | EventKind::Any | EventKind::Other
        ) && event.paths.iter().any(|path| path.file_name() == Some(file_name))
}

#[cfg(test)]
#[path = "../../tests/unit/foreign_commits.rs"]
mod tests;

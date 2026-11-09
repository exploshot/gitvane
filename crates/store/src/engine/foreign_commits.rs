use std::{
    ffi::{OsStr, OsString},
    fs,
    path::Path,
    sync::{
        Arc,
        mpsc::{self, Receiver, SendError},
    },
    thread::{self, JoinHandle},
};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use redb::Database;
use shared_errors::Error;
use tokio::sync::watch;

use super::{keyspace::RecordVersion, snapshot::Snapshot, table::ENGINE_SUBJECT};
use crate::error::{store_err, store_failure};

const OBSERVER_THREAD: &str = "gitvane-store-observer";

pub(super) fn advance(published: &watch::Sender<RecordVersion>, counter: RecordVersion) {
    published.send_if_modified(|current| {
        let advanced = counter > *current;
        if advanced {
            *current = counter;
        }
        advanced
    });
}

pub(super) struct ForeignCommitWatch {
    watcher: Option<RecommendedWatcher>,
    observer: Option<JoinHandle<Result<(), Error>>>,
}

impl ForeignCommitWatch {
    pub(super) fn start(
        path: &Path,
        database: Arc<Database>,
        published: Arc<watch::Sender<RecordVersion>>,
    ) -> Result<Self, Error> {
        let location = fs::canonicalize(path).map_err(store_err("resolve", ENGINE_SUBJECT))?;
        let file_name = location.file_name().map(ToOwned::to_owned).ok_or_else(|| {
            store_failure("watch", ENGINE_SUBJECT, "engine path has no file name")
        })?;
        let directory = location.parent().ok_or_else(|| {
            store_failure("watch", ENGINE_SUBJECT, "engine path has no directory")
        })?;
        let (events, inbox) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            match events.send(event) {
                Ok(()) => {}
                Err(SendError(_observer_stopped)) => {}
            }
        })
        .map_err(store_err("watch", ENGINE_SUBJECT))?;
        watcher
            .watch(directory, RecursiveMode::NonRecursive)
            .map_err(store_err("watch", ENGINE_SUBJECT))?;
        let observer = thread::Builder::new()
            .name(OBSERVER_THREAD.to_owned())
            .spawn(move || observe(&inbox, &database, &published, &file_name))
            .map_err(store_err("spawn_observer", ENGINE_SUBJECT))?;
        Ok(Self { watcher: Some(watcher), observer: Some(observer) })
    }

    pub(super) fn stop(mut self) -> Result<(), Error> {
        drop(self.watcher.take());
        match self.observer.take() {
            Some(observer) => observer.join().map_err(|_panic| {
                store_failure("close", ENGINE_SUBJECT, "observer thread panicked")
            })?,
            None => Ok(()),
        }
    }
}

fn observe(
    inbox: &Receiver<notify::Result<Event>>,
    database: &Database,
    published: &watch::Sender<RecordVersion>,
    file_name: &OsStr,
) -> Result<(), Error> {
    refresh(database, published)?;
    while let Ok(event) = inbox.recv() {
        let event = event.map_err(store_err("watch", ENGINE_SUBJECT))?;
        if modifies(&event, file_name) {
            refresh(database, published)?;
        }
    }
    Ok(())
}

fn refresh(database: &Database, published: &watch::Sender<RecordVersion>) -> Result<(), Error> {
    advance(published, Snapshot::begin(database)?.commit_counter()?);
    Ok(())
}

fn modifies(event: &Event, file_name: &OsStr) -> bool {
    matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_))
        && event.paths.iter().any(|path| path.file_name() == Some(file_name))
}

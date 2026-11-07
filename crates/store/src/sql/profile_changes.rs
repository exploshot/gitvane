use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use diesel::prelude::*;
use diesel::sql_types::BigInt;
use shared_errors::Result;
use tokio::sync::watch;

use crate::sql::connection::establish_reader;
use crate::sql::error::{sql_err, sql_failure};
use crate::sql::tables::SQL_DATABASE_SUBJECT;

pub const BUS_CROSS_PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(250);
const PROFILE_CHANGE_THREAD_NAME: &str = "ngg-profile-changes";
const PROFILE_CHANGE_OPERATION: &str = "sql_profile_change_watch";
const PROFILE_CHANGE_SPAWN_OPERATION: &str = "sql_profile_change_spawn";
// see NGG-1951 NGG-2249
const DATA_VERSION_PRAGMA: &str = "PRAGMA data_version";
const CONTROL_POISONED: &str = "profile change watcher control lock is poisoned";
const WORKER_POISONED: &str = "profile change watcher worker lock is poisoned";
const ACTIVATION_EXHAUSTED: &str = "profile change watcher activations exhausted";
const ACTIVATION_UNDERFLOW: &str = "profile change watcher deactivated without an activation";
const REOPEN_EXHAUSTED: &str = "profile change watcher reopen generation exhausted";
const REVISION_EXHAUSTED: &str = "profile change revision exhausted";
const WATCHER_STOPPED: &str = "profile change watcher is stopped";
const WORKER_PANICKED: &str = "profile change watcher thread panicked";
const INITIAL_REVISION: u64 = 0;
const INITIAL_GENERATION: u64 = 0;
const _: () = assert!(!BUS_CROSS_PROCESS_POLL_INTERVAL.is_zero());

#[derive(QueryableByName)]
struct DataVersion {
    #[diesel(sql_type = BigInt)]
    data_version: i64,
}

struct Control {
    active: usize,
    stopped: bool,
    reopen_generation: u64,
}

struct Shared {
    control: Mutex<Control>,
    wake: Condvar,
}

pub(crate) struct ProfileChangeWatcher {
    path: PathBuf,
    shared: Arc<Shared>,
    changes: watch::Sender<u64>,
    status: watch::Sender<Result<()>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ProfileChangeWatcher {
    pub(crate) fn new(path: PathBuf) -> Self {
        let (changes, _) = watch::channel(INITIAL_REVISION);
        let (status, _) = watch::channel(Ok(()));
        Self {
            path,
            shared: Arc::new(Shared {
                control: Mutex::new(Control {
                    active: 0,
                    stopped: false,
                    reopen_generation: INITIAL_GENERATION,
                }),
                wake: Condvar::new(),
            }),
            changes,
            status,
            worker: Mutex::new(None),
        }
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub(crate) fn status(&self) -> watch::Receiver<Result<()>> {
        self.status.subscribe()
    }

    pub(crate) fn activate(&self) -> Result<()> {
        self.status.borrow().clone()?;
        let mut worker = self.worker.lock().map_err(|_| failure(WORKER_POISONED))?;
        {
            let mut control = lock(&self.shared)?;
            if control.stopped {
                return Err(failure(WATCHER_STOPPED));
            }
            control.active =
                control.active.checked_add(1).ok_or_else(|| failure(ACTIVATION_EXHAUSTED))?;
        }
        if worker.is_none() {
            match self.spawn() {
                Ok(handle) => *worker = Some(handle),
                Err(error) => {
                    let mut control = lock(&self.shared)?;
                    control.active = control
                        .active
                        .checked_sub(1)
                        .ok_or_else(|| failure(ACTIVATION_UNDERFLOW))?;
                    return Err(error);
                }
            }
        }
        self.shared.wake.notify_all();
        Ok(())
    }

    pub(crate) fn deactivate(&self) -> Result<()> {
        let mut control = lock(&self.shared)?;
        control.active =
            control.active.checked_sub(1).ok_or_else(|| failure(ACTIVATION_UNDERFLOW))?;
        drop(control);
        self.shared.wake.notify_all();
        Ok(())
    }

    pub(crate) fn reopen(&self) -> Result<()> {
        let mut control = lock(&self.shared)?;
        control.reopen_generation =
            control.reopen_generation.checked_add(1).ok_or_else(|| failure(REOPEN_EXHAUSTED))?;
        drop(control);
        self.shared.wake.notify_all();
        Ok(())
    }

    pub(crate) fn stop(&self) -> Result<()> {
        let stopped = lock(&self.shared).map(|mut control| control.stopped = true);
        self.shared.wake.notify_all();
        stopped
    }

    pub(crate) fn join(&self) -> Result<()> {
        let stopped = self.stop();
        let handle = self.worker.lock().map_err(|_| failure(WORKER_POISONED))?.take();
        if let Some(handle) = handle {
            handle.join().map_err(|_| failure(WORKER_PANICKED))?;
        }
        stopped
    }

    fn spawn(&self) -> Result<JoinHandle<()>> {
        let path = self.path.clone();
        let shared = Arc::clone(&self.shared);
        let changes = self.changes.clone();
        let status = self.status.clone();
        std::thread::Builder::new()
            .name(PROFILE_CHANGE_THREAD_NAME.to_string())
            .spawn(move || {
                if let Err(error) = watch_profile(&path, &shared, &changes) {
                    status.send_replace(Err(error));
                }
            })
            .map_err(sql_err(PROFILE_CHANGE_SPAWN_OPERATION, SQL_DATABASE_SUBJECT))
    }
}

fn watch_profile(path: &Path, shared: &Shared, changes: &watch::Sender<u64>) -> Result<()> {
    let mut connection = None;
    let mut observed = None;
    let mut generation = INITIAL_GENERATION;
    let mut control = lock(shared)?;
    loop {
        if control.stopped {
            return Ok(());
        }
        if control.active == 0 {
            connection = None;
            observed = None;
            control = shared.wake.wait(control).map_err(|_| failure(CONTROL_POISONED))?;
            continue;
        }
        if control.reopen_generation != generation {
            generation = control.reopen_generation;
            connection = None;
            observed = None;
        }
        drop(control);
        let current = read_data_version(path, &mut connection)?;
        if observed != Some(current) {
            observed = Some(current);
            bump(changes)?;
        }
        control = lock(shared)?;
        if control.stopped || control.active == 0 || control.reopen_generation != generation {
            continue;
        }
        control = shared
            .wake
            .wait_timeout(control, BUS_CROSS_PROCESS_POLL_INTERVAL)
            .map_err(|_| failure(CONTROL_POISONED))?
            .0;
    }
}

fn read_data_version(path: &Path, slot: &mut Option<SqliteConnection>) -> Result<i64> {
    let mut connection = match slot.take() {
        Some(connection) => connection,
        None => establish_reader(path)?,
    };
    let row: DataVersion = diesel::sql_query(DATA_VERSION_PRAGMA)
        .get_result(&mut connection)
        .map_err(sql_err(PROFILE_CHANGE_OPERATION, SQL_DATABASE_SUBJECT))?;
    *slot = Some(connection);
    Ok(row.data_version)
}

fn bump(changes: &watch::Sender<u64>) -> Result<()> {
    if changes.send_if_modified(|revision| match revision.checked_add(1) {
        Some(next) => {
            *revision = next;
            true
        }
        None => false,
    }) {
        Ok(())
    } else {
        Err(failure(REVISION_EXHAUSTED))
    }
}

fn lock(shared: &Shared) -> Result<MutexGuard<'_, Control>> {
    shared.control.lock().map_err(|_| failure(CONTROL_POISONED))
}

fn failure(detail: &str) -> shared_errors::Error {
    sql_failure(PROFILE_CHANGE_OPERATION, SQL_DATABASE_SUBJECT, detail.to_owned())
}

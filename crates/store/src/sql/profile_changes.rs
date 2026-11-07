use std::path::{Path, PathBuf};
#[cfg(feature = "test-support")]
use std::sync::atomic::{AtomicU32, Ordering};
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
const PROFILE_CHANGE_RETRY_INITIAL_BACKOFF: Duration = BUS_CROSS_PROCESS_POLL_INTERVAL;
const PROFILE_CHANGE_RETRY_MAX_BACKOFF: Duration = Duration::from_secs(8);
const PROFILE_CHANGE_RETRY_GROWTH: u32 = 2;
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
const WORKER_PANICKED: &str = "profile change watcher thread panicked";
#[cfg(feature = "test-support")]
const INJECTED_FAULT: &str = "profile change watcher injected test fault";
const INITIAL_REVISION: u64 = 0;
const INITIAL_GENERATION: u64 = 0;
const _: () = assert!(!BUS_CROSS_PROCESS_POLL_INTERVAL.is_zero());
const _: () = assert!(!PROFILE_CHANGE_RETRY_INITIAL_BACKOFF.is_zero());
const _: () = assert!(
    PROFILE_CHANGE_RETRY_INITIAL_BACKOFF.as_nanos() <= PROFILE_CHANGE_RETRY_MAX_BACKOFF.as_nanos()
);
const _: () = assert!(PROFILE_CHANGE_RETRY_GROWTH > 1);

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

#[cfg(feature = "test-support")]
#[derive(Clone)]
struct Probe {
    faults: Arc<AtomicU32>,
    polls: watch::Sender<u64>,
}

#[derive(Clone)]
struct Poller {
    path: PathBuf,
    shared: Arc<Shared>,
    changes: watch::Sender<u64>,
    status: watch::Sender<Result<()>>,
    #[cfg(feature = "test-support")]
    probe: Probe,
}

pub(crate) struct ProfileChangeWatcher {
    poller: Poller,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ProfileChangeWatcher {
    pub(crate) fn new(path: PathBuf) -> Self {
        let (changes, _) = watch::channel(INITIAL_REVISION);
        let (status, _) = watch::channel(Ok(()));
        Self {
            poller: Poller {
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
                #[cfg(feature = "test-support")]
                probe: Probe {
                    faults: Arc::new(AtomicU32::new(0)),
                    polls: watch::channel(INITIAL_REVISION).0,
                },
            },
            worker: Mutex::new(None),
        }
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.poller.changes.subscribe()
    }

    pub(crate) fn status(&self) -> watch::Receiver<Result<()>> {
        self.poller.status.subscribe()
    }

    pub(crate) fn is_open(&self) -> Result<bool> {
        lock(&self.poller.shared).map(|control| !control.stopped)
    }

    pub(crate) fn activate(&self) {
        let counted = lock(&self.poller.shared).and_then(|mut control| {
            control.active =
                control.active.checked_add(1).ok_or_else(|| failure(ACTIVATION_EXHAUSTED))?;
            Ok(())
        });
        match counted {
            Ok(()) => self.ensure_running(),
            Err(error) => self.poller.report(error),
        }
    }

    pub(crate) fn deactivate(&self) {
        let released = lock(&self.poller.shared).and_then(|mut control| {
            control.active =
                control.active.checked_sub(1).ok_or_else(|| failure(ACTIVATION_UNDERFLOW))?;
            Ok(())
        });
        self.poller.shared.wake.notify_all();
        if let Err(error) = released {
            self.poller.report(error);
        }
    }

    pub(crate) fn ensure_running(&self) {
        if let Err(error) = self.start_when_needed() {
            self.poller.report(error);
        }
        self.poller.shared.wake.notify_all();
    }

    pub(crate) fn reopen(&self) -> Result<()> {
        let mut control = lock(&self.poller.shared)?;
        control.reopen_generation =
            control.reopen_generation.checked_add(1).ok_or_else(|| failure(REOPEN_EXHAUSTED))?;
        drop(control);
        self.poller.shared.wake.notify_all();
        Ok(())
    }

    pub(crate) fn stop(&self) -> Result<()> {
        let stopped = lock(&self.poller.shared).map(|mut control| control.stopped = true);
        self.poller.shared.wake.notify_all();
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

    #[cfg(feature = "test-support")]
    pub(crate) fn fail_next_polls_for_test(&self, count: u32) {
        self.poller.probe.faults.store(count, Ordering::Release);
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn polls_for_test(&self) -> watch::Receiver<u64> {
        self.poller.probe.polls.subscribe()
    }

    fn start_when_needed(&self) -> Result<()> {
        let mut worker = self.worker.lock().map_err(|_| failure(WORKER_POISONED))?;
        {
            let control = lock(&self.poller.shared)?;
            if control.stopped || control.active == 0 {
                return Ok(());
            }
        }
        if let Some(finished) = worker.take_if(|handle| handle.is_finished()) {
            finished.join().map_err(|_| failure(WORKER_PANICKED))?;
        }
        if worker.is_none() {
            *worker = Some(self.spawn()?);
        }
        Ok(())
    }

    fn spawn(&self) -> Result<JoinHandle<()>> {
        let poller = self.poller.clone();
        std::thread::Builder::new()
            .name(PROFILE_CHANGE_THREAD_NAME.to_string())
            .spawn(move || poller.run())
            .map_err(sql_err(PROFILE_CHANGE_SPAWN_OPERATION, SQL_DATABASE_SUBJECT))
    }
}

impl Poller {
    fn run(&self) {
        if let Err(error) = self.watch() {
            self.report(error);
        }
    }

    fn watch(&self) -> Result<()> {
        let mut connection = None;
        let mut observed = None;
        let mut generation = INITIAL_GENERATION;
        let mut backoff = PROFILE_CHANGE_RETRY_INITIAL_BACKOFF;
        let mut control = lock(&self.shared)?;
        loop {
            if control.stopped {
                return Ok(());
            }
            if control.active == 0 {
                connection = None;
                observed = None;
                backoff = PROFILE_CHANGE_RETRY_INITIAL_BACKOFF;
                control = self.shared.wake.wait(control).map_err(|_| failure(CONTROL_POISONED))?;
                continue;
            }
            if control.reopen_generation != generation {
                generation = control.reopen_generation;
                connection = None;
                observed = None;
                backoff = PROFILE_CHANGE_RETRY_INITIAL_BACKOFF;
            }
            drop(control);
            let pause = match self.poll(&mut connection) {
                Ok(current) => {
                    backoff = PROFILE_CHANGE_RETRY_INITIAL_BACKOFF;
                    self.recover();
                    if observed != Some(current) {
                        observed = Some(current);
                        bump(&self.changes)?;
                    }
                    BUS_CROSS_PROCESS_POLL_INTERVAL
                }
                Err(error) => {
                    observed = None;
                    self.report(error);
                    let pause = backoff;
                    backoff = backoff
                        .saturating_mul(PROFILE_CHANGE_RETRY_GROWTH)
                        .min(PROFILE_CHANGE_RETRY_MAX_BACKOFF);
                    pause
                }
            };
            self.count_poll()?;
            control = lock(&self.shared)?;
            if control.stopped || control.active == 0 || control.reopen_generation != generation {
                continue;
            }
            control = self
                .shared
                .wake
                .wait_timeout(control, pause)
                .map_err(|_| failure(CONTROL_POISONED))?
                .0;
        }
    }

    fn poll(&self, connection: &mut Option<SqliteConnection>) -> Result<i64> {
        self.injected_fault(connection)?;
        read_data_version(&self.path, connection)
    }

    #[cfg(feature = "test-support")]
    fn injected_fault(&self, connection: &mut Option<SqliteConnection>) -> Result<()> {
        if self
            .probe
            .faults
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |faults| faults.checked_sub(1))
            .is_ok()
        {
            *connection = None;
            return Err(failure(INJECTED_FAULT));
        }
        Ok(())
    }

    #[cfg(not(feature = "test-support"))]
    fn injected_fault(&self, _connection: &mut Option<SqliteConnection>) -> Result<()> {
        Ok(())
    }

    #[cfg(feature = "test-support")]
    fn count_poll(&self) -> Result<()> {
        bump(&self.probe.polls)
    }

    #[cfg(not(feature = "test-support"))]
    fn count_poll(&self) -> Result<()> {
        Ok(())
    }

    fn report(&self, error: shared_errors::Error) {
        self.status.send_modify(|status| *status = Err(error));
    }

    fn recover(&self) {
        self.status.send_if_modified(|status| {
            let failed = status.is_err();
            if failed {
                *status = Ok(());
            }
            failed
        });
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

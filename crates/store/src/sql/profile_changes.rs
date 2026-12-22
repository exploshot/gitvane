#[cfg(feature = "test-support")]
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use shared_errors::Result;
use tokio::sync::watch;

use crate::durable_engine::DurableEngine;
use crate::engine::RecordVersion;
use crate::sql::error::{sql_err, sql_failure};
use crate::sql::subjects::STORE_SUBJECT;

const PROFILE_CHANGE_THREAD_NAME: &str = "ngg-profile-changes";
const PROFILE_CHANGE_OPERATION: &str = "sql_profile_change_watch";
const PROFILE_CHANGE_SPAWN_OPERATION: &str = "sql_profile_change_spawn";
#[cfg(feature = "test-support")]
const SOURCE_POISONED: &str = "profile change watcher test source lock is poisoned";
const WORKER_POISONED: &str = "profile change watcher worker lock is poisoned";
const ACTIVATION_EXHAUSTED: &str = "profile change watcher activations exhausted";
const ACTIVATION_UNDERFLOW: &str = "profile change watcher deactivated without an activation";
const REVISION_EXHAUSTED: &str = "profile change revision exhausted";
const ENGINE_CLOSED: &str = "profile change engine notifications closed";
const CONTROL_CLOSED: &str = "profile change watcher control notifications closed";
const WORKER_PANICKED: &str = "profile change watcher thread panicked";
#[cfg(feature = "test-support")]
const INJECTED_FAULT: &str = "profile change watcher injected test fault";
const INITIAL_REVISION: u64 = 0;

struct Control {
    active: usize,
    stopped: bool,
}

#[cfg(feature = "test-support")]
#[derive(Clone)]
struct Probe {
    faults: Arc<AtomicU32>,
    attempts: watch::Sender<u64>,
    source: Arc<Mutex<Option<watch::Receiver<RecordVersion>>>>,
}

#[derive(Clone)]
struct Observer {
    durable: Arc<DurableEngine>,
    control: watch::Sender<Control>,
    changes: watch::Sender<u64>,
    status: watch::Sender<Result<()>>,
    #[cfg(feature = "test-support")]
    probe: Probe,
}

pub(crate) struct ProfileChangeWatcher {
    observer: Observer,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ProfileChangeWatcher {
    pub(crate) fn new(durable: Arc<DurableEngine>) -> Self {
        Self {
            observer: Observer {
                durable,
                control: watch::channel(Control { active: 0, stopped: false }).0,
                changes: watch::channel(INITIAL_REVISION).0,
                status: watch::channel(Ok(())).0,
                #[cfg(feature = "test-support")]
                probe: Probe {
                    faults: Arc::new(AtomicU32::new(0)),
                    attempts: watch::channel(INITIAL_REVISION).0,
                    source: Arc::new(Mutex::new(None)),
                },
            },
            worker: Mutex::new(None),
        }
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.observer.changes.subscribe()
    }

    pub(crate) fn status(&self) -> watch::Receiver<Result<()>> {
        self.observer.status.subscribe()
    }

    pub(crate) fn is_open(&self) -> Result<bool> {
        Ok(!self.observer.control.borrow().stopped)
    }

    pub(crate) fn activate(&self) {
        if self.change_active(|active| active.checked_add(1), ACTIVATION_EXHAUSTED) {
            self.ensure_running();
        }
    }

    pub(crate) fn deactivate(&self) {
        self.change_active(|active| active.checked_sub(1), ACTIVATION_UNDERFLOW);
    }

    pub(crate) fn ensure_running(&self) {
        self.observer.control.send_modify(|_| {});
        if let Err(error) = self.start_when_needed() {
            self.observer.report(error);
        }
    }

    pub(crate) fn stop(&self) -> Result<()> {
        self.observer.control.send_modify(|control| control.stopped = true);
        Ok(())
    }

    fn change_active(&self, change: impl FnOnce(usize) -> Option<usize>, detail: &str) -> bool {
        self.observer.control.send_if_modified(|control| match change(control.active) {
            Some(active) => {
                control.active = active;
                true
            }
            None => {
                self.observer.report(failure(detail));
                false
            }
        })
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
    pub(crate) fn fail_next_attempts_for_test(&self, count: u32) {
        self.observer.probe.faults.store(count, Ordering::Release);
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn attempts_for_test(&self) -> watch::Receiver<u64> {
        self.observer.probe.attempts.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn override_source_for_test(
        &self,
        receiver: watch::Receiver<RecordVersion>,
    ) -> Result<()> {
        *self.observer.probe.source.lock().map_err(|_| failure(SOURCE_POISONED))? = Some(receiver);
        Ok(())
    }

    fn start_when_needed(&self) -> Result<()> {
        let mut worker = self.worker.lock().map_err(|_| failure(WORKER_POISONED))?;
        {
            let control = self.observer.control.borrow();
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
        let observer = self.observer.clone();
        std::thread::Builder::new()
            .name(PROFILE_CHANGE_THREAD_NAME.to_string())
            .spawn(move || observer.run())
            .map_err(sql_err(PROFILE_CHANGE_SPAWN_OPERATION, STORE_SUBJECT))
    }
}

impl Observer {
    fn run(&self) {
        let result = tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(sql_err(PROFILE_CHANGE_SPAWN_OPERATION, STORE_SUBJECT))
            .and_then(|runtime| runtime.block_on(self.watch()));
        if let Err(error) = result {
            self.report(error);
        }
    }

    async fn watch(&self) -> Result<()> {
        let mut wake = self.control.subscribe();
        loop {
            let active = {
                let control = wake.borrow_and_update();
                if control.stopped {
                    return Ok(());
                }
                control.active > 0
            };
            if active {
                match self.follow(&mut wake).await {
                    Ok(()) => continue,
                    Err(error) => {
                        self.report(error);
                        self.count_attempt()?;
                    }
                }
            }
            wake.changed().await.map_err(|_| failure(CONTROL_CLOSED))?;
        }
    }

    async fn follow(&self, wake: &mut watch::Receiver<Control>) -> Result<()> {
        let mut source = self.subscribe()?;
        loop {
            self.injected_fault()?;
            source.has_changed().map_err(|_| failure(ENGINE_CLOSED))?;
            source.mark_unchanged();
            self.recover();
            bump(&self.changes)?;
            self.count_attempt()?;
            tokio::select! {
                biased;
                changed = wake.changed() => {
                    return changed.map_err(|_| failure(CONTROL_CLOSED));
                }
                changed = source.changed() => {
                    changed.map_err(|_| failure(ENGINE_CLOSED))?;
                }
            }
        }
    }

    fn subscribe(&self) -> Result<watch::Receiver<RecordVersion>> {
        #[cfg(feature = "test-support")]
        if let Some(source) = self.probe.source.lock().map_err(|_| failure(SOURCE_POISONED))?.take()
        {
            return Ok(source);
        }
        self.durable
            .with_engine(|engine| Ok(engine.subscribe()))
            .map_err(|error| failure(&error.to_string()))
    }

    #[cfg(feature = "test-support")]
    fn injected_fault(&self) -> Result<()> {
        if self
            .probe
            .faults
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |faults| faults.checked_sub(1))
            .is_ok()
        {
            return Err(failure(INJECTED_FAULT));
        }
        Ok(())
    }

    #[cfg(not(feature = "test-support"))]
    fn injected_fault(&self) -> Result<()> {
        Ok(())
    }

    #[cfg(feature = "test-support")]
    fn count_attempt(&self) -> Result<()> {
        bump(&self.probe.attempts)
    }

    #[cfg(not(feature = "test-support"))]
    fn count_attempt(&self) -> Result<()> {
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

fn failure(detail: &str) -> shared_errors::Error {
    sql_failure(PROFILE_CHANGE_OPERATION, STORE_SUBJECT, detail.to_owned())
}

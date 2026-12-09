use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use shared_errors::Error;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, mpsc};

use crate::repository_watch::{RepositoryWatchEvent, RepositoryWatchService};

const HUB_WINDOW: &str = "repository-hub";
const HUB_OWNER: &str = "hub";
const PATH_NOT_UTF8: &str = "repository path is not valid UTF-8";

type Sink = mpsc::UnboundedSender<RepositoryWatchEvent>;

#[derive(Default)]
struct Fan {
    sinks: HashMap<u64, Sink>,
    ended: bool,
}

impl Fan {
    fn deliver(&mut self, event: &RepositoryWatchEvent, end: bool) {
        self.ended |= end;
        let ended = self.ended;
        self.sinks.retain(|_, sink| sink.send(event.clone()).is_ok() && !ended);
    }
}

struct Entry {
    service: RepositoryWatchService,
    fan: Arc<Mutex<Fan>>,
    holders: AtomicUsize,
    started: Mutex<Option<Result<u32, Error>>>,
}

impl Entry {
    fn new() -> Arc<Self> {
        let fan = Arc::<Mutex<Fan>>::default();
        let service = RepositoryWatchService::new({
            let fanned = Arc::clone(&fan);
            move |event| {
                fanned.blocking_lock().deliver(&event, event.unavailable_reason.is_some());
                Ok(())
            }
        })
        .with_exit_report({
            let fanned = Arc::clone(&fan);
            move |event| {
                let mut fan = fanned.blocking_lock();
                if event.error.is_none() {
                    fan.sinks.clear();
                }
                fan.deliver(&event, true);
            }
        });
        Arc::new(Self { service, fan, holders: AtomicUsize::default(), started: Mutex::default() })
    }

    fn attach(&self, subscription: u32, sink: u64, sender: &Sink) -> Result<bool, Error> {
        self.service.attach_if_running(subscription, || {
            let mut fan = self.fan.blocking_lock();
            let joined = !fan.ended
                && self
                    .holders
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                        (held > 0).then_some(held + 1)
                    })
                    .is_ok();
            if joined {
                fan.sinks.insert(sink, sender.clone());
            }
            Ok(joined)
        })
    }
}

#[derive(Clone)]
pub struct RepositoryWatchHub {
    handle: Handle,
    entries: Arc<Mutex<HashMap<PathBuf, Arc<Entry>>>>,
    next: Arc<AtomicU64>,
}

pub struct HubSubscription {
    pub events: mpsc::UnboundedReceiver<RepositoryWatchEvent>,
    hub: RepositoryWatchHub,
    path: PathBuf,
    entry: Option<Arc<Entry>>,
    sink: u64,
}

impl RepositoryWatchHub {
    pub fn new(handle: Handle) -> Self {
        Self { handle, entries: Arc::default(), next: Arc::default() }
    }

    pub fn subscribe(&self, path: &Path) -> Result<HubSubscription, Error> {
        let repository =
            path.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
        let (sender, events) = mpsc::unbounded_channel();
        let sink = self.next.fetch_add(1, Ordering::Relaxed);
        loop {
            let entry = {
                let mut entries = self.entries.blocking_lock();
                Arc::clone(entries.entry(path.to_path_buf()).or_insert_with(Entry::new))
            };
            let mut started = entry.started.blocking_lock();
            let attached = match started.clone() {
                Some(Err(error)) => return Err(error),
                Some(Ok(subscription)) => entry.attach(subscription, sink, &sender)?,
                None => {
                    entry.fan.blocking_lock().sinks.insert(sink, sender.clone());
                    entry.holders.store(1, Ordering::Release);
                    let result =
                        entry.service.subscribe_exclusive(HUB_WINDOW, HUB_OWNER, repository);
                    *started = Some(result.clone());
                    if let Err(error) = result {
                        self.remove(path, &entry);
                        return Err(error);
                    }
                    true
                }
            };
            drop(started);
            if attached {
                return Ok(HubSubscription {
                    events,
                    hub: self.clone(),
                    path: path.to_path_buf(),
                    entry: Some(entry),
                    sink,
                });
            }
            self.remove(path, &entry);
        }
    }

    fn remove(&self, path: &Path, entry: &Arc<Entry>) {
        let mut entries = self.entries.blocking_lock();
        if entries.get(path).is_some_and(|current| Arc::ptr_eq(current, entry)) {
            entries.remove(path);
        }
    }
}

impl Drop for HubSubscription {
    fn drop(&mut self) {
        let hub = self.hub.clone();
        let path = std::mem::take(&mut self.path);
        let (entry, sink) = (self.entry.take(), self.sink);
        self.hub.handle.spawn_blocking(move || {
            let Some(entry) = entry else { return };
            entry.fan.blocking_lock().sinks.remove(&sink);
            if entry.holders.fetch_sub(1, Ordering::AcqRel) == 1 {
                hub.remove(&path, &entry);
            }
        });
    }
}

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use shared_errors::Error;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, watch};

use crate::blocking::run_blocking;
use crate::dashboard::{DashboardFailure, DashboardService, RowPhase};
use crate::repository_watch::RepositoryWatchService;

pub const DASHBOARD_WATCH_LIMIT: usize = 12;
const WATCH_WINDOW: &str = "dashboard";
const WATCH_OWNER_PREFIX: &str = "dashboard-row-";
const WATCH_OPERATION: &str = "dashboard watch";

struct Wanted {
    open: Vec<PathBuf>,
    shown: bool,
}

struct Held {
    owner: String,
    subscription: u32,
}

struct State {
    held: BTreeMap<String, Held>,
    failed: BTreeMap<String, (u64, DashboardFailure)>,
}

struct Inner {
    service: DashboardService,
    watcher: Arc<RepositoryWatchService>,
    wanted: watch::Sender<Wanted>,
    state: Mutex<State>,
    next_owner: AtomicU64,
}

#[derive(Clone)]
pub struct DashboardWatches {
    handle: Handle,
    inner: Arc<Inner>,
}

impl DashboardWatches {
    pub fn new(handle: Handle, service: DashboardService) -> Self {
        let emitted = service.clone();
        let emit_handle = handle.clone();
        let watcher = Arc::new(RepositoryWatchService::new(move |event| {
            let service = emitted.clone();
            emit_handle.spawn(async move {
                service.refresh_row(&event.repo_path).await;
            });
            Ok(())
        }));
        let (wanted, _) = watch::channel(Wanted { open: Vec::new(), shown: true });
        let inner = Arc::new(Inner {
            service,
            watcher,
            wanted,
            state: Mutex::new(State { held: BTreeMap::new(), failed: BTreeMap::new() }),
            next_owner: AtomicU64::new(0),
        });
        Self { handle, inner }
    }

    pub fn set_open(&self, open: Vec<PathBuf>) {
        let changed = self.inner.wanted.send_if_modified(|wanted| {
            let changed = wanted.open != open;
            wanted.open = open;
            changed
        });
        if changed {
            self.reconcile();
        }
    }

    pub fn set_shown(&self, shown: bool) {
        let changed = self.inner.wanted.send_if_modified(|wanted| {
            let changed = wanted.shown != shown;
            wanted.shown = shown;
            changed
        });
        if changed {
            self.reconcile();
        }
    }

    pub fn reconcile(&self) {
        let inner = Arc::clone(&self.inner);
        self.handle.spawn(async move { inner.reconcile().await });
    }
}

impl Inner {
    fn desired(&self, held: &BTreeMap<String, Held>) -> BTreeSet<String> {
        let wanted = self.wanted.borrow();
        if !wanted.shown {
            return BTreeSet::new();
        }
        self.service.with_snapshot(|snapshot| {
            snapshot
                .rows
                .iter()
                .filter(|row| match row.state.phase() {
                    RowPhase::Ready | RowPhase::Stale => true,
                    RowPhase::Loading => held.contains_key(row.path()),
                    _ => false,
                })
                .filter(|row| !wanted.open.iter().any(|open| open == Path::new(row.path())))
                .take(DASHBOARD_WATCH_LIMIT)
                .map(|row| row.path().to_owned())
                .collect()
        })
    }

    async fn reconcile(&self) {
        let mut state = self.state.lock().await;
        let desired = self.desired(&state.held);
        let generation = self.service.with_snapshot(|snapshot| snapshot.generation);
        let mut released_failure = None;
        let released: Vec<String> =
            state.held.keys().filter(|path| !desired.contains(*path)).cloned().collect();
        for path in released {
            if let Some(watch) = state.held.remove(&path)
                && let Err(error) = self.release(watch).await
            {
                released_failure = Some(watch_failure(&path, &error));
            }
        }
        state.failed.retain(|path, _| desired.contains(path));
        for path in desired {
            let retried = state.failed.get(&path).is_some_and(|(failed, _)| *failed == generation);
            if state.held.contains_key(&path) || retried {
                continue;
            }
            match self.acquire(path.clone()).await {
                Ok(watch) => {
                    state.failed.remove(&path);
                    state.held.insert(path, watch);
                }
                Err(error) => {
                    let failure = watch_failure(&path, &error);
                    state.failed.insert(path, (generation, failure));
                }
            }
        }
        if self.wanted.borrow().shown {
            let failure = released_failure
                .or_else(|| state.failed.values().next().map(|(_, failure)| failure.clone()));
            self.service.set_watch_failure(failure);
        }
    }

    async fn acquire(&self, path: String) -> Result<Held, Error> {
        let watcher = Arc::clone(&self.watcher);
        let owner =
            format!("{WATCH_OWNER_PREFIX}{}", self.next_owner.fetch_add(1, Ordering::Relaxed));
        run_blocking(WATCH_OPERATION, move || {
            let subscription = watcher.subscribe_exclusive(WATCH_WINDOW, &owner, &path)?;
            Ok(Held { owner, subscription })
        })
        .await
    }

    async fn release(&self, held: Held) -> Result<(), Error> {
        let watcher = Arc::clone(&self.watcher);
        run_blocking(WATCH_OPERATION, move || {
            watcher.unsubscribe(WATCH_WINDOW, &held.owner, held.subscription)
        })
        .await
    }
}

fn watch_failure(path: &str, error: &Error) -> DashboardFailure {
    let failure = DashboardFailure::from(error);
    DashboardFailure { code: failure.code, detail: format!("{path}: {}", failure.detail) }
}

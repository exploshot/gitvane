use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use shared_errors::Error;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, watch};

use crate::blocking::run_blocking;
use crate::dashboard::{DashboardService, RowPhase};
use crate::repository_watch::RepositoryWatchService;

pub const DASHBOARD_WATCH_LIMIT: usize = 12;
const WATCH_WINDOW: &str = "dashboard";
const WATCH_OWNER_PREFIX: &str = "dashboard-row-";
const WATCH_OPERATION: &str = "dashboard watch";
const WATCH_OWNER_MISSING: &str = "dashboard watch owner is missing";
const WATCH_GENERATION: u32 = 0;

struct Wanted {
    open: Vec<PathBuf>,
    shown: bool,
}

struct Held {
    owner: String,
    subscription: u32,
}

struct Inner {
    service: DashboardService,
    watcher: Arc<RepositoryWatchService>,
    wanted: watch::Sender<Wanted>,
    held: Mutex<BTreeMap<String, Held>>,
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
            held: Mutex::new(BTreeMap::new()),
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
    fn desired(&self) -> BTreeSet<String> {
        let wanted = self.wanted.borrow();
        if !wanted.shown {
            return BTreeSet::new();
        }
        let snapshot = self.service.snapshot();
        snapshot
            .rows
            .iter()
            .filter(|row| matches!(row.state.phase(), RowPhase::Ready | RowPhase::Stale))
            .filter(|row| !wanted.open.iter().any(|open| open == Path::new(row.path())))
            .take(DASHBOARD_WATCH_LIMIT)
            .map(|row| row.path().to_owned())
            .collect()
    }

    async fn reconcile(&self) {
        let desired = self.desired();
        let mut held = self.held.lock().await;
        let released: Vec<String> =
            held.keys().filter(|path| !desired.contains(*path)).cloned().collect();
        for path in released {
            if let Some(watch) = held.remove(&path)
                && let Err(error) = self.release(watch).await
            {
                self.service.mark_row_unavailable(&path, &error);
            }
        }
        for path in desired {
            if held.contains_key(&path) {
                continue;
            }
            match self.acquire(path.clone()).await {
                Ok(watch) => {
                    held.insert(path, watch);
                }
                Err(error) => {
                    self.service.mark_row_unavailable(&path, &error);
                }
            }
        }
    }

    async fn acquire(&self, path: String) -> Result<Held, Error> {
        let watcher = Arc::clone(&self.watcher);
        let owner =
            format!("{WATCH_OWNER_PREFIX}{}", self.next_owner.fetch_add(1, Ordering::Relaxed));
        run_blocking(WATCH_OPERATION, move || {
            watcher.reset_owner(WATCH_WINDOW, &owner)?;
            let request = watcher
                .begin_subscription(WATCH_WINDOW, &owner)?
                .ok_or_else(|| Error::Ipc { detail: WATCH_OWNER_MISSING.to_owned() })?;
            let subscription = watcher.subscribe(WATCH_WINDOW, request, &path, WATCH_GENERATION)?;
            Ok(Held { owner, subscription: subscription.subscription })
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

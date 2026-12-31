use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use shared_errors::Error;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::blocking::run_blocking;
use crate::dashboard::{DashboardFailure, DashboardService, RowPhase};
use crate::repository_watch_hub::RepositoryWatchHub;

pub const DASHBOARD_WATCH_LIMIT: usize = 12;
const WATCH_OPERATION: &str = "dashboard watch";

struct Held(JoinHandle<()>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct State {
    held: BTreeMap<String, Held>,
    failed: BTreeMap<String, (u64, DashboardFailure)>,
}

struct Inner {
    service: DashboardService,
    watcher: RepositoryWatchHub,
    shown: watch::Sender<bool>,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct DashboardWatches {
    handle: Handle,
    inner: Arc<Inner>,
}

impl DashboardWatches {
    pub fn new(handle: Handle, service: DashboardService, watcher: RepositoryWatchHub) -> Self {
        let (shown, _) = watch::channel(true);
        let inner = Arc::new(Inner {
            service,
            watcher,
            shown,
            state: Mutex::new(State { held: BTreeMap::new(), failed: BTreeMap::new() }),
        });
        Self { handle, inner }
    }

    pub fn set_shown(&self, shown: bool) {
        if self.inner.shown.send_replace(shown) != shown {
            self.reconcile();
        }
    }

    pub fn reconcile(&self) {
        let inner = Arc::clone(&self.inner);
        self.handle.spawn(async move { inner.reconcile().await });
    }
}

impl Inner {
    fn desired(&self, state: &State) -> BTreeSet<String> {
        if !*self.shown.borrow() {
            return BTreeSet::new();
        }
        self.service.with_snapshot(|snapshot| {
            snapshot
                .rows
                .iter()
                .filter(|row| match row.state.phase() {
                    RowPhase::Ready | RowPhase::Stale => true,
                    RowPhase::Loading => {
                        state.held.contains_key(row.path()) || state.failed.contains_key(row.path())
                    }
                    _ => false,
                })
                .filter(|row| !row.state.report().is_some_and(|report| report.status.lore))
                .take(DASHBOARD_WATCH_LIMIT)
                .map(|row| row.path().to_owned())
                .collect()
        })
    }

    async fn reconcile(&self) {
        let mut state = self.state.lock().await;
        let desired = self.desired(&state);
        let generation = self.service.with_snapshot(|snapshot| snapshot.generation);
        let released: Vec<String> =
            state.held.keys().filter(|path| !desired.contains(*path)).cloned().collect();
        for path in released {
            state.held.remove(&path);
        }
        let abandoned: Vec<String> =
            state.failed.keys().filter(|path| !desired.contains(*path)).cloned().collect();
        for path in abandoned {
            state.failed.remove(&path);
            self.service.clear_watch_failure(&path);
        }
        for path in desired {
            let retried = state.failed.get(&path).is_some_and(|(failed, _)| *failed == generation);
            if state.held.contains_key(&path) || retried {
                continue;
            }
            match self.acquire(path.clone()).await {
                Ok(watch) => {
                    state.failed.remove(&path);
                    self.service.clear_watch_failure(&path);
                    state.held.insert(path, watch);
                }
                Err(_) if !Path::new(&path).exists() => {
                    state.held.remove(&path);
                    state.failed.remove(&path);
                    self.service.clear_watch_failure(&path);
                }
                Err(error) => {
                    let failure = watch_failure(&path, &error);
                    self.service.set_watch_failure(path.clone(), failure.clone());
                    state.failed.insert(path, (generation, failure));
                }
            }
        }
    }

    async fn acquire(&self, path: String) -> Result<Held, Error> {
        let watcher = self.watcher.clone();
        let mut subscription =
            run_blocking(WATCH_OPERATION, move || watcher.subscribe(Path::new(&path))).await?;
        let service = self.service.clone();
        Ok(Held(tokio::spawn(async move {
            while let Some(event) = subscription.events.recv().await {
                if event.unavailable_reason.is_some()
                    || event.error.is_some()
                    || event.impact.touches_checkout()
                {
                    service.refresh_row(&event.repo_path).await;
                }
            }
        })))
    }
}

fn watch_failure(path: &str, error: &Error) -> DashboardFailure {
    let failure = DashboardFailure::from(error);
    DashboardFailure { code: failure.code, detail: format!("{path}: {}", failure.detail) }
}

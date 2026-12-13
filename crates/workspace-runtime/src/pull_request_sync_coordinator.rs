use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use shared_errors::Error;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, SnapshotResourceState};
use tokio::sync::{broadcast, watch};
use tokio::task::AbortHandle;

use crate::blocking::run_blocking;
use crate::jobs::GitScheduler;
use crate::pull_request_snapshot::{DeltaSource, SnapshotFuture, run_pull_request_snapshot_sync};

const EVENT_CAPACITY: usize = 256;
const LEASE_OPERATION: &str = "pull_request_sync_lease";
const LEASE_PREFIX: &str = "pr-sync";
const COORDINATOR_POISONED: &str = "pull request sync coordinator state is poisoned";

pub trait SyncBudget: Send + Sync {
    fn retry_after(&self) -> Result<Option<Duration>, Error>;
}

pub trait SnapshotBudgetEnforcer: Send + Sync {
    fn enforce(&self, open: HashSet<PullRequestSnapshotKey>) -> SnapshotFuture<'_, ()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderState {
    Ok,
    RateLimited,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaasState {
    Ok,
    Down,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEvent {
    DeltaQueued(PullRequestSnapshotKey),
    Synced(PullRequestSnapshotKey),
    Failed { key: PullRequestSnapshotKey, reason: String },
    Fault { reason: String },
    ProviderState(ProviderState),
    SaasState(SaasState),
    StoreChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestListObservation {
    pub number: u64,
    pub updated_at: i64,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SyncPriority {
    Background,
    Visible,
}

#[derive(Debug, PartialEq, Eq)]
struct QueuedSync {
    priority: SyncPriority,
    sequence: std::cmp::Reverse<u64>,
    key_number: u64,
    repository: String,
}

impl Ord for QueuedSync {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.priority.cmp(&other.priority).then_with(|| self.sequence.cmp(&other.sequence))
    }
}

impl PartialOrd for QueuedSync {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl QueuedSync {
    fn key(&self) -> PullRequestSnapshotKey {
        PullRequestSnapshotKey {
            provider_repository_id: self.repository.clone(),
            number: self.key_number,
        }
    }
}

struct CoordinatorState {
    heap: BinaryHeap<QueuedSync>,
    queued: HashSet<PullRequestSnapshotKey>,
    running: HashMap<PullRequestSnapshotKey, AbortHandle>,
    visible: Option<PullRequestSnapshotKey>,
    sequence: u64,
    provider: ProviderState,
    saas: SaasState,
}

pub struct PullRequestSyncCoordinator {
    store: Arc<store::SqlStore>,
    source: Arc<dyn DeltaSource>,
    budget: Arc<dyn SyncBudget>,
    enforcer: Arc<dyn SnapshotBudgetEnforcer>,
    scheduler: Arc<GitScheduler>,
    scope: PathBuf,
    concurrency: usize,
    events: broadcast::Sender<SyncEvent>,
    state: Mutex<CoordinatorState>,
}

impl PullRequestSyncCoordinator {
    pub fn new(
        store: Arc<store::SqlStore>,
        source: Arc<dyn DeltaSource>,
        budget: Arc<dyn SyncBudget>,
        enforcer: Arc<dyn SnapshotBudgetEnforcer>,
        scheduler: Arc<GitScheduler>,
        scope: PathBuf,
        concurrency: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            source,
            budget,
            enforcer,
            scheduler,
            scope,
            concurrency,
            events: broadcast::channel(EVENT_CAPACITY).0,
            state: Mutex::new(CoordinatorState {
                heap: BinaryHeap::new(),
                queued: HashSet::new(),
                running: HashMap::new(),
                visible: None,
                sequence: 0,
                provider: ProviderState::Ok,
                saas: SaasState::Ok,
            }),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SyncEvent> {
        self.events.subscribe()
    }

    pub fn relay_store_changes(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let coordinator = Arc::clone(self);
        let mut changes: watch::Receiver<u64> = coordinator.store.profile_changes();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                coordinator.emit(SyncEvent::StoreChanged);
            }
        })
    }

    pub async fn on_list_page(
        self: &Arc<Self>,
        provider_repository_id: &str,
        observations: &[PullRequestListObservation],
    ) -> Result<usize, Error> {
        let mut queued = 0;
        for observation in observations {
            let key = PullRequestSnapshotKey {
                provider_repository_id: provider_repository_id.to_owned(),
                number: observation.number,
            };
            let Some(manifest) = self.store.read_pull_request_snapshot(key.clone()).await? else {
                continue;
            };
            if is_stale(&manifest.head_oid, &manifest.resources, observation)
                && self.enqueue(key)?
            {
                queued += 1;
            }
        }
        self.pump()?;
        Ok(queued)
    }

    pub fn select(self: &Arc<Self>, key: Option<PullRequestSnapshotKey>) -> Result<(), Error> {
        let previous = {
            let mut state = self.locked()?;
            std::mem::replace(&mut state.visible, key.clone())
        };
        if let Some(previous) = previous.filter(|previous| Some(previous) != key.as_ref()) {
            self.cancel(&previous)?;
        }
        if let Some(key) = key {
            self.enqueue(key)?;
        }
        self.pump()
    }

    pub fn cancel(&self, key: &PullRequestSnapshotKey) -> Result<(), Error> {
        let mut state = self.locked()?;
        state.queued.remove(key);
        if let Some(handle) = state.running.remove(key) {
            handle.abort();
        }
        Ok(())
    }

    pub fn report_saas(&self, next: SaasState) -> Result<(), Error> {
        let changed = {
            let mut state = self.locked()?;
            std::mem::replace(&mut state.saas, next) != next
        };
        if changed {
            self.emit(SyncEvent::SaasState(next));
        }
        Ok(())
    }

    fn set_provider(&self, next: ProviderState) -> Result<(), Error> {
        let changed = {
            let mut state = self.locked()?;
            std::mem::replace(&mut state.provider, next) != next
        };
        if changed {
            self.emit(SyncEvent::ProviderState(next));
        }
        Ok(())
    }

    fn enqueue(&self, key: PullRequestSnapshotKey) -> Result<bool, Error> {
        let mut state = self.locked()?;
        if state.running.contains_key(&key) || !state.queued.insert(key.clone()) {
            return Ok(false);
        }
        let priority = if state.visible.as_ref() == Some(&key) {
            SyncPriority::Visible
        } else {
            SyncPriority::Background
        };
        state.sequence += 1;
        let sequence = std::cmp::Reverse(state.sequence);
        state.heap.push(QueuedSync {
            priority,
            sequence,
            key_number: key.number,
            repository: key.provider_repository_id.clone(),
        });
        drop(state);
        self.emit(SyncEvent::DeltaQueued(key));
        Ok(true)
    }

    fn pump(self: &Arc<Self>) -> Result<(), Error> {
        if let Some(wait) = self.budget.retry_after()? {
            self.set_provider(ProviderState::RateLimited)?;
            let coordinator = Arc::clone(self);
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                if let Err(error) = coordinator.pump() {
                    coordinator.emit_fault(error);
                }
            });
            return Ok(());
        }
        let mut state = self.locked()?;
        while state.running.len() < self.concurrency {
            let Some(next) = state.heap.pop() else { break };
            let key = next.key();
            if !state.queued.remove(&key) {
                continue;
            }
            let coordinator = Arc::clone(self);
            let task_key = key.clone();
            let handle = tokio::spawn(async move { coordinator.run(task_key).await });
            state.running.insert(key, handle.abort_handle());
        }
        Ok(())
    }

    async fn run(self: Arc<Self>, key: PullRequestSnapshotKey) {
        let outcome = self.sync(&key).await;
        let settled = self.locked().map(|mut state| state.running.remove(&key));
        let event = match (outcome, settled) {
            (Ok(()), Ok(_)) => {
                if let Err(error) = self.set_provider(ProviderState::Ok) {
                    self.emit_fault(error);
                }
                SyncEvent::Synced(key)
            }
            (Err(error), _) | (Ok(()), Err(error)) => {
                let provider = match &error {
                    Error::RateLimited { .. } => Some(ProviderState::RateLimited),
                    Error::Transport { .. } => Some(ProviderState::Offline),
                    _ => None,
                };
                if let Some(provider) = provider {
                    if let Err(error) = self.set_provider(provider) {
                        self.emit_fault(error);
                    }
                }
                SyncEvent::Failed { key, reason: error.to_string() }
            }
        };
        self.emit(event);
        if let Err(error) = self.pump() {
            self.emit_fault(error);
        }
    }

    async fn sync(&self, key: &PullRequestSnapshotKey) -> Result<(), Error> {
        let lease_name = format!("{LEASE_PREFIX}-{}-{}", key.provider_repository_id, key.number);
        let lock = self.store.provider_refresh_lock();
        let _lease = run_blocking(LEASE_OPERATION, move || lock.acquire(&lease_name)).await?;
        run_pull_request_snapshot_sync(
            &self.scheduler,
            &self.scope,
            Arc::clone(&self.store),
            Arc::clone(&self.source),
            key.clone(),
            jiff::Timestamp::now().as_second(),
            None,
        )
        .await?;
        let open = self.open_reviews(key)?;
        if let Err(error) = self.enforcer.enforce(open).await {
            self.emit_fault(error);
        }
        Ok(())
    }

    fn open_reviews(
        &self,
        syncing: &PullRequestSnapshotKey,
    ) -> Result<HashSet<PullRequestSnapshotKey>, Error> {
        let state = self.locked()?;
        let mut open: HashSet<PullRequestSnapshotKey> = state.running.keys().cloned().collect();
        open.extend(state.visible.clone());
        open.insert(syncing.clone());
        Ok(open)
    }

    fn emit_fault(&self, error: Error) {
        self.emit(SyncEvent::Fault { reason: error.to_string() });
    }

    fn emit(&self, event: SyncEvent) {
        drop(self.events.send(event));
    }

    fn locked(&self) -> Result<MutexGuard<'_, CoordinatorState>, Error> {
        self.state.lock().map_err(|_| Error::Validation { reason: COORDINATOR_POISONED.to_owned() })
    }
}

fn is_stale(
    cached_head: &str,
    resources: &[SnapshotResourceState],
    observation: &PullRequestListObservation,
) -> bool {
    let last_fetched = resources.iter().filter_map(|state| state.fetched_at).max();
    cached_head != observation.head_oid
        || last_fetched.is_none_or(|fetched| observation.updated_at > fetched)
}

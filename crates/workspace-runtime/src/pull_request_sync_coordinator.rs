use std::collections::{BinaryHeap, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::join_all;
use shared_errors::Error;
use shared_types::pull_request_ipc::NormalizedPullRequest;
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, SnapshotResourceState};
use tokio::runtime::Handle;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::blocking::run_blocking;
use crate::pull_request_snapshot::{
    DeltaSource, SnapshotFuture, SnapshotPriority, files_complete,
    sync_pull_request_snapshot_reporting,
};

const EVENT_CAPACITY: usize = 256;
const EXTERNAL_SNAPSHOT_POLL_INTERVAL: Duration = Duration::from_secs(1);
const LEASE_OPERATION: &str = "pull_request_sync_lease";
const LEASE_PREFIX: &str = "pr-sync";
const FILES_RETRY_INITIAL: Duration = Duration::from_secs(30);
const FILES_RETRY_MAX: Duration = Duration::from_secs(15 * 60);
const FILES_RETRY_GROWTH: u32 = 2;
const LIST_NUMBER_INVALID: &str = "provider returned a negative pull request number";
const COORDINATOR_POISONED: &str = "pull request sync coordinator state is poisoned";

pub trait DeltaSourceFactory: Send + Sync {
    fn source_for(&self, key: PullRequestSnapshotKey) -> SnapshotFuture<'_, Arc<dyn DeltaSource>>;
}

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
    SignedOut,
    Refused,
}

#[derive(Debug, Clone)]
pub enum SyncEvent {
    DeltaQueued(PullRequestSnapshotKey),
    Synced(PullRequestSnapshotKey),
    Failed { key: PullRequestSnapshotKey, error: Arc<Error> },
    ListItemFailed { key: PullRequestSnapshotKey, error: Arc<Error> },
    Fault { reason: String },
    ProviderState(ProviderState),
    SaasState(SaasState),
    SnapshotChanged(PullRequestSnapshotKey),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestListObservation {
    pub number: u64,
    pub updated_at: Option<i64>,
    pub head_oid: String,
}

impl PullRequestListObservation {
    fn from_listed(item: &NormalizedPullRequest) -> Result<Self, Error> {
        Ok(Self {
            number: u64::try_from(item.number)
                .map_err(|_| Error::Validation { reason: LIST_NUMBER_INVALID.to_owned() })?,
            updated_at: item.provider_updated_at,
            head_oid: item.head_oid.clone(),
        })
    }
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

struct RunningSync {
    generation: u64,
    handle: AbortHandle,
    rerun: bool,
}

struct FilesRetry {
    head: String,
    at: Instant,
    delay: Duration,
}

struct CoordinatorState {
    files_retry: HashMap<PullRequestSnapshotKey, FilesRetry>,
    heap: BinaryHeap<QueuedSync>,
    queued: HashSet<PullRequestSnapshotKey>,
    running: HashMap<PullRequestSnapshotKey, RunningSync>,
    next_generation: u64,
    budget_sleeping: bool,
    visible: Option<PullRequestSnapshotKey>,
    hint: SnapshotPriority,
    external_watches: HashMap<PullRequestSnapshotKey, AbortHandle>,
    sequence: u64,
    provider: ProviderState,
    saas: SaasState,
    list_refresh: Option<jiff::Timestamp>,
}

pub struct PullRequestSyncCoordinator {
    store: Arc<store::SqlStore>,
    sources: Arc<dyn DeltaSourceFactory>,
    budget: Arc<dyn SyncBudget>,
    enforcer: Arc<dyn SnapshotBudgetEnforcer>,
    runtime: Handle,
    concurrency: NonZeroUsize,
    events: broadcast::Sender<SyncEvent>,
    state: Mutex<CoordinatorState>,
}

impl PullRequestSyncCoordinator {
    pub fn new(
        store: Arc<store::SqlStore>,
        sources: Arc<dyn DeltaSourceFactory>,
        budget: Arc<dyn SyncBudget>,
        enforcer: Arc<dyn SnapshotBudgetEnforcer>,
        runtime: Handle,
        concurrency: NonZeroUsize,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            sources,
            budget,
            enforcer,
            runtime,
            concurrency,
            events: broadcast::channel(EVENT_CAPACITY).0,
            state: Mutex::new(CoordinatorState {
                files_retry: HashMap::new(),
                heap: BinaryHeap::new(),
                queued: HashSet::new(),
                running: HashMap::new(),
                next_generation: 0,
                budget_sleeping: false,
                visible: None,
                hint: SnapshotPriority::default(),
                external_watches: HashMap::new(),
                sequence: 0,
                provider: ProviderState::Ok,
                saas: SaasState::Ok,
                list_refresh: None,
            }),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SyncEvent> {
        self.events.subscribe()
    }

    pub async fn on_listed_page(
        self: &Arc<Self>,
        items: &[NormalizedPullRequest],
    ) -> Result<usize, Error> {
        let Some(first) = items.first() else {
            return Ok(0);
        };
        let observations = items
            .iter()
            .map(PullRequestListObservation::from_listed)
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(self.on_list_page(&first.provider_repository_id, &observations).await)
    }

    pub async fn on_list_page(
        self: &Arc<Self>,
        provider_repository_id: &str,
        observations: &[PullRequestListObservation],
    ) -> usize {
        let keys: Vec<PullRequestSnapshotKey> = observations
            .iter()
            .map(|observation| PullRequestSnapshotKey {
                provider_repository_id: provider_repository_id.to_owned(),
                number: observation.number,
            })
            .collect();
        let manifests =
            join_all(keys.iter().map(|key| self.store.read_pull_request_snapshot(key.clone())))
                .await;
        let mut queued = 0;
        for ((observation, key), manifest) in observations.iter().zip(keys).zip(manifests) {
            let enqueued = match manifest {
                Ok(Some(manifest))
                    if is_stale(&manifest.head_oid, &manifest.resources, observation) =>
                {
                    self.enqueue(key.clone())
                }
                Ok(Some(manifest)) if !files_complete(Some(&manifest), &manifest.head_oid) => {
                    self.retry_files(key.clone(), manifest.head_oid)
                }
                Ok(_) => Ok(false),
                Err(error) => Err(error),
            };
            match enqueued {
                Ok(true) => queued += 1,
                Ok(false) => {}
                Err(error) => self.emit(SyncEvent::ListItemFailed { key, error: Arc::new(error) }),
            }
        }
        if let Err(error) = self.pump() {
            self.emit_fault(error);
        }
        queued
    }

    pub fn current_states(&self) -> Result<[SyncEvent; 2], Error> {
        let state = self.locked()?;
        Ok([SyncEvent::ProviderState(state.provider), SyncEvent::SaasState(state.saas)])
    }

    pub fn prioritize(
        self: &Arc<Self>,
        key: PullRequestSnapshotKey,
        hint: SnapshotPriority,
    ) -> Result<(), Error> {
        let watching = {
            let mut state = self.locked()?;
            state.visible = Some(key.clone());
            state.hint = hint;
            let watching = state.external_watches.get(&key).is_none_or(AbortHandle::is_finished);
            if watching {
                let coordinator = Arc::clone(self);
                let watch_key = key.clone();
                let handle = self
                    .runtime
                    .spawn(async move { coordinator.watch_external_writes(watch_key).await });
                state.external_watches.insert(key.clone(), handle.abort_handle());
            }
            watching
        };
        let queued = self.enqueue(key.clone()).and_then(|_| self.pump());
        if watching && queued.is_err() {
            self.cancel(&key)?;
        }
        queued
    }

    async fn watch_external_writes(self: Arc<Self>, key: PullRequestSnapshotKey) {
        if let Err(error) = self.poll_external_writes(&key).await {
            self.emit_fault(error);
        }
    }

    async fn poll_external_writes(&self, key: &PullRequestSnapshotKey) -> Result<(), Error> {
        let mut seen = None;
        loop {
            let manifest = self.store.read_pull_request_snapshot(key.clone()).await?;
            let syncing = self.locked()?.running.contains_key(key);
            if !syncing && seen.as_ref().is_some_and(|seen| seen != &manifest) {
                self.emit(SyncEvent::SnapshotChanged(key.clone()));
            }
            seen = Some(manifest);
            tokio::time::sleep(EXTERNAL_SNAPSHOT_POLL_INTERVAL).await;
        }
    }

    pub fn update_hint(
        &self,
        key: &PullRequestSnapshotKey,
        hint: SnapshotPriority,
    ) -> Result<(), Error> {
        let mut state = self.locked()?;
        if state.visible.as_ref() == Some(key) {
            state.hint = hint;
        }
        Ok(())
    }

    pub fn cancel(&self, key: &PullRequestSnapshotKey) -> Result<(), Error> {
        let mut state = self.locked()?;
        state.queued.remove(key);
        if state.visible.as_ref() == Some(key) {
            state.visible = None;
            state.hint = SnapshotPriority::default();
        }
        if let Some(watch) = state.external_watches.remove(key) {
            watch.abort();
        }
        if let Some(running) = state.running.remove(key) {
            running.handle.abort();
        }
        Ok(())
    }

    pub fn list_refresh_due(&self, fetched_at: i64) -> Result<bool, Error> {
        let completed = jiff::Timestamp::from_second(fetched_at)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        Ok(self.locked()?.list_refresh.is_some_and(|refresh| completed < refresh))
    }

    pub fn refresh_open_reviews(
        self: &Arc<Self>,
        repositories: Option<&[store::RecordId]>,
    ) -> Result<usize, Error> {
        let mut state = self.locked()?;
        if repositories.is_none() {
            state.list_refresh = Some(jiff::Timestamp::now());
        }
        let keys: Vec<_> = state
            .external_watches
            .keys()
            .filter(|key| {
                repositories.is_none_or(|ids| {
                    ids.iter().any(|id| id.as_str() == key.provider_repository_id)
                })
            })
            .cloned()
            .collect();
        let mut queued = 0;
        for key in keys {
            if let Some(running) = state.running.get_mut(&key) {
                running.rerun = true;
            } else {
                queued += usize::from(self.enqueue_locked(&mut state, key));
            }
        }
        drop(state);
        self.pump()?;
        Ok(queued)
    }

    pub fn report_saas(&self, next: SaasState) -> Result<(), Error> {
        let mut state = self.locked()?;
        if std::mem::replace(&mut state.saas, next) != next {
            self.emit(SyncEvent::SaasState(next));
        }
        Ok(())
    }

    fn set_provider(&self, next: ProviderState) -> Result<(), Error> {
        let mut state = self.locked()?;
        if std::mem::replace(&mut state.provider, next) != next {
            self.emit(SyncEvent::ProviderState(next));
        }
        Ok(())
    }

    fn enqueue(&self, key: PullRequestSnapshotKey) -> Result<bool, Error> {
        let mut state = self.locked()?;
        Ok(self.enqueue_locked(&mut state, key))
    }

    fn retry_files(&self, key: PullRequestSnapshotKey, head: String) -> Result<bool, Error> {
        let mut state = self.locked()?;
        let now = Instant::now();
        let delay = match state.files_retry.get(&key).filter(|retry| retry.head == head) {
            Some(retry) if now < retry.at => return Ok(false),
            Some(retry) => retry.delay.saturating_mul(FILES_RETRY_GROWTH).min(FILES_RETRY_MAX),
            None => FILES_RETRY_INITIAL,
        };
        let queued = self.enqueue_locked(&mut state, key.clone());
        if queued {
            state.files_retry.insert(key, FilesRetry { head, at: now + delay, delay });
        }
        Ok(queued)
    }

    fn enqueue_locked(&self, state: &mut CoordinatorState, key: PullRequestSnapshotKey) -> bool {
        let priority = if state.visible.as_ref() == Some(&key) {
            SyncPriority::Visible
        } else {
            SyncPriority::Background
        };
        if state.running.contains_key(&key) {
            return false;
        }
        let newly_queued = state.queued.insert(key.clone());
        if !newly_queued && priority == SyncPriority::Background {
            return false;
        }
        state.sequence += 1;
        let sequence = std::cmp::Reverse(state.sequence);
        state.heap.push(QueuedSync {
            priority,
            sequence,
            key_number: key.number,
            repository: key.provider_repository_id.clone(),
        });
        if newly_queued {
            self.emit(SyncEvent::DeltaQueued(key));
        }
        newly_queued
    }

    fn pump(self: &Arc<Self>) -> Result<(), Error> {
        if let Some(wait) = self.budget.retry_after()? {
            self.set_provider(ProviderState::RateLimited)?;
            return self.sleep_through(wait);
        }
        let mut state = self.locked()?;
        while state.running.len() < self.concurrency.get() {
            let Some(next) = state.heap.pop() else { break };
            let key = next.key();
            if !state.queued.remove(&key) {
                continue;
            }
            state.next_generation += 1;
            let generation = state.next_generation;
            let coordinator = Arc::clone(self);
            let task_key = key.clone();
            let handle =
                self.runtime.spawn(async move { coordinator.run(task_key, generation).await });
            state.running.insert(
                key,
                RunningSync { generation, handle: handle.abort_handle(), rerun: false },
            );
        }
        Ok(())
    }

    fn sleep_through(self: &Arc<Self>, wait: Duration) -> Result<(), Error> {
        let mut state = self.locked()?;
        if std::mem::replace(&mut state.budget_sleeping, true) {
            return Ok(());
        }
        let coordinator = Arc::clone(self);
        self.runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            let woken = coordinator.locked().map(|mut state| state.budget_sleeping = false);
            if let Err(error) = woken.and_then(|()| coordinator.pump()) {
                coordinator.emit_fault(error);
            }
        });
        Ok(())
    }

    async fn run(self: Arc<Self>, key: PullRequestSnapshotKey, generation: u64) {
        let outcome = self.sync(&key).await;
        let current = self.locked().map(|mut state| {
            let owned = state.running.get(&key).is_some_and(|run| run.generation == generation);
            if owned && outcome.is_ok() {
                state.files_retry.remove(&key);
            }
            if owned
                && let Some(running) = state.running.remove(&key)
                && running.rerun
            {
                self.enqueue_locked(&mut state, key.clone());
            }
            owned
        });
        match (outcome, current) {
            (_, Ok(false)) => {}
            (Ok(()), Ok(true)) => {
                if let Err(error) = self.set_provider(ProviderState::Ok) {
                    self.emit_fault(error);
                }
                self.emit(SyncEvent::Synced(key));
            }
            (Err(error), Ok(true)) | (Ok(()), Err(error)) | (Err(_), Err(error)) => {
                let provider = match &error {
                    Error::RateLimited { .. } => Some(ProviderState::RateLimited),
                    Error::Transport { .. } => Some(ProviderState::Offline),
                    _ => None,
                };
                if let Some(provider) = provider
                    && let Err(error) = self.set_provider(provider)
                {
                    self.emit_fault(error);
                }
                self.emit(SyncEvent::Failed { key, error: Arc::new(error) });
            }
        }
        if let Err(error) = self.pump() {
            self.emit_fault(error);
        }
    }

    async fn sync(&self, key: &PullRequestSnapshotKey) -> Result<(), Error> {
        let lease_name = format!("{LEASE_PREFIX}-{}-{}", key.provider_repository_id, key.number);
        let lock = self.store.provider_refresh_lock();
        let _lease = run_blocking(LEASE_OPERATION, move || lock.acquire(&lease_name)).await?;
        let source = self.sources.source_for(key.clone()).await?;
        sync_pull_request_snapshot_reporting(
            &self.store,
            source.as_ref(),
            key,
            jiff::Timestamp::now().as_second(),
            |_| Ok(()),
            || self.hint_for(key),
            None,
        )
        .await?;
        let open = self.open_reviews(key)?;
        if let Err(error) = self.enforcer.enforce(open).await {
            self.emit_fault(error);
        }
        Ok(())
    }

    fn hint_for(&self, key: &PullRequestSnapshotKey) -> Result<SnapshotPriority, Error> {
        let state = self.locked()?;
        Ok(if state.visible.as_ref() == Some(key) {
            state.hint.clone()
        } else {
            SnapshotPriority::default()
        })
    }

    fn open_reviews(
        &self,
        syncing: &PullRequestSnapshotKey,
    ) -> Result<HashSet<PullRequestSnapshotKey>, Error> {
        let state = self.locked()?;
        let mut open: HashSet<PullRequestSnapshotKey> = state.running.keys().cloned().collect();
        open.extend(state.queued.iter().cloned());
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
    let server_cursor = resources.iter().filter_map(|state| state.server_cursor_at).max();
    cached_head != observation.head_oid
        || observation
            .updated_at
            .is_none_or(|updated_at| server_cursor.is_none_or(|cursor| updated_at > cursor))
}

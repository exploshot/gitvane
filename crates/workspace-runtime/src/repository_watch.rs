use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use shared_errors::Error;
use specta::Type;

pub const MAX_SUBSCRIPTIONS: usize = 16;
const MAX_WATCH_PATHS: usize = 4096;
const MAX_ERROR_CHARACTERS: usize = 256;
const TOPOLOGY_RESYNC: &str = "Native watch topology changed; resynchronization required";
// NGG-242/NGG-268: max span a burst may extend the flush by.
const LOCAL_MAX_COALESCE_WINDOW: Duration = Duration::from_millis(200);
const REMOTE_MAX_COALESCE_WINDOW: Duration = Duration::from_millis(50);
// NGG-242/NGG-268: quiet gap that ends a burst early instead of always
// paying the full coalesce window for a single isolated event.
const LOCAL_SETTLE_INTERVAL: Duration = Duration::from_millis(40);
const REMOTE_SETTLE_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy)]
pub enum WatchProfile {
    Local,
    Remote,
}

impl WatchProfile {
    fn policy(self) -> CoalescePolicy {
        match self {
            Self::Local => CoalescePolicy::LOCAL,
            Self::Remote => CoalescePolicy::REMOTE,
        }
    }
}

// NGG-242: bundles the settle/max-window pair so run_events stays under
// clippy::too_many_arguments instead of taking them as two Durations.
#[derive(Clone, Copy)]
struct CoalescePolicy {
    settle: Duration,
    max_window: Duration,
}

impl CoalescePolicy {
    const LOCAL: Self =
        Self { settle: LOCAL_SETTLE_INTERVAL, max_window: LOCAL_MAX_COALESCE_WINDOW };
    const REMOTE: Self =
        Self { settle: REMOTE_SETTLE_INTERVAL, max_window: REMOTE_MAX_COALESCE_WINDOW };
}

/// `settle` after the last event, capped at `max_window` since the first.
/// `None` means flush now. see NGG-242
pub fn next_wait_or_flush(
    elapsed_since_first: Duration,
    settle: Duration,
    max_window: Duration,
) -> Option<Duration> {
    if elapsed_since_first >= max_window {
        return None;
    }
    Some(settle.min(max_window - elapsed_since_first))
}
pub const REPOSITORY_INVALIDATED_EVENT: &str = "repository-invalidated";
const MAX_OWNER_ID_LENGTH: usize = 128;
const OWNER_ID_EXTRA_CHARACTERS: [u8; 2] = *b"-_";

#[derive(Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryWatchSubscription {
    pub subscription: u32,
    pub repo_path: String,
    pub generation: u32,
    pub watched_directories: u32,
}

#[derive(Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryWatchEvent {
    pub subscription: u32,
    pub repo_path: String,
    pub generation: u32,
    pub sequence: u32,
    pub error: Option<String>,
}

type EmitInvalidation = Arc<dyn Fn(RepositoryWatchEvent) -> Result<(), Error> + Send + Sync>;

struct Subscription {
    _watcher: RecommendedWatcher,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<(), Error>>>,
    directories: usize,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("repository watcher stopped with an error: {error}"),
                Err(_) => eprintln!("repository watcher worker did not complete"),
            }
        }
    }
}

pub struct RepositoryWatchRequest {
    owner: String,
    ticket: u64,
}

struct Owner {
    window: String,
    ticket: u64,
    subscription: Option<u32>,
}

struct WatchState {
    subscriptions: HashMap<u32, Subscription>,
    next: u32,
    next_ticket: u64,
    owners: HashMap<String, Owner>,
    closed: bool,
}

pub struct RepositoryWatchService {
    state: Mutex<WatchState>,
    emit: EmitInvalidation,
    profile: WatchProfile,
}

impl RepositoryWatchService {
    pub fn new(
        emit: impl Fn(RepositoryWatchEvent) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Self {
        Self::with_profile(WatchProfile::Local, emit)
    }

    pub fn with_profile(
        profile: WatchProfile,
        emit: impl Fn(RepositoryWatchEvent) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Mutex::new(WatchState {
                subscriptions: HashMap::new(),
                next: 0,
                next_ticket: 0,
                owners: HashMap::new(),
                closed: false,
            }),
            emit: Arc::new(emit),
            profile,
        }
    }

    pub fn reset_owner(&self, window: &str, owner: &str) -> Result<(), Error> {
        validate_owner_id(window)?;
        validate_owner_id(owner)?;
        let removed = {
            let mut state = lock(&self.state)?;
            if state.closed {
                return Err(invalid("repository watcher is shut down"));
            }
            if !state.owners.contains_key(owner) && state.owners.len() >= MAX_SUBSCRIPTIONS {
                evict_idle_owner(&mut state)?;
            }
            let ticket = next_ticket(&mut state)?;
            let previous = state.owners.insert(
                owner.to_string(),
                Owner { window: window.to_string(), ticket, subscription: None },
            );
            previous
                .and_then(|value| value.subscription)
                .and_then(|id| state.subscriptions.remove(&id))
        };
        drop(removed);
        Ok(())
    }

    pub fn begin_subscription(&self, owner: &str) -> Result<Option<RepositoryWatchRequest>, Error> {
        validate_owner_id(owner)?;
        let mut state = lock(&self.state)?;
        if state.closed {
            return Err(invalid("repository watcher is shut down"));
        }
        if !state.owners.contains_key(owner) {
            return Ok(None);
        }
        let ticket = next_ticket(&mut state)?;
        match state.owners.get_mut(owner) {
            Some(current) => {
                current.ticket = ticket;
                Ok(Some(RepositoryWatchRequest { owner: owner.to_string(), ticket }))
            }
            None => Ok(None),
        }
    }

    pub fn release_window(&self, window: &str) -> Result<usize, Error> {
        validate_owner_id(window)?;
        let (released, subscriptions) = {
            let mut state = lock(&self.state)?;
            let owners: Vec<String> = state
                .owners
                .iter()
                .filter(|(_, owner)| owner.window == window)
                .map(|(key, _)| key.clone())
                .collect();
            let mut subscriptions = Vec::new();
            for owner in &owners {
                let identifier = state.owners.remove(owner).and_then(|value| value.subscription);
                if let Some(identifier) = identifier {
                    subscriptions.extend(state.subscriptions.remove(&identifier));
                }
            }
            (owners.len(), subscriptions)
        };
        drop(subscriptions);
        Ok(released)
    }

    pub fn subscribe(
        &self,
        request: RepositoryWatchRequest,
        repo_path: &str,
        generation: u32,
    ) -> Result<RepositoryWatchSubscription, Error> {
        {
            let state = lock(&self.state)?;
            validate_request(&state, &request)?;
        }
        let paths = git_engine::repository_watch_paths(repo_path)?;
        let mut state = lock(&self.state)?;
        validate_request(&state, &request)?;
        let previous_id = state.owners.get(&request.owner).and_then(|owner| owner.subscription);
        let replaced_directories = previous_id
            .and_then(|id| state.subscriptions.get(&id))
            .map_or(0, |value| value.directories);
        if previous_id.is_none() && state.subscriptions.len() >= MAX_SUBSCRIPTIONS
            || state.subscriptions.values().map(|value| value.directories).sum::<usize>()
                - replaced_directories
                + paths.len()
                > MAX_WATCH_PATHS
        {
            return Err(invalid(
                "native watcher capacity reached; token polling remains available",
            ));
        }
        state.next = state
            .next
            .checked_add(1)
            .ok_or_else(|| invalid("repository watcher identity exhausted"))?;
        let subscription = state.next;
        let response = RepositoryWatchSubscription {
            subscription,
            repo_path: repo_path.to_string(),
            generation,
            watched_directories: paths.len() as u32,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(1);
        let last_error = Arc::new(Mutex::new(None::<String>));
        let callback_error = Arc::clone(&last_error);
        let callback_stop = Arc::clone(&stop);
        let topology_changed = Arc::new(AtomicBool::new(false));
        let callback_topology = Arc::clone(&topology_changed);
        let remote = matches!(self.profile, WatchProfile::Remote);
        let watched_paths: HashSet<PathBuf> = paths.iter().cloned().collect();
        let common = git_engine::repository_identity(repo_path)?;
        let mut content_roots = vec![common.join("objects"), common.join("logs")];
        let worktree_metadata = common.join("worktrees");
        for path in &paths {
            if path.parent() == Some(worktree_metadata.as_path()) {
                content_roots.push(path.join("logs"));
            }
        }
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                if callback_stop.load(Ordering::Acquire)
                    || callback_topology.load(Ordering::Acquire)
                {
                    return;
                }
                match result {
                    Ok(event)
                        if remote
                            && topology_invalidated(&event, &watched_paths, &content_roots) =>
                    {
                        callback_topology.store(true, Ordering::Release);
                    }
                    Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                    Ok(_) => {}
                    Err(error) => match callback_error.lock() {
                        Ok(mut latest) => {
                            *latest = Some(
                                error.to_string().chars().take(MAX_ERROR_CHARACTERS).collect(),
                            );
                        }
                        Err(_) => {
                            eprintln!("repository watcher error state lock poisoned");
                            callback_stop.store(true, Ordering::Release);
                            return;
                        }
                    },
                }
                match sender.try_send(()) {
                    Ok(()) | Err(mpsc::TrySendError::Full(())) => {}
                    Err(mpsc::TrySendError::Disconnected(())) => {
                        if !callback_stop.load(Ordering::Acquire) {
                            eprintln!("repository watcher event worker disconnected");
                        }
                    }
                }
            })
            .map_err(watch_error)?;
        for path in &paths {
            watcher.watch(path, RecursiveMode::NonRecursive).map_err(watch_error)?;
        }
        let worker_stop = Arc::clone(&stop);
        let emit = Arc::clone(&self.emit);
        let event_template = RepositoryWatchEvent {
            subscription,
            repo_path: repo_path.to_string(),
            generation,
            sequence: 0,
            error: None,
        };
        let policy = self.profile.policy();
        let worker = std::thread::Builder::new()
            .name(format!("gitvane-watch-{subscription}"))
            .spawn(move || {
                run_events(
                    receiver,
                    worker_stop,
                    topology_changed,
                    last_error,
                    emit,
                    event_template,
                    policy,
                )
            })
            .map_err(|error| {
                invalid(&format!("cannot start repository watcher worker: {error}"))
            })?;
        state.subscriptions.insert(
            subscription,
            Subscription {
                _watcher: watcher,
                stop,
                worker: Some(worker),
                directories: paths.len(),
            },
        );
        let owner = state
            .owners
            .get_mut(&request.owner)
            .ok_or_else(|| invalid("repository watcher window is closed"))?;
        owner.subscription = Some(subscription);
        let replaced = previous_id.and_then(|id| state.subscriptions.remove(&id));
        drop(state);
        drop(replaced);
        Ok(response)
    }

    pub fn unsubscribe(&self, owner: &str, subscription: u32) -> Result<(), Error> {
        validate_owner_id(owner)?;
        let removed = {
            let mut state = lock(&self.state)?;
            let matching = state
                .owners
                .get(owner)
                .is_some_and(|value| value.subscription == Some(subscription));
            if !matching {
                return Ok(());
            }
            state.owners.remove(owner);
            state.subscriptions.remove(&subscription)
        };
        drop(removed);
        Ok(())
    }

    pub fn shutdown(&self) -> Result<(), Error> {
        let subscriptions = {
            let mut state = lock(&self.state)?;
            state.closed = true;
            state.owners.clear();
            std::mem::take(&mut state.subscriptions)
        };
        drop(subscriptions);
        Ok(())
    }

    pub fn active_subscription_count(&self) -> Result<usize, Error> {
        let state = lock(&self.state)?;
        Ok(state.subscriptions.len())
    }

    pub fn owner_count(&self) -> Result<usize, Error> {
        let state = lock(&self.state)?;
        Ok(state.owners.len())
    }
}

fn evict_idle_owner(state: &mut WatchState) -> Result<(), Error> {
    let candidate = state
        .owners
        .iter()
        .filter(|(_, owner)| owner.subscription.is_none())
        .min_by_key(|(_, owner)| owner.ticket)
        .map(|(key, _)| key.clone())
        .ok_or_else(|| invalid("repository watcher window capacity reached"))?;
    state.owners.remove(&candidate);
    Ok(())
}

fn next_ticket(state: &mut WatchState) -> Result<u64, Error> {
    state.next_ticket = state
        .next_ticket
        .checked_add(1)
        .ok_or_else(|| invalid("repository watcher request identity exhausted"))?;
    Ok(state.next_ticket)
}

fn validate_owner_id(owner: &str) -> Result<(), Error> {
    if owner.is_empty() || owner.len() > MAX_OWNER_ID_LENGTH {
        return Err(invalid("repository watcher owner id has an invalid length"));
    }
    let allowed =
        |byte: u8| byte.is_ascii_alphanumeric() || OWNER_ID_EXTRA_CHARACTERS.contains(&byte);
    if !owner.bytes().all(allowed) {
        return Err(invalid("repository watcher owner id contains a disallowed character"));
    }
    Ok(())
}

fn validate_request(state: &WatchState, request: &RepositoryWatchRequest) -> Result<(), Error> {
    if state.closed
        || !state.owners.get(&request.owner).is_some_and(|owner| owner.ticket == request.ticket)
    {
        return Err(invalid(
            "repository watcher request belongs to a closed or superseded window context",
        ));
    }
    Ok(())
}

fn topology_invalidated(
    event: &notify::Event,
    watched: &HashSet<PathBuf>,
    content_roots: &[PathBuf],
) -> bool {
    if event.need_rescan() {
        return true;
    }
    let relevant: Vec<_> = event
        .paths
        .iter()
        .filter(|path| !content_roots.iter().any(|root| path.starts_with(root)))
        .collect();
    if !event.paths.is_empty() && relevant.is_empty() {
        return false;
    }
    if matches!(
        event.kind,
        EventKind::Any
            | EventKind::Create(CreateKind::Folder)
            | EventKind::Remove(RemoveKind::Folder)
    ) {
        return true;
    }
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    ) {
        return false;
    }
    relevant.into_iter().any(|path| {
        watched.contains(path)
            || match std::fs::symlink_metadata(path) {
                Ok(metadata) => metadata.is_dir(),
                Err(_) => !matches!(
                    event.kind,
                    EventKind::Create(CreateKind::File)
                        | EventKind::Remove(RemoveKind::File)
                        | EventKind::Modify(ModifyKind::Name(_))
                ),
            }
    })
}

fn run_events(
    receiver: mpsc::Receiver<()>,
    stop: Arc<AtomicBool>,
    topology_changed: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    emit: EmitInvalidation,
    mut event: RepositoryWatchEvent,
    policy: CoalescePolicy,
) -> Result<(), Error> {
    while !stop.load(Ordering::Acquire) {
        match receiver.recv_timeout(policy.max_window) {
            Ok(()) => {
                let started = std::time::Instant::now();
                while let Some(wait) =
                    next_wait_or_flush(started.elapsed(), policy.settle, policy.max_window)
                {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    match receiver.recv_timeout(wait) {
                        Ok(()) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    }
                }
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                event.sequence = event
                    .sequence
                    .checked_add(1)
                    .ok_or_else(|| invalid("repository watcher event sequence exhausted"))?;
                let terminal = topology_changed.load(Ordering::Acquire);
                event.error = if terminal {
                    Some(TOPOLOGY_RESYNC.to_string())
                } else {
                    lock(&last_error)?.take()
                };
                emit(event.clone())?;
                if terminal {
                    stop.store(true, Ordering::Release);
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, Error> {
    mutex.lock().map_err(|_| invalid("repository watcher state lock poisoned"))
}
fn invalid(detail: &str) -> Error {
    Error::Ipc { detail: detail.to_string() }
}
fn watch_error(error: notify::Error) -> Error {
    invalid(&format!(
        "native repository watcher unavailable: {error}; token polling remains available"
    ))
}

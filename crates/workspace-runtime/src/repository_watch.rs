use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use shared_errors::Error;
use specta::Type;

pub const MAX_SUBSCRIPTIONS: usize = shared_types::remote_catalog::MAX_WATCH_SUBSCRIPTIONS;
const MAX_WATCH_PATHS: usize = 4096;
const MAX_REF_CHANGES: usize = 4096;
const MAX_RECOVERY_PARENT_ENTRIES: usize = MAX_WATCH_PATHS;
const MAX_ERROR_CHARACTERS: usize = 256;
const TOPOLOGY_RESYNC: &str = "Native watch topology changed; resynchronization required";
const ERR_RECOVERY_ROOT_NO_PARENT: &str = "repository recovery-ref root has no parent directory";
const ERR_RECOVERY_PARENT_SCAN_BUDGET: &str =
    "repository recovery-ref parent exceeds the watch scan budget";
const ERR_ANCESTOR_SYMLINK: &str = "repository watch ancestor path must not be a symlink";
const ERR_ANCESTOR_NOT_DIR: &str = "repository watch ancestor path must be a directory";
const ERR_EVENT_PATH_METADATA: &str = "inspect repository watcher event path";
#[cfg(not(unix))]
const ERR_IDENTITY_UNSUPPORTED_PLATFORM: &str =
    "repository recovery-ref watch identity is unsupported on this platform";
const ERR_IO_FAILURE_PREFIX: &str = "repository watcher io failure";
const ERR_TERMINAL_EMIT_COMBINED_SUFFIX: &str = "; also failed to emit terminal watch event: ";
const ERR_REF_CHANGES_LOCK_POISONED: &str = "repository watcher ref-change lock poisoned";
// see NGG-242/NGG-268
const LOCAL_MAX_COALESCE_WINDOW: Duration = Duration::from_millis(200);
const REMOTE_MAX_COALESCE_WINDOW: Duration = Duration::from_millis(25);
// see NGG-242/NGG-268
const LOCAL_SETTLE_INTERVAL: Duration = Duration::from_millis(40);
const REMOTE_SETTLE_INTERVAL: Duration = Duration::from_millis(5);
const REPOSITORY_AVAILABILITY_CHECK_INTERVAL: Duration = Duration::from_secs(1);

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

// see NGG-242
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

// see NGG-242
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
const ERR_WINDOW_MISMATCH: &str = "repository watcher owner belongs to another window";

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
    pub unavailable_reason: Option<shared_types::RepositoryUnavailableReason>,
    #[serde(skip)]
    #[specta(skip)]
    pub ref_changes: Option<Vec<String>>,
}

type EmitInvalidation = Arc<dyn Fn(RepositoryWatchEvent) -> Result<(), Error> + Send + Sync>;
type WatchWorker = JoinHandle<Result<(), Error>>;
type RefChanges = Arc<Mutex<Option<BTreeSet<String>>>>;
type SpawnedWatchWorker = (Arc<AtomicBool>, WatchWorker, Option<RefChanges>);

struct Subscription {
    repo_path: String,
    stop: Arc<AtomicBool>,
    worker: Option<WatchWorker>,
    directories: usize,
    _ref_changes: Option<RefChanges>,
}

// see NGG-302
struct RecoveryCoverage {
    parent: PathBuf,
    root: PathBuf,
    baseline: HashSet<PathBuf>,
    parent_attached: bool,
    root_attached: bool,
    parent_scanned: bool,
    parent_identity: Option<DirectoryIdentity>,
    root_identity: Option<DirectoryIdentity>,
}

impl RecoveryCoverage {
    fn attempt_attach(&mut self, watcher: &mut RecommendedWatcher) -> Result<bool, Error> {
        if self.parent_attached {
            match dir_state(&self.parent)? {
                Some(identity) if Some(identity) == self.parent_identity => {}
                _ => return Ok(true),
            }
        }
        if self.root_attached {
            match dir_state(&self.root)? {
                Some(identity) if Some(identity) == self.root_identity => {}
                _ => return Ok(true),
            }
        }
        if !self.parent_attached {
            match dir_state(&self.parent)? {
                Some(identity) => {
                    watcher
                        .watch(&self.parent, RecursiveMode::NonRecursive)
                        .map_err(watch_error)?;
                    match dir_state(&self.parent)? {
                        Some(post) if post == identity => {}
                        _ => return Ok(true),
                    }
                    self.parent_attached = true;
                    self.parent_identity = Some(identity);
                }
                None => return Ok(false),
            }
        }
        if self.parent_attached && !self.parent_scanned {
            if self.parent_has_unknown_child()? {
                return Ok(true);
            }
            match dir_state(&self.parent)? {
                Some(post) if Some(post) == self.parent_identity => {}
                _ => return Ok(true),
            }
            self.parent_scanned = true;
        }
        if self.parent_attached
            && !self.root_attached
            && let Some(identity) = dir_state(&self.root)?
        {
            watcher.watch(&self.root, RecursiveMode::NonRecursive).map_err(watch_error)?;
            match dir_state(&self.root)? {
                Some(post) if post == identity => {}
                _ => return Ok(true),
            }
            self.root_attached = true;
            self.root_identity = Some(identity);
        }
        Ok(false)
    }

    fn parent_has_unknown_child(&self) -> Result<bool, Error> {
        let entries = std::fs::read_dir(&self.parent).map_err(io_error)?;
        let mut scanned = 0usize;
        for entry in entries {
            scanned += 1;
            if scanned > MAX_RECOVERY_PARENT_ENTRIES {
                return Err(invalid(ERR_RECOVERY_PARENT_SCAN_BUDGET));
            }
            let entry = entry.map_err(io_error)?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(io_error)?;
            if file_type.is_symlink() {
                return Ok(true);
            }
            if path == self.root || self.baseline.contains(&path) {
                continue;
            }
            if file_type.is_dir() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DirectoryIdentity {
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
fn dir_state(path: &std::path::Path) -> Result<Option<DirectoryIdentity>, Error> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(invalid(ERR_ANCESTOR_SYMLINK));
            }
            if !metadata.is_dir() {
                return Err(invalid(ERR_ANCESTOR_NOT_DIR));
            }
            Ok(Some(DirectoryIdentity { dev: metadata.dev(), ino: metadata.ino() }))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

#[cfg(not(unix))]
fn dir_state(_path: &std::path::Path) -> Result<Option<DirectoryIdentity>, Error> {
    Err(invalid(ERR_IDENTITY_UNSUPPORTED_PLATFORM))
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
        if let Err(error) = crate::reads::watch_stopped(&self.repo_path) {
            eprintln!("{error}");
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
    state: Arc<Mutex<WatchState>>,
    emit: EmitInvalidation,
    profile: WatchProfile,
}

struct WatchCoverage {
    content_roots: Vec<PathBuf>,
    expected_creation: Vec<PathBuf>,
    recovery_ancestor_paths: Vec<PathBuf>,
    recovery: Option<RecoveryCoverage>,
}

fn reserve_capacity(
    state: &mut WatchState,
    owner: &str,
    watched_count: usize,
    reserved_recovery_paths: usize,
) -> Result<(Option<u32>, u32), Error> {
    let previous_id = state.owners.get(owner).and_then(|owner| owner.subscription);
    let replaced_directories = previous_id
        .and_then(|id| state.subscriptions.get(&id))
        .map_or(0, |value| value.directories);
    if previous_id.is_none() && state.subscriptions.len() >= MAX_SUBSCRIPTIONS
        || state.subscriptions.values().map(|value| value.directories).sum::<usize>()
            - replaced_directories
            + watched_count
            + reserved_recovery_paths
            > MAX_WATCH_PATHS
    {
        return Err(invalid("native watcher capacity reached; token polling remains available"));
    }
    state.next = state
        .next
        .checked_add(1)
        .ok_or_else(|| invalid("repository watcher identity exhausted"))?;
    let subscription = state.next;
    Ok((previous_id, subscription))
}

fn build_recovery_coverage(
    common: PathBuf,
    paths: &[PathBuf],
    watched_paths: &HashSet<PathBuf>,
    recovery_ancestors: Option<(PathBuf, PathBuf)>,
    recovery_watch_roots: Vec<PathBuf>,
) -> Result<WatchCoverage, Error> {
    let mut content_roots = vec![common.join("objects"), common.join("logs")];
    let worktree_metadata = common.join("worktrees");
    for path in paths {
        if path.parent() == Some(worktree_metadata.as_path()) {
            content_roots.push(path.join("logs"));
        }
    }
    let recovery_baseline = watched_paths.clone();
    // see NGG-302
    let (expected_creation, recovery_ancestor_paths, recovery) = match recovery_ancestors {
        Some((recovery_parent, recovery_root)) => {
            // see NGG-302
            content_roots.extend(recovery_watch_roots);
            content_roots.push(recovery_root.clone());
            let parent_already_watched = watched_paths.contains(&recovery_parent);
            let root_already_watched = watched_paths.contains(&recovery_root);
            let parent_identity = dir_state(&recovery_parent)?;
            let root_identity = dir_state(&recovery_root)?;
            let expected_creation =
                if parent_identity.is_none() { vec![recovery_parent.clone()] } else { Vec::new() };
            let recovery_ancestor_paths = vec![recovery_parent.clone(), recovery_root.clone()];
            let coverage = RecoveryCoverage {
                parent: recovery_parent,
                root: recovery_root,
                baseline: recovery_baseline,
                parent_attached: parent_already_watched && parent_identity.is_some(),
                root_attached: root_already_watched && root_identity.is_some(),
                parent_scanned: false,
                parent_identity,
                root_identity,
            };
            (expected_creation, recovery_ancestor_paths, Some(coverage))
        }
        None => (Vec::new(), Vec::new(), None),
    };
    Ok(WatchCoverage { content_roots, expected_creation, recovery_ancestor_paths, recovery })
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
            state: Arc::new(Mutex::new(WatchState {
                subscriptions: HashMap::new(),
                next: 0,
                next_ticket: 0,
                owners: HashMap::new(),
                closed: false,
            })),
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
            if state.owners.get(owner).is_some_and(|current| current.window != window) {
                return Err(invalid(ERR_WINDOW_MISMATCH));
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

    pub fn begin_subscription(
        &self,
        window: &str,
        owner: &str,
    ) -> Result<Option<RepositoryWatchRequest>, Error> {
        validate_owner_id(window)?;
        validate_owner_id(owner)?;
        let mut state = lock(&self.state)?;
        if state.closed {
            return Err(invalid("repository watcher is shut down"));
        }
        let Some(current) = state.owners.get(owner) else {
            return Ok(None);
        };
        if current.window != window {
            return Err(invalid(ERR_WINDOW_MISMATCH));
        }
        let ticket = next_ticket(&mut state)?;
        let current = state
            .owners
            .get_mut(owner)
            .ok_or_else(|| invalid("repository watcher window is closed"))?;
        current.ticket = ticket;
        Ok(Some(RepositoryWatchRequest { owner: owner.to_string(), ticket }))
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
        window: &str,
        request: RepositoryWatchRequest,
        repo_path: &str,
        generation: u32,
    ) -> Result<RepositoryWatchSubscription, Error> {
        validate_owner_id(window)?;
        {
            let state = lock(&self.state)?;
            validate_request(&state, window, &request)?;
        }
        let paths = git_engine::repository_watch_paths(repo_path)?;
        let mut state = lock(&self.state)?;
        validate_request(&state, window, &request)?;
        let watched_paths: HashSet<PathBuf> = paths.iter().cloned().collect();
        // see NGG-302
        let remote = matches!(self.profile, WatchProfile::Remote);
        let recovery_ancestors = if remote {
            let recovery_root = git_engine::repository_recovery_ref_watch_root(repo_path)?;
            let recovery_parent = recovery_root
                .parent()
                .ok_or_else(|| invalid(ERR_RECOVERY_ROOT_NO_PARENT))?
                .to_path_buf();
            Some((recovery_parent, recovery_root))
        } else {
            None
        };
        let reserved_recovery_paths = match &recovery_ancestors {
            Some((parent, root)) => {
                [parent, root].into_iter().filter(|path| !watched_paths.contains(*path)).count()
            }
            None => 0,
        };
        let (previous_id, subscription) =
            reserve_capacity(&mut state, &request.owner, paths.len(), reserved_recovery_paths)?;
        let response = RepositoryWatchSubscription {
            subscription,
            repo_path: repo_path.to_string(),
            generation,
            watched_directories: paths.len() as u32,
        };
        let common = git_engine::repository_identity(repo_path)?;
        let recovery_watch_roots = if remote {
            git_engine::repository_recovery_watch_roots(repo_path)?
        } else {
            Vec::new()
        };
        let coverage = build_recovery_coverage(
            common,
            &paths,
            &watched_paths,
            recovery_ancestors,
            recovery_watch_roots,
        )?;
        crate::reads::watch_started(repo_path, subscription)?;
        let spawned = self.spawn_watch_worker(
            repo_path,
            generation,
            subscription,
            &paths,
            watched_paths,
            coverage,
        );
        let (stop, worker, ref_changes) = match spawned {
            Ok(worker) => worker,
            Err(error) => {
                crate::reads::watch_stopped(repo_path)?;
                return Err(error);
            }
        };
        state.subscriptions.insert(
            subscription,
            Subscription {
                repo_path: repo_path.to_owned(),
                stop,
                worker: Some(worker),
                directories: paths.len() + reserved_recovery_paths,
                _ref_changes: ref_changes,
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

    fn spawn_watch_worker(
        &self,
        repo_path: &str,
        generation: u32,
        subscription: u32,
        paths: &[PathBuf],
        watched_paths: HashSet<PathBuf>,
        coverage: WatchCoverage,
    ) -> Result<SpawnedWatchWorker, Error> {
        let remote = matches!(self.profile, WatchProfile::Remote);
        let WatchCoverage { content_roots, expected_creation, recovery_ancestor_paths, recovery } =
            coverage;
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(1);
        let last_error = Arc::new(Mutex::new(None::<String>));
        let callback_error = Arc::clone(&last_error);
        let callback_stop = Arc::clone(&stop);
        let callback_repo_path = repo_path.to_owned();
        let topology_changed = Arc::new(AtomicBool::new(false));
        let callback_topology = Arc::clone(&topology_changed);
        let ref_changes: Option<RefChanges> =
            remote.then(|| Arc::new(Mutex::new(Some(BTreeSet::new()))));
        let callback_ref_changes = ref_changes.clone();
        let callback_common =
            if remote { Some(git_engine::repository_identity(repo_path)?) } else { None };
        let relevance =
            if remote { None } else { Some(git_engine::repository_watch_relevance(repo_path)?) };
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                if callback_stop.load(Ordering::Acquire)
                    || callback_topology.load(Ordering::Acquire)
                {
                    return;
                }
                match result {
                    Ok(event) => {
                        if remote {
                            match topology_invalidated(
                                &event,
                                &watched_paths,
                                &content_roots,
                                &expected_creation,
                                &recovery_ancestor_paths,
                                |path| {
                                    std::fs::symlink_metadata(path)
                                        .map(|metadata| metadata.is_dir())
                                },
                            ) {
                                Ok(true) => callback_topology.store(true, Ordering::Release),
                                Ok(false) => {}
                                Err(error) => {
                                    record_callback_error(&callback_error, &error.to_string());
                                    callback_topology.store(true, Ordering::Release);
                                }
                            }
                        }
                        if matches!(event.kind, EventKind::Access(_))
                            && !callback_topology.load(Ordering::Acquire)
                        {
                            return;
                        }
                        if !callback_topology.load(Ordering::Acquire) {
                            if let Some(relevance) = &relevance {
                                match relevance.affects_repository(&event.paths) {
                                    Ok(true) => {}
                                    Ok(false) => return,
                                    Err(error) => {
                                        if !record_callback_error(
                                            &callback_error,
                                            &error.to_string(),
                                        ) {
                                            callback_stop.store(true, Ordering::Release);
                                            return;
                                        }
                                    }
                                }
                            }
                            if let (Some(ref_changes), Some(common)) =
                                (&callback_ref_changes, &callback_common)
                            {
                                match ref_changes.lock() {
                                    Ok(mut pending) => {
                                        let changes = event_ref_changes(&event, common);
                                        match (pending.as_mut(), changes) {
                                            (Some(all), Some(changes)) => {
                                                all.extend(changes);
                                                if all.len() > MAX_REF_CHANGES {
                                                    *pending = None;
                                                }
                                            }
                                            _ => *pending = None,
                                        }
                                    }
                                    Err(_) => {
                                        record_callback_error(
                                            &callback_error,
                                            ERR_REF_CHANGES_LOCK_POISONED,
                                        );
                                        callback_topology.store(true, Ordering::Release);
                                    }
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if !record_callback_error(&callback_error, &error.to_string()) {
                            callback_stop.store(true, Ordering::Release);
                            return;
                        }
                    }
                }
                if let Err(error) = crate::reads::watch_changed(&callback_repo_path) {
                    record_callback_error(&callback_error, &error.to_string());
                    callback_stop.store(true, Ordering::Release);
                    return;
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
        for path in paths {
            watcher.watch(path, RecursiveMode::NonRecursive).map_err(watch_error)?;
        }
        let worker_stop = Arc::clone(&stop);
        let state = Arc::downgrade(&self.state);
        let emit = Arc::clone(&self.emit);
        let event_template = RepositoryWatchEvent {
            subscription,
            repo_path: repo_path.to_string(),
            generation,
            sequence: 0,
            error: None,
            unavailable_reason: None,
            ref_changes: None,
        };
        let policy = self.profile.policy();
        let worker_context =
            RecoveryWorker { policy, watcher, recovery, ref_changes: ref_changes.clone() };
        let worker_repo_path = repo_path.to_owned();
        let worker = std::thread::Builder::new()
            .name(format!("gitvane-watch-{subscription}"))
            .spawn(move || {
                let result = run_events(
                    receiver,
                    worker_stop,
                    topology_changed,
                    last_error,
                    emit,
                    event_template,
                    worker_context,
                );
                if let Err(error) = crate::reads::watch_finished(&worker_repo_path, subscription) {
                    eprintln!("{error}");
                }
                if let Err(error) = &result {
                    eprintln!("repository watcher stopped with an error: {error}");
                    if let Some(state) = state.upgrade() {
                        match state.lock() {
                            Ok(mut state) => {
                                if let Some(mut failed) = state.subscriptions.remove(&subscription)
                                {
                                    drop(failed.worker.take());
                                    if let Some(owner) = state
                                        .owners
                                        .values_mut()
                                        .find(|owner| owner.subscription == Some(subscription))
                                    {
                                        owner.subscription = None;
                                    }
                                }
                            }
                            Err(_) => eprintln!("repository watcher state lock poisoned"),
                        }
                    }
                }
                result
            })
            .map_err(|error| {
                invalid(&format!("cannot start repository watcher worker: {error}"))
            })?;
        Ok((stop, worker, ref_changes))
    }

    pub fn unsubscribe(&self, window: &str, owner: &str, subscription: u32) -> Result<(), Error> {
        validate_owner_id(window)?;
        validate_owner_id(owner)?;
        let removed = {
            let mut state = lock(&self.state)?;
            if state.owners.get(owner).is_some_and(|current| current.window != window) {
                return Err(invalid(ERR_WINDOW_MISMATCH));
            }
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

    pub fn wait_for_subscription_completion(&self, subscription: u32) -> Result<(), Error> {
        let worker = {
            let mut state = lock(&self.state)?;
            state
                .subscriptions
                .get_mut(&subscription)
                .and_then(|value| value.worker.take())
                .ok_or_else(|| invalid("repository watcher subscription has no worker"))?
        };
        worker.join().map_err(|_| invalid("repository watcher worker did not complete"))?
    }

    pub fn active_subscription_count(&self) -> Result<usize, Error> {
        let state = lock(&self.state)?;
        Ok(state.subscriptions.len())
    }

    #[cfg(feature = "test-support")]
    pub fn ref_changes_for_test(
        &self,
        subscription: u32,
    ) -> Result<Arc<Mutex<Option<BTreeSet<String>>>>, Error> {
        let state = lock(&self.state)?;
        state
            .subscriptions
            .get(&subscription)
            .and_then(|subscription| subscription._ref_changes.as_ref())
            .cloned()
            .ok_or_else(|| invalid("repository watcher ref-change lock is unavailable"))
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

fn validate_request(
    state: &WatchState,
    window: &str,
    request: &RepositoryWatchRequest,
) -> Result<(), Error> {
    if state.owners.get(&request.owner).is_some_and(|owner| owner.window != window) {
        return Err(invalid(ERR_WINDOW_MISMATCH));
    }
    if state.closed
        || !state.owners.get(&request.owner).is_some_and(|owner| owner.ticket == request.ticket)
    {
        return Err(invalid(
            "repository watcher request belongs to a closed or superseded window context",
        ));
    }
    Ok(())
}

pub fn topology_invalidated(
    event: &notify::Event,
    watched: &HashSet<PathBuf>,
    content_roots: &[PathBuf],
    expected_creation: &[PathBuf],
    recovery_ancestors: &[PathBuf],
    metadata_is_dir: impl Fn(&std::path::Path) -> std::io::Result<bool>,
) -> Result<bool, Error> {
    if event.need_rescan() {
        return Ok(true);
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return Ok(false);
    }
    // see NGG-302
    if matches!(
        event.kind,
        EventKind::Any | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    ) && event.paths.iter().any(|path| recovery_ancestors.contains(path))
    {
        return Ok(true);
    }
    let content_root_topology =
        matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)));
    if content_root_topology && event.paths.iter().any(|path| content_roots.contains(path)) {
        return Ok(true);
    }
    let relevant: Vec<_> = event
        .paths
        .iter()
        .filter(|path| !content_roots.iter().any(|root| path.starts_with(root)))
        .collect();
    if !event.paths.is_empty() && relevant.is_empty() {
        return Ok(false);
    }
    // see NGG-302
    if matches!(event.kind, EventKind::Create(CreateKind::Folder))
        && !relevant.is_empty()
        && relevant.iter().all(|path| expected_creation.contains(path))
    {
        return Ok(false);
    }
    if matches!(
        event.kind,
        EventKind::Any
            | EventKind::Create(CreateKind::Folder)
            | EventKind::Remove(RemoveKind::Folder)
    ) {
        return Ok(true);
    }
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    ) {
        return Ok(false);
    }
    for path in relevant {
        if watched.contains(path) {
            return Ok(true);
        }
        match metadata_is_dir(path) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(source)
                if source.kind() == std::io::ErrorKind::NotFound
                    && matches!(
                        event.kind,
                        EventKind::Create(_)
                            | EventKind::Remove(_)
                            | EventKind::Modify(ModifyKind::Name(_))
                    ) => {}
            Err(source) => {
                return Err(Error::Repo {
                    operation: ERR_EVENT_PATH_METADATA,
                    path: Some((*path).to_path_buf()),
                    detail: source.to_string(),
                });
            }
        }
    }
    Ok(false)
}

fn event_ref_changes(event: &notify::Event, common: &std::path::Path) -> Option<Vec<String>> {
    if event.need_rescan() || event.paths.is_empty() || matches!(event.kind, EventKind::Any) {
        return None;
    }
    let mut changes = Vec::new();
    for path in &event.paths {
        if !path.starts_with(common) {
            continue;
        }
        let relative = path.strip_prefix(common).ok()?;
        if relative == std::path::Path::new("packed-refs") {
            return None;
        }
        if relative.starts_with("refs") {
            let name = relative.to_str()?;
            if name == "refs" {
                return None;
            }
            if !name.ends_with(".lock") {
                changes.push(name.to_owned());
            }
        } else if !ignored_git_metadata(relative) {
            return None;
        }
    }
    Some(changes)
}

fn ignored_git_metadata(relative: &std::path::Path) -> bool {
    let metadata = if relative.starts_with("worktrees") {
        let mut components = relative.components();
        if !matches!(components.nth(1), Some(std::path::Component::Normal(_))) {
            return false;
        }
        components.as_path()
    } else {
        relative
    };
    matches!(
        metadata.to_str(),
        Some(
            "HEAD"
                | "HEAD.lock"
                | "index"
                | "index.lock"
                | "FETCH_HEAD"
                | "FETCH_HEAD.lock"
                | "ORIG_HEAD"
                | "ORIG_HEAD.lock"
                | "COMMIT_EDITMSG"
                | "COMMIT_EDITMSG.lock"
                | "packed-refs.lock"
        )
    ) || metadata.starts_with("objects")
        || metadata.starts_with("logs")
}

// see NGG-302
struct RecoveryWorker {
    policy: CoalescePolicy,
    watcher: RecommendedWatcher,
    recovery: Option<RecoveryCoverage>,
    ref_changes: Option<RefChanges>,
}

fn reconcile_recovery(
    worker: &mut RecoveryWorker,
    topology_changed: &Arc<AtomicBool>,
) -> Result<(), Error> {
    let Some(coverage) = worker.recovery.as_mut() else { return Ok(()) };
    if coverage.attempt_attach(&mut worker.watcher)? {
        topology_changed.store(true, Ordering::Release);
    }
    Ok(())
}

fn reconcile_or_terminal(
    worker: &mut RecoveryWorker,
    topology_changed: &Arc<AtomicBool>,
    emit: &EmitInvalidation,
    event: &mut RepositoryWatchEvent,
    stop: &Arc<AtomicBool>,
) -> Result<(), Error> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    if let Err(error) = reconcile_recovery(worker, topology_changed) {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        return match emit_terminal(emit, event, stop, None) {
            Ok(()) => Err(error),
            Err(emit_error) => {
                Err(invalid(&format!("{error}{ERR_TERMINAL_EMIT_COMBINED_SUFFIX}{emit_error}")))
            }
        };
    }
    Ok(())
}

fn emit_terminal(
    emit: &EmitInvalidation,
    event: &mut RepositoryWatchEvent,
    stop: &Arc<AtomicBool>,
    detail: Option<String>,
) -> Result<(), Error> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    event.sequence = event
        .sequence
        .checked_add(1)
        .ok_or_else(|| invalid("repository watcher event sequence exhausted"))?;
    event.error = Some(match detail {
        Some(detail) => format!("{detail}; {TOPOLOGY_RESYNC}"),
        None => TOPOLOGY_RESYNC.to_string(),
    });
    repository_unavailable(event)?;
    event.ref_changes = None;
    emit(event.clone())?;
    stop.store(true, Ordering::Release);
    Ok(())
}

fn repository_unavailable(event: &mut RepositoryWatchEvent) -> Result<bool, Error> {
    match git_engine::repository_metadata(&event.repo_path) {
        Ok(_) => Ok(false),
        Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
            event.error = Some(error.to_string());
            event.unavailable_reason = Some(git_engine::repository_unavailable_reason(
                std::path::Path::new(&event.repo_path),
            ));
            event.ref_changes = None;
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

fn run_events(
    receiver: mpsc::Receiver<()>,
    stop: Arc<AtomicBool>,
    topology_changed: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    emit: EmitInvalidation,
    mut event: RepositoryWatchEvent,
    mut worker: RecoveryWorker,
) -> Result<(), Error> {
    let mut availability_checked = std::time::Instant::now();
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    reconcile_or_terminal(&mut worker, &topology_changed, &emit, &mut event, &stop)?;
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    if topology_changed.load(Ordering::Acquire) {
        let detail = lock(&last_error)?.take();
        emit_terminal(&emit, &mut event, &stop, detail)?;
        if let Some(ref_changes) = &worker.ref_changes {
            drop(lock_ref_changes(ref_changes)?);
        }
        return Ok(());
    }
    while !stop.load(Ordering::Acquire) {
        if availability_checked.elapsed() >= REPOSITORY_AVAILABILITY_CHECK_INTERVAL {
            availability_checked = std::time::Instant::now();
            if repository_unavailable(&mut event)? {
                event.sequence = event
                    .sequence
                    .checked_add(1)
                    .ok_or_else(|| invalid("repository watcher event sequence exhausted"))?;
                emit(event.clone())?;
                stop.store(true, Ordering::Release);
                return Ok(());
            }
        }
        match receiver.recv_timeout(worker.policy.max_window) {
            Ok(()) => {
                reconcile_or_terminal(&mut worker, &topology_changed, &emit, &mut event, &stop)?;
                let started = std::time::Instant::now();
                while let Some(wait) = next_wait_or_flush(
                    started.elapsed(),
                    worker.policy.settle,
                    worker.policy.max_window,
                ) {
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
                // see NGG-302
                reconcile_or_terminal(&mut worker, &topology_changed, &emit, &mut event, &stop)?;
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                event.sequence = event
                    .sequence
                    .checked_add(1)
                    .ok_or_else(|| invalid("repository watcher event sequence exhausted"))?;
                let terminal = topology_changed.load(Ordering::Acquire);
                event.error = if terminal {
                    let detail = lock(&last_error)?.take();
                    Some(match detail {
                        Some(detail) => format!("{detail}; {TOPOLOGY_RESYNC}"),
                        None => TOPOLOGY_RESYNC.to_string(),
                    })
                } else {
                    lock(&last_error)?.take()
                };
                event.ref_changes = match &worker.ref_changes {
                    Some(ref_changes) => match lock_ref_changes(ref_changes) {
                        Ok(mut changes) => changes
                            .replace(BTreeSet::new())
                            .map(|changes| changes.into_iter().collect()),
                        Err(error) if terminal => {
                            event.ref_changes = None;
                            emit(event.clone())?;
                            return Err(error);
                        }
                        Err(error) => return Err(error),
                    },
                    None => None,
                };
                if terminal {
                    repository_unavailable(&mut event)?;
                }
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

fn record_callback_error(slot: &Mutex<Option<String>>, detail: &str) -> bool {
    match slot.lock() {
        Ok(mut latest) => {
            *latest = Some(detail.chars().take(MAX_ERROR_CHARACTERS).collect());
            true
        }
        Err(_) => {
            eprintln!("repository watcher error state lock poisoned");
            false
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, Error> {
    mutex.lock().map_err(|_| invalid("repository watcher state lock poisoned"))
}
fn lock_ref_changes(mutex: &RefChanges) -> Result<MutexGuard<'_, Option<BTreeSet<String>>>, Error> {
    mutex.lock().map_err(|_| invalid(ERR_REF_CHANGES_LOCK_POISONED))
}
fn invalid(detail: &str) -> Error {
    Error::Ipc { detail: detail.to_string() }
}
fn watch_error(error: notify::Error) -> Error {
    invalid(&format!(
        "native repository watcher unavailable: {error}; token polling remains available"
    ))
}
fn io_error(error: std::io::Error) -> Error {
    invalid(&format!("{ERR_IO_FAILURE_PREFIX}: {error}"))
}

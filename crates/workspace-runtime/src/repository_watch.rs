use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use git_engine::RepositoryWatchImpact;
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use shared_errors::Error;

pub const MAX_SUBSCRIPTIONS: usize = shared_types::remote_catalog::MAX_WATCH_SUBSCRIPTIONS;
const NATIVE_RECURSION: bool = !cfg!(target_os = "linux");
const GIT_ENTRY: &str = ".git";
const MAX_REF_CHANGES: usize = 4096;
const MAX_ERROR_CHARACTERS: usize = 256;
const TOPOLOGY_RESYNC: &str = "Native watch topology changed; resynchronization required";
const ERR_RECOVERY_ROOT_NO_PARENT: &str = "repository recovery-ref root has no parent directory";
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
const LOCAL_MAX_COALESCE_WINDOW: Duration = Duration::from_millis(100);
const REMOTE_MAX_COALESCE_WINDOW: Duration = Duration::from_millis(25);
// see NGG-242/NGG-268
const LOCAL_SETTLE_INTERVAL: Duration = Duration::from_millis(40);
// see NGG-4222
const LOCAL_MIN_EMIT_GAP: Duration = Duration::from_millis(250);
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
pub(crate) struct CoalescePolicy {
    pub(crate) settle: Duration,
    pub(crate) max_window: Duration,
    pub(crate) min_emit_gap: Duration,
}

impl CoalescePolicy {
    pub(crate) const LOCAL: Self = Self {
        settle: LOCAL_SETTLE_INTERVAL,
        max_window: LOCAL_MAX_COALESCE_WINDOW,
        min_emit_gap: LOCAL_MIN_EMIT_GAP,
    };
    const REMOTE: Self = Self {
        settle: REMOTE_SETTLE_INTERVAL,
        max_window: REMOTE_MAX_COALESCE_WINDOW,
        min_emit_gap: Duration::ZERO,
    };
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
// see NGG-4222
pub fn emit_gap_remaining(
    since_last_emit: Option<Duration>,
    min_gap: Duration,
) -> Option<Duration> {
    let remaining = min_gap.checked_sub(since_last_emit?)?;
    (!remaining.is_zero()).then_some(remaining)
}

pub const REPOSITORY_INVALIDATED_EVENT: &str = "repository-invalidated";
const MAX_OWNER_ID_LENGTH: usize = 128;
const OWNER_ID_EXTRA_CHARACTERS: [u8; 2] = *b"-_";
const ERR_WINDOW_MISMATCH: &str = "repository watcher owner belongs to another window";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryWatchSubscription {
    pub subscription: u32,
    pub repo_path: String,
    pub generation: u32,
    pub watched_directories: u32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryWatchEvent {
    pub subscription: u32,
    pub repo_path: String,
    pub generation: u32,
    pub sequence: u32,
    pub error: Option<String>,
    pub unavailable_reason: Option<shared_types::RepositoryUnavailableReason>,
    #[serde(skip)]
    pub ref_changes: Option<Vec<String>>,
    #[serde(skip)]
    pub impact: RepositoryWatchImpact,
}

type EmitInvalidation = Arc<dyn Fn(RepositoryWatchEvent) -> Result<(), Error> + Send + Sync>;
type ReportExit = Arc<dyn Fn(RepositoryWatchEvent) + Send + Sync>;
type WatchWorker = JoinHandle<Result<(), Error>>;
type RefChanges = Arc<Mutex<Option<BTreeSet<String>>>>;
type NewDirectories = Arc<Mutex<Vec<PathBuf>>>;
type PendingImpact = Arc<Mutex<RepositoryWatchImpact>>;
type SpawnedWatchWorker = (Arc<AtomicBool>, WatchWorker, Option<RefChanges>, u32, Arc<AtomicBool>);

struct Subscription {
    stop: Arc<AtomicBool>,
    worker: Option<WatchWorker>,
    _ref_changes: Option<RefChanges>,
    exited: Arc<AtomicBool>,
}

// see NGG-302
struct RecoveryCoverage {
    parent: PathBuf,
    root: PathBuf,
    parent_attached: bool,
    root_attached: bool,
    parent_identity: Option<DirectoryIdentity>,
    root_identity: Option<DirectoryIdentity>,
}

impl RecoveryCoverage {
    fn identity_changed(&mut self) -> Result<bool, Error> {
        if self.parent_attached && dir_state(&self.parent)? != self.parent_identity {
            return Ok(true);
        }
        if self.root_attached && dir_state(&self.root)? != self.root_identity {
            return Ok(true);
        }
        if !self.parent_attached {
            self.parent_identity = dir_state(&self.parent)?;
            self.parent_attached = self.parent_identity.is_some();
        }
        if self.parent_attached && !self.root_attached {
            self.root_identity = dir_state(&self.root)?;
            self.root_attached = self.root_identity.is_some();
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
    report_exit: Option<ReportExit>,
    profile: WatchProfile,
}

struct WatchSpawn<'a> {
    repo_path: &'a str,
    generation: u32,
    subscription: u32,
    paths: &'a [PathBuf],
    watched_paths: HashSet<PathBuf>,
    coverage: WatchCoverage,
    presence: Arc<crate::status_cache::WatchPresence>,
}

struct WatchCoverage {
    content_roots: Vec<PathBuf>,
    expected_creation: Vec<PathBuf>,
    recovery_ancestor_paths: Vec<PathBuf>,
    recovery: Option<RecoveryCoverage>,
}

fn next_subscription(state: &mut WatchState) -> Result<u32, Error> {
    state.next = state
        .next
        .checked_add(1)
        .ok_or_else(|| invalid("repository watcher identity exhausted"))?;
    Ok(state.next)
}

fn replaced_subscription(state: &WatchState, owner: &str) -> Result<Option<u32>, Error> {
    let previous_id = state.owners.get(owner).and_then(|owner| owner.subscription);
    if previous_id.is_none() && state.subscriptions.len() >= MAX_SUBSCRIPTIONS {
        return Err(invalid("native watcher capacity reached; token polling remains available"));
    }
    Ok(previous_id)
}

fn build_recovery_coverage(
    common: PathBuf,
    recovery_ancestors: Option<(PathBuf, PathBuf)>,
    recovery_watch_roots: Vec<PathBuf>,
) -> Result<WatchCoverage, Error> {
    let mut content_roots = vec![common.join("objects"), common.join("logs")];
    match std::fs::read_dir(common.join("worktrees")) {
        Ok(entries) => {
            for entry in entries {
                content_roots.push(entry.map_err(io_error)?.path().join("logs"));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }
    // see NGG-302
    let (expected_creation, recovery_ancestor_paths, recovery) = match recovery_ancestors {
        Some((recovery_parent, recovery_root)) => {
            // see NGG-302
            content_roots.extend(recovery_watch_roots);
            content_roots.push(recovery_root.clone());
            let parent_identity = dir_state(&recovery_parent)?;
            let root_identity = dir_state(&recovery_root)?;
            let expected_creation =
                if parent_identity.is_none() { vec![recovery_parent.clone()] } else { Vec::new() };
            let recovery_ancestor_paths = vec![recovery_parent.clone(), recovery_root.clone()];
            let coverage = RecoveryCoverage {
                parent: recovery_parent,
                root: recovery_root,
                parent_attached: parent_identity.is_some(),
                root_attached: root_identity.is_some(),
                parent_identity,
                root_identity,
            };
            (expected_creation, recovery_ancestor_paths, Some(coverage))
        }
        None => (Vec::new(), Vec::new(), None),
    };
    Ok(WatchCoverage { content_roots, expected_creation, recovery_ancestor_paths, recovery })
}

pub const WATCH_OWNER_MISSING: &str = "repository watch owner is unavailable";
const WORKER_ENDED_UNEXPECTEDLY: &str = "repository watcher worker ended unexpectedly";
const EXCLUSIVE_WATCH_GENERATION: u32 = 0;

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
            report_exit: None,
            profile,
        }
    }

    pub fn with_exit_report(
        mut self,
        report: impl Fn(RepositoryWatchEvent) + Send + Sync + 'static,
    ) -> Self {
        self.report_exit = Some(Arc::new(report));
        self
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

    pub fn subscribe_exclusive(
        &self,
        window: &str,
        owner: &str,
        repo_path: &str,
    ) -> Result<u32, Error> {
        self.reset_owner(window, owner)?;
        let request = self
            .begin_subscription(window, owner)?
            .ok_or_else(|| Error::Ipc { detail: WATCH_OWNER_MISSING.to_owned() })?;
        Ok(self.subscribe(window, request, repo_path, EXCLUSIVE_WATCH_GENERATION)?.subscription)
    }

    pub fn subscribe(
        &self,
        window: &str,
        request: RepositoryWatchRequest,
        repo_path: &str,
        generation: u32,
    ) -> Result<RepositoryWatchSubscription, Error> {
        validate_owner_id(window)?;
        let subscription = {
            let mut state = lock(&self.state)?;
            validate_request(&state, window, &request)?;
            replaced_subscription(&state, &request.owner)?;
            next_subscription(&mut state)?
        };
        let paths = git_engine::repository_watch_paths(repo_path)?;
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
        let common = git_engine::repository_identity(repo_path)?;
        let recovery_watch_roots = if remote {
            git_engine::repository_recovery_watch_roots(repo_path)?
        } else {
            Vec::new()
        };
        let coverage = build_recovery_coverage(common, recovery_ancestors, recovery_watch_roots)?;
        let presence = Arc::new(crate::status_cache::WatchPresence::register(&paths)?);
        let spawned = self.spawn_watch_worker(WatchSpawn {
            repo_path,
            generation,
            subscription,
            paths: &paths,
            watched_paths,
            coverage,
            presence: Arc::clone(&presence),
        });
        let (stop, worker, ref_changes, watched_directories, exited) = match spawned {
            Ok(spawned) => spawned,
            Err(error) => {
                if let Err(release_error) = presence.release() {
                    eprintln!("repository watcher status presence not released: {release_error}");
                }
                return Err(error);
            }
        };
        let started = Subscription {
            stop,
            worker: Some(worker),
            _ref_changes: ref_changes,
            exited: Arc::clone(&exited),
        };
        let mut state = lock(&self.state)?;
        if exited.load(Ordering::Acquire) {
            return Err(invalid("repository watcher stopped before registration"));
        }
        validate_request(&state, window, &request)?;
        let previous_id = replaced_subscription(&state, &request.owner)?;
        state.subscriptions.insert(subscription, started);
        let owner = state
            .owners
            .get_mut(&request.owner)
            .ok_or_else(|| invalid("repository watcher window is closed"))?;
        owner.subscription = Some(subscription);
        let replaced = previous_id.and_then(|id| state.subscriptions.remove(&id));
        drop(state);
        drop(replaced);
        Ok(RepositoryWatchSubscription {
            subscription,
            repo_path: repo_path.to_string(),
            generation,
            watched_directories,
        })
    }

    fn spawn_watch_worker(&self, request: WatchSpawn<'_>) -> Result<SpawnedWatchWorker, Error> {
        let WatchSpawn {
            repo_path,
            generation,
            subscription,
            paths,
            watched_paths,
            coverage,
            presence,
        } = request;
        let remote = matches!(self.profile, WatchProfile::Remote);
        let WatchCoverage { content_roots, expected_creation, recovery_ancestor_paths, recovery } =
            coverage;
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::sync_channel(1);
        let last_error = Arc::new(Mutex::new(None::<String>));
        let callback_error = Arc::clone(&last_error);
        let callback_stop = Arc::clone(&stop);
        let callback_roots = paths.to_vec();
        let topology_changed = Arc::new(AtomicBool::new(false));
        let callback_topology = Arc::clone(&topology_changed);
        let ref_changes: Option<RefChanges> =
            remote.then(|| Arc::new(Mutex::new(Some(BTreeSet::new()))));
        let callback_ref_changes = ref_changes.clone();
        let callback_common =
            if remote { Some(git_engine::repository_identity(repo_path)?) } else { None };
        let relevance = watch_relevance(repo_path, remote)?;
        let new_directories: NewDirectories = Arc::new(Mutex::new(Vec::new()));
        let callback_new_directories = Arc::clone(&new_directories);
        let pending_impact = PendingImpact::default();
        let callback_impact = Arc::clone(&pending_impact);
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let halted = callback_stop.load(Ordering::Acquire)
                    || callback_topology.load(Ordering::Acquire);
                let impact = match &result {
                    _ if !crate::status_cache::event_invalidates(&result) => {
                        Ok(RepositoryWatchImpact::default())
                    }
                    Ok(event) if !halted && !event.need_rescan() => relevance.impact(&event.paths),
                    _ => Ok(RepositoryWatchImpact::everything()),
                };
                let (impact, relevant) = match impact {
                    Ok(impact) => {
                        let relevant = !impact.is_none();
                        (impact, Ok(relevant))
                    }
                    Err(error) => (RepositoryWatchImpact::everything(), Err(error)),
                };
                let touched = impact.checkouts.iter().cloned().collect::<Vec<_>>();
                let stale = if impact.repository { &callback_roots } else { &touched };
                if let Err(error) = crate::status_cache::invalidate(stale) {
                    record_callback_error(&callback_error, &error.to_string());
                    callback_stop.store(true, Ordering::Release);
                    return;
                }
                if halted {
                    return;
                }
                match result {
                    Ok(event) => {
                        queue_directories(&callback_new_directories, &event, &callback_error);
                        if let Some(common) = &callback_common {
                            match topology_invalidated(
                                &event,
                                TopologyScope {
                                    watched: &watched_paths,
                                    git_dir: common,
                                    content_roots: &content_roots,
                                    expected_creation: &expected_creation,
                                    recovery_ancestors: &recovery_ancestor_paths,
                                },
                                |path| {
                                    relevance.affects_repository(std::slice::from_ref(
                                        &path.to_path_buf(),
                                    ))
                                },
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
                        if crate::status_cache::is_read_only_access(&event.kind)
                            && !callback_topology.load(Ordering::Acquire)
                        {
                            return;
                        }
                        if !callback_topology.load(Ordering::Acquire) {
                            match relevant {
                                Ok(true) => {}
                                Ok(false) => return,
                                Err(error) => {
                                    if !record_callback_error(&callback_error, &error.to_string()) {
                                        callback_stop.store(true, Ordering::Release);
                                        return;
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
                        let budget = matches!(error.kind, notify::ErrorKind::MaxFilesWatch);
                        if !record_callback_error(&callback_error, &callback_detail(&error)) {
                            callback_stop.store(true, Ordering::Release);
                            return;
                        }
                        if budget {
                            callback_topology.store(true, Ordering::Release);
                        }
                    }
                }
                if let Err(error) = lock(&callback_impact).map(|mut pending| pending.merge(impact))
                {
                    record_callback_error(&callback_error, &error.to_string());
                    callback_topology.store(true, Ordering::Release);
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
        let worker_relevance =
            (!NATIVE_RECURSION).then(|| watch_relevance(repo_path, remote)).transpose()?;
        let mut watched_directories = 0;
        let mut walked = HashSet::new();
        for path in paths {
            if NATIVE_RECURSION && paths.iter().any(|root| root != path && path.starts_with(root)) {
                continue;
            }
            watched_directories +=
                watch_tree(&mut watcher, worker_relevance.as_ref(), path.clone(), &mut walked)?;
        }
        let worker_stop = Arc::clone(&stop);
        let exited = Arc::new(AtomicBool::new(false));
        let worker_exited = Arc::clone(&exited);
        let state = Arc::downgrade(&self.state);
        let emit = Arc::clone(&self.emit);
        let report_exit = self.report_exit.clone();
        let event_template = RepositoryWatchEvent {
            subscription,
            repo_path: repo_path.to_string(),
            generation,
            sequence: 0,
            error: None,
            unavailable_reason: None,
            ref_changes: None,
            impact: RepositoryWatchImpact::everything(),
        };
        let exit_event = event_template.clone();
        let policy = self.profile.policy();
        let worker_context = RecoveryWorker {
            policy,
            watcher,
            relevance: worker_relevance,
            new_directories,
            recovery,
            ref_changes: ref_changes.clone(),
            pending_impact,
        };
        let worker = std::thread::Builder::new()
            .name(format!("gitvane-watch-{subscription}"))
            .spawn(move || {
                let result = run_events(
                    receiver,
                    Arc::clone(&worker_stop),
                    topology_changed,
                    last_error,
                    Arc::clone(&emit),
                    event_template,
                    worker_context,
                );
                let exit_detail = (!worker_stop.load(Ordering::Acquire)).then(|| {
                    result
                        .as_ref()
                        .err()
                        .map_or_else(|| WORKER_ENDED_UNEXPECTEDLY.to_owned(), Error::to_string)
                });
                if let Err(error) = &result {
                    eprintln!("repository watcher stopped with an error: {error}");
                }
                if let Err(error) = presence.release() {
                    eprintln!("repository watcher status presence not released: {error}");
                }
                if let Some(state) = state.upgrade() {
                    match state.lock() {
                        Ok(mut state) => {
                            worker_exited.store(true, Ordering::Release);
                            if result.is_err()
                                && let Some(mut failed) = state.subscriptions.remove(&subscription)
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
                let exit_event = RepositoryWatchEvent { error: exit_detail, ..exit_event };
                if let Some(report) = report_exit {
                    report(exit_event);
                } else if exit_event.error.is_some()
                    && let Err(error) = emit(exit_event)
                {
                    eprintln!("repository watcher exit not delivered: {error}");
                }
                result
            })
            .map_err(|error| {
                invalid(&format!("cannot start repository watcher worker: {error}"))
            })?;
        Ok((stop, worker, ref_changes, watched_directories, exited))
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

    pub fn attach_if_running(
        &self,
        subscription: u32,
        attach: impl FnOnce() -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let state = lock(&self.state)?;
        let running = state
            .subscriptions
            .get(&subscription)
            .is_some_and(|started| !started.exited.load(Ordering::Acquire));
        if running { attach() } else { Ok(false) }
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

pub struct TopologyScope<'a> {
    pub watched: &'a HashSet<PathBuf>,
    pub git_dir: &'a std::path::Path,
    pub content_roots: &'a [PathBuf],
    pub expected_creation: &'a [PathBuf],
    pub recovery_ancestors: &'a [PathBuf],
}

pub fn topology_invalidated(
    event: &notify::Event,
    scope: TopologyScope<'_>,
    is_relevant: impl Fn(&std::path::Path) -> Result<bool, Error>,
    metadata_is_dir: impl Fn(&std::path::Path) -> std::io::Result<bool>,
) -> Result<bool, Error> {
    let TopologyScope { watched, git_dir, content_roots, expected_creation, recovery_ancestors } =
        scope;
    if event.need_rescan() {
        return Ok(true);
    }
    if crate::status_cache::is_read_only_access(&event.kind) {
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
    let mut relevant = Vec::new();
    for path in &event.paths {
        if !content_roots.iter().any(|root| path.starts_with(root)) && is_relevant(path)? {
            relevant.push(path);
        }
    }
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
    let is_topology_path = |path: &PathBuf| {
        !NATIVE_RECURSION
            || watched.contains(path)
            || recovery_ancestors.contains(path)
            || path.starts_with(git_dir)
            || is_checkout_link(path, watched)
    };
    if matches!(
        event.kind,
        EventKind::Any
            | EventKind::Create(CreateKind::Folder)
            | EventKind::Remove(RemoveKind::Folder)
    ) {
        return Ok(relevant.is_empty() || relevant.iter().any(|path| is_topology_path(path)));
    }
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    ) {
        return Ok(false);
    }
    for path in relevant.into_iter().filter(|path| is_topology_path(path)) {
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

fn is_checkout_link(path: &std::path::Path, watched: &HashSet<PathBuf>) -> bool {
    path.file_name().is_some_and(|name| name == GIT_ENTRY)
        && path.parent().is_some_and(|parent| watched.contains(parent))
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
    relevance: Option<git_engine::RepositoryWatchRelevance>,
    new_directories: NewDirectories,
    recovery: Option<RecoveryCoverage>,
    ref_changes: Option<RefChanges>,
    pending_impact: PendingImpact,
}

fn reconcile_recovery(
    worker: &mut RecoveryWorker,
    topology_changed: &Arc<AtomicBool>,
) -> Result<(), Error> {
    let Some(coverage) = worker.recovery.as_mut() else { return Ok(()) };
    if coverage.identity_changed()? {
        topology_changed.store(true, Ordering::Release);
    }
    Ok(())
}

fn terminal_on_error(
    outcome: Result<(), Error>,
    describe: bool,
    emit: &EmitInvalidation,
    event: &mut RepositoryWatchEvent,
    stop: &Arc<AtomicBool>,
) -> Result<(), Error> {
    let Err(error) = outcome else { return Ok(()) };
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let detail = describe.then(|| error.to_string());
    match emit_terminal(emit, event, stop, detail) {
        Ok(()) => Err(error),
        Err(emit_error) => {
            Err(invalid(&format!("{error}{ERR_TERMINAL_EMIT_COMBINED_SUFFIX}{emit_error}")))
        }
    }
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
    terminal_on_error(reconcile_recovery(worker, topology_changed), false, emit, event, stop)
}

fn register_new_directories(
    worker: &mut RecoveryWorker,
    emit: &EmitInvalidation,
    event: &mut RepositoryWatchEvent,
    stop: &Arc<AtomicBool>,
) -> Result<(), Error> {
    terminal_on_error(watch_new_directories(worker), true, emit, event, stop)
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
    let mut last_emit: Option<std::time::Instant> = None;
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
                register_new_directories(&mut worker, &emit, &mut event, &stop)?;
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
                        Ok(()) => register_new_directories(&mut worker, &emit, &mut event, &stop)?,
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    }
                }
                while let Some(wait) = emit_gap_remaining(
                    last_emit.map(|emitted| emitted.elapsed()),
                    worker.policy.min_emit_gap,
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
                register_new_directories(&mut worker, &emit, &mut event, &stop)?;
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
                    Some(ref_changes) => lock_ref_changes(ref_changes)?
                        .replace(BTreeSet::new())
                        .map(|changes| changes.into_iter().collect()),
                    None => None,
                };
                event.impact = std::mem::take(&mut *lock(&worker.pending_impact)?);
                if terminal {
                    repository_unavailable(&mut event)?;
                }
                emit(event.clone())?;
                last_emit = Some(std::time::Instant::now());
                if terminal {
                    stop.store(true, Ordering::Release);
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                register_new_directories(&mut worker, &emit, &mut event, &stop)?;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
    Ok(())
}

fn watch_relevance(
    repo_path: &str,
    remote: bool,
) -> Result<git_engine::RepositoryWatchRelevance, Error> {
    let relevance = git_engine::repository_watch_relevance(repo_path)?;
    Ok(if remote { relevance.with_unknown_metadata_relevant() } else { relevance })
}

fn queue_directories(
    queue: &NewDirectories,
    event: &notify::Event,
    errors: &Mutex<Option<String>>,
) {
    let announces = matches!(
        event.kind,
        EventKind::Create(CreateKind::Folder) | EventKind::Modify(ModifyKind::Name(_))
    );
    if NATIVE_RECURSION || !announces {
        return;
    }
    if let Err(error) = lock(queue).map(|mut pending| pending.extend_from_slice(&event.paths)) {
        record_callback_error(errors, &error.to_string());
    }
}

fn skip_vanished<T>(result: std::io::Result<T>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

fn watch_tree(
    watcher: &mut RecommendedWatcher,
    relevance: Option<&git_engine::RepositoryWatchRelevance>,
    start: PathBuf,
    walked: &mut HashSet<PathBuf>,
) -> Result<u32, Error> {
    let Some(relevance) = relevance else {
        watcher.watch(&start, RecursiveMode::Recursive).map_err(watch_error)?;
        return Ok(1);
    };
    let mut watched = 0;
    let mut pending = vec![start];
    while let Some(directory) = pending.pop() {
        if !relevance.affects_repository(std::slice::from_ref(&directory))? {
            continue;
        }
        if !walked.insert(directory.clone()) {
            continue;
        }
        match watcher.watch(&directory, RecursiveMode::NonRecursive) {
            Ok(()) => watched += 1,
            Err(error)
                if matches!(
                    &error.kind,
                    notify::ErrorKind::Io(source) if source.kind() == std::io::ErrorKind::NotFound
                ) =>
            {
                continue;
            }
            Err(error) => return Err(watch_error(error)),
        }
        let Some(entries) = skip_vanished(std::fs::read_dir(&directory))? else { continue };
        for entry in entries {
            let Some(entry) = skip_vanished(entry)? else { continue };
            if skip_vanished(entry.file_type())?.is_some_and(|kind| kind.is_dir()) {
                pending.push(entry.path());
            }
        }
    }
    Ok(watched)
}

fn watch_new_directories(worker: &mut RecoveryWorker) -> Result<(), Error> {
    let queued = std::mem::take(&mut *lock(&worker.new_directories)?);
    for path in queued {
        if skip_vanished(std::fs::symlink_metadata(&path))?
            .is_some_and(|metadata| metadata.is_dir())
        {
            watch_tree(&mut worker.watcher, worker.relevance.as_ref(), path, &mut HashSet::new())?;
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
fn callback_detail(error: &notify::Error) -> String {
    match error.kind {
        notify::ErrorKind::MaxFilesWatch => Error::WatchBudgetExceeded.to_string(),
        _ => error.to_string(),
    }
}
pub(crate) fn watch_error(error: notify::Error) -> Error {
    if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) {
        return Error::WatchBudgetExceeded;
    }
    invalid(&format!(
        "native repository watcher unavailable: {error}; token polling remains available"
    ))
}
pub(crate) fn io_error(error: std::io::Error) -> Error {
    invalid(&format!("{ERR_IO_FAILURE_PREFIX}: {error}"))
}

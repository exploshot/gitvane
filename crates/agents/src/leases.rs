use crate::lease_validation::{validate_absolute_path, validate_label};
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open, openat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const ID_BYTES: usize = 16;
const MAX_LEASE_DURATION: Duration = Duration::from_secs(3600);
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

pub use shared_errors::{LeaseError, LeaseResult};

pub trait LeaseClock: Send + Sync {
    fn now(&self) -> Duration;
}
pub struct SystemLeaseClock {
    started: Instant,
}
impl Default for SystemLeaseClock {
    fn default() -> Self {
        Self { started: Instant::now() }
    }
}
impl LeaseClock for SystemLeaseClock {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }
}

pub trait WorktreeAuthority: Send + Sync {
    fn canonical_path(&self) -> &Path;
    fn common_repository_path(&self) -> &Path;
    fn validate(&self) -> LeaseResult<()>;
    fn validate_directory(&self, directory: &File) -> LeaseResult<()>;
    fn inspected_directory(&self) -> Option<&File> {
        None
    }
    fn advisory_directory(&self) -> Option<&File> {
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DirectoryIdentity {
    device: u64,
    inode: u64,
}
impl DirectoryIdentity {
    pub fn from_metadata(metadata: &Metadata) -> Self {
        Self { device: metadata.dev(), inode: metadata.ino() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LeaseId([u8; ID_BYTES]);
impl LeaseId {
    pub fn to_hex(self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }
    fn create() -> LeaseResult<Self> {
        let mut bytes = [0; ID_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| LeaseError::RandomUnavailable)?;
        Ok(Self(bytes))
    }
    pub fn from_hex(hex: &str) -> LeaseResult<Self> {
        if hex.len() != ID_BYTES * 2 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(LeaseError::InvalidInput);
        }
        let mut bytes = [0u8; ID_BYTES];
        for (index, byte) in bytes.iter_mut().enumerate() {
            let chunk = hex.get(index * 2..index * 2 + 2).ok_or(LeaseError::InvalidInput)?;
            *byte = u8::from_str_radix(chunk, 16).map_err(|_| LeaseError::InvalidInput)?;
        }
        Ok(Self(bytes))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseStatus {
    Active,
    Expired,
    Broken,
    OwnerClosed,
    Draining,
    Quarantined,
}
#[derive(Debug, Clone)]
pub struct LeaseSnapshot {
    pub lease_id: LeaseId,
    pub worktree_path: PathBuf,
    /// Shared `.git` common directory; scopes a lease to a repo. NGG-243.
    pub common: PathBuf,
    pub owner: String,
    pub task_id: String,
    pub fence: u64,
    pub remaining: Duration,
    pub status: LeaseStatus,
}

struct Owner {
    id: LeaseId,
    label: String,
    alive: AtomicBool,
}
pub struct OwnerSession {
    core: Weak<Core>,
    owner: Arc<Owner>,
}
impl Drop for OwnerSession {
    fn drop(&mut self) {
        self.owner.alive.store(false, Ordering::Release);
    }
}
pub struct WorktreeHandle {
    core: Weak<Core>,
    path: PathBuf,
    common: PathBuf,
    directory: Arc<File>,
    authority: Arc<dyn WorktreeAuthority>,
}
impl WorktreeHandle {
    pub fn canonical_path(&self) -> &Path {
        &self.path
    }

    pub fn common_repository_path(&self) -> &Path {
        &self.common
    }

    pub(crate) fn directory(&self) -> Arc<File> {
        Arc::clone(&self.directory)
    }
    pub(crate) fn advisory_directory(&self) -> Option<&File> {
        self.authority.advisory_directory()
    }
}

struct Entry {
    id: LeaseId,
    owner: Arc<Owner>,
    task: String,
    fence: u64,
    deadline: Duration,
    status: LeaseStatus,
    common: PathBuf,
    directory: Arc<File>,
    _cleanup_lock: File,
    authority: Arc<dyn WorktreeAuthority>,
}
struct State {
    repository_mutations: HashMap<PathBuf, usize>,
    entries: HashMap<PathBuf, Entry>,
    next_fence: u64,
    last_time: Duration,
}
struct Core {
    state: Mutex<State>,
    capacity: usize,
    clock: Arc<dyn LeaseClock>,
}
pub struct LeaseService {
    core: Arc<Core>,
    #[cfg(feature = "test-support")]
    advisory_attempt: Mutex<Option<TestObserver>>,
    #[cfg(feature = "test-support")]
    worker_thread_start: Mutex<Option<TestObserver>>,
    #[cfg(feature = "test-support")]
    contained_before_start: Mutex<Option<TestObserver>>,
    #[cfg(feature = "test-support")]
    contained_after_start_check: Mutex<Option<TestObserver>>,
    #[cfg(feature = "test-support")]
    process_after_spawn: Mutex<Option<ProcessSpawnObserver>>,
    #[cfg(feature = "test-support")]
    advisory_publication: Mutex<Option<AdvisoryPublicationObserver>>,
}

#[cfg(feature = "test-support")]
type TestObserver = Arc<dyn Fn() + Send + Sync>;
#[cfg(feature = "test-support")]
type ProcessSpawnObserver = Arc<dyn Fn(u32) + Send + Sync>;
#[cfg(feature = "test-support")]
type AdvisoryPublicationObserver =
    Arc<dyn Fn(crate::AdvisoryPublicationStep) -> std::io::Result<()> + Send + Sync>;

impl LeaseService {
    #[cfg(feature = "test-support")]
    pub fn observe_worker_thread_start(
        &self,
        observer: Arc<dyn Fn() + Send + Sync>,
    ) -> LeaseResult<()> {
        *self.worker_thread_start.lock().map_err(|_| LeaseError::InvalidInput)? = Some(observer);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn notify_worker_thread_start(&self) -> LeaseResult<()> {
        let observer =
            self.worker_thread_start.lock().map_err(|_| LeaseError::InvalidInput)?.clone();
        if let Some(observer) = observer {
            observer();
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn observe_contained_before_start(
        &self,
        observer: Arc<dyn Fn() + Send + Sync>,
    ) -> LeaseResult<()> {
        *self.contained_before_start.lock().map_err(|_| LeaseError::InvalidInput)? = Some(observer);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn notify_contained_before_start(&self) -> LeaseResult<()> {
        let observer =
            self.contained_before_start.lock().map_err(|_| LeaseError::InvalidInput)?.clone();
        if let Some(observer) = observer {
            observer();
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn observe_contained_after_start_check(
        &self,
        observer: Arc<dyn Fn() + Send + Sync>,
    ) -> LeaseResult<()> {
        *self.contained_after_start_check.lock().map_err(|_| LeaseError::InvalidInput)? =
            Some(observer);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn notify_contained_after_start_check(&self) -> LeaseResult<()> {
        let observer =
            self.contained_after_start_check.lock().map_err(|_| LeaseError::InvalidInput)?.clone();
        if let Some(observer) = observer {
            observer();
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn observe_process_after_spawn(
        &self,
        observer: Arc<dyn Fn(u32) + Send + Sync>,
    ) -> LeaseResult<()> {
        *self.process_after_spawn.lock().map_err(|_| LeaseError::InvalidInput)? = Some(observer);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn notify_process_after_spawn(&self, pid: u32) -> LeaseResult<()> {
        let observer =
            self.process_after_spawn.lock().map_err(|_| LeaseError::InvalidInput)?.clone();
        if let Some(observer) = observer {
            observer(pid);
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn observe_advisory_attempt(
        &self,
        observer: Arc<dyn Fn() + Send + Sync>,
    ) -> LeaseResult<()> {
        *self.advisory_attempt.lock().map_err(|_| LeaseError::InvalidInput)? = Some(observer);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn notify_advisory_attempt(&self) -> LeaseResult<()> {
        let observer = self.advisory_attempt.lock().map_err(|_| LeaseError::InvalidInput)?.clone();
        if let Some(observer) = observer {
            observer();
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub fn observe_advisory_publication(
        &self,
        observer: Arc<dyn Fn(crate::AdvisoryPublicationStep) -> std::io::Result<()> + Send + Sync>,
    ) -> LeaseResult<()> {
        *self.advisory_publication.lock().map_err(|_| LeaseError::InvalidInput)? = Some(observer);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn notify_advisory_publication(
        &self,
        step: crate::AdvisoryPublicationStep,
    ) -> std::io::Result<()> {
        let observer = self
            .advisory_publication
            .lock()
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::Other))?
            .clone();
        if let Some(observer) = observer {
            observer(step)?;
        }
        Ok(())
    }

    pub fn capacity(&self) -> usize {
        self.core.capacity
    }

    pub fn new(capacity: usize, clock: Arc<dyn LeaseClock>) -> LeaseResult<Self> {
        if capacity == 0 {
            return Err(LeaseError::InvalidInput);
        }
        let last_time = clock.now();
        Ok(Self {
            core: Arc::new(Core {
                state: Mutex::new(State {
                    repository_mutations: HashMap::new(),
                    entries: HashMap::new(),
                    next_fence: 0,
                    last_time,
                }),
                capacity,
                clock,
            }),
            #[cfg(feature = "test-support")]
            advisory_attempt: Mutex::new(None),
            #[cfg(feature = "test-support")]
            worker_thread_start: Mutex::new(None),
            #[cfg(feature = "test-support")]
            contained_before_start: Mutex::new(None),
            #[cfg(feature = "test-support")]
            contained_after_start_check: Mutex::new(None),
            #[cfg(feature = "test-support")]
            process_after_spawn: Mutex::new(None),
            #[cfg(feature = "test-support")]
            advisory_publication: Mutex::new(None),
        })
    }
    pub fn open_session(&self, owner: &str) -> LeaseResult<OwnerSession> {
        validate_label(owner)?;
        Ok(OwnerSession {
            core: Arc::downgrade(&self.core),
            owner: Arc::new(Owner {
                id: LeaseId::create()?,
                label: owner.to_owned(),
                alive: AtomicBool::new(true),
            }),
        })
    }
    pub fn register_worktree(
        &self,
        authority: Arc<dyn WorktreeAuthority>,
    ) -> LeaseResult<WorktreeHandle> {
        let path = authority.canonical_path();
        let common = authority.common_repository_path();
        validate_absolute_path(common)?;
        validate_absolute_path(path)?;
        let directory = match authority.inspected_directory() {
            Some(inspected) => {
                Arc::new(inspected.try_clone().map_err(|_| LeaseError::AuthorityRefused)?)
            }
            None => Arc::new(open_directory(path)?),
        };
        authority.validate()?;
        authority.validate_directory(&directory)?;
        let metadata = directory.metadata().map_err(|_| LeaseError::AuthorityRefused)?;
        if !metadata.is_dir() {
            return Err(LeaseError::AuthorityRefused);
        }
        Ok(WorktreeHandle {
            core: Arc::downgrade(&self.core),
            path: path.to_path_buf(),
            common: common.to_path_buf(),
            directory,
            authority,
        })
    }
    pub fn acquire(
        &self,
        owner: &OwnerSession,
        worktree: &WorktreeHandle,
        task_id: &str,
        ttl: Duration,
    ) -> LeaseResult<WorkerLease> {
        validate_label(task_id)?;
        duration(ttl)?;
        same_core(&self.core, &owner.core)?;
        same_core(&self.core, &worktree.core)?;
        if !owner.owner.alive.load(Ordering::Acquire) {
            return Err(LeaseError::Fenced);
        }
        validate_authority(&worktree.authority, &worktree.path, &worktree.common)?;
        let cleanup_lock = open_directory(&worktree.path)?;
        worktree.authority.validate_directory(&cleanup_lock)?;
        let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        if state.repository_mutations.contains_key(&worktree.common) {
            return Err(LeaseError::Occupied);
        }
        if let Some(entry) = state.entries.get(&worktree.path) {
            return Err(LeaseError::OccupiedByAgent {
                worktree: worktree.path.clone(),
                owner: entry.owner.label.clone(),
                task_id: entry.task.clone(),
            });
        }
        if state.entries.len() >= self.core.capacity {
            return Err(LeaseError::Capacity);
        }
        match flock(&cleanup_lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(Errno::WOULDBLOCK) => return Err(LeaseError::Occupied),
            Err(_) => return Err(LeaseError::StateUnavailable),
        }
        let locked = cleanup_lock.metadata().map_err(|_| LeaseError::AuthorityRefused)?;
        let current =
            std::fs::metadata(&worktree.path).map_err(|_| LeaseError::AuthorityRefused)?;
        if locked.dev() != current.dev() || locked.ino() != current.ino() {
            return Err(LeaseError::AuthorityRefused);
        }
        let now = refresh(&self.core, &mut state)?;
        let deadline = now.checked_add(ttl).ok_or(LeaseError::InvalidClock)?;
        let fence = state.next_fence.checked_add(1).ok_or(LeaseError::GenerationExhausted)?;
        let id = LeaseId::create()?;
        state.next_fence = fence;
        state.entries.insert(
            worktree.path.clone(),
            Entry {
                id,
                owner: Arc::clone(&owner.owner),
                task: task_id.to_owned(),
                fence,
                deadline,
                status: LeaseStatus::Active,
                common: worktree.common.clone(),
                directory: Arc::clone(&worktree.directory),
                _cleanup_lock: cleanup_lock,
                authority: Arc::clone(&worktree.authority),
            },
        );
        Ok(WorkerLease {
            reservation: Arc::new(Reservation {
                core: Arc::clone(&self.core),
                path: worktree.path.clone(),
                id,
                fence,
                owner: owner.owner.id,
                quarantined: AtomicBool::new(false),
                shutdown_quarantined: AtomicBool::new(false),
            }),
        })
    }
    pub fn reserve_repository(
        &self,
        worktree: &WorktreeHandle,
    ) -> LeaseResult<RepositoryMutationPermit> {
        self.reserve_repository_excluding(worktree, None)
    }
    pub fn reserve_repository_for_cleanup(
        &self,
        worktree: &WorktreeHandle,
        cleanup_path: &Path,
    ) -> LeaseResult<RepositoryMutationPermit> {
        self.reserve_repository_excluding(worktree, Some(cleanup_path))
    }
    fn reserve_repository_excluding(
        &self,
        worktree: &WorktreeHandle,
        cleanup_path: Option<&Path>,
    ) -> LeaseResult<RepositoryMutationPermit> {
        same_core(&self.core, &worktree.core)?;
        validate_authority(&worktree.authority, &worktree.path, &worktree.common)?;
        let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        refresh(&self.core, &mut state)?;
        if let Some((path, entry)) = state.entries.iter().find(|(path, entry)| {
            entry.common == worktree.common
                && cleanup_path.is_none_or(|cleanup_path| path.as_path() == cleanup_path)
        }) {
            return Err(LeaseError::OccupiedByAgent {
                worktree: path.clone(),
                owner: entry.owner.label.clone(),
                task_id: entry.task.clone(),
            });
        }
        let count = state.repository_mutations.entry(worktree.common.clone()).or_insert(0);
        *count = count.checked_add(1).ok_or(LeaseError::GenerationExhausted)?;
        Ok(RepositoryMutationPermit {
            core: Arc::clone(&self.core),
            common: worktree.common.clone(),
            path: worktree.path.clone(),
            authority: Arc::clone(&worktree.authority),
        })
    }
    pub fn snapshot(&self) -> LeaseResult<Vec<LeaseSnapshot>> {
        let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        let now = refresh(&self.core, &mut state)?;
        let mut result = state
            .entries
            .iter()
            .map(|(path, entry)| LeaseSnapshot {
                lease_id: entry.id,
                worktree_path: path.clone(),
                common: entry.common.clone(),
                owner: entry.owner.label.clone(),
                task_id: entry.task.clone(),
                fence: entry.fence,
                remaining: entry.deadline.saturating_sub(now),
                status: entry.status,
            })
            .collect::<Vec<_>>();
        result.sort_by(|left, right| left.worktree_path.cmp(&right.worktree_path));
        Ok(result)
    }
    pub fn break_lease(&self, id: LeaseId) -> LeaseResult<()> {
        let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        refresh(&self.core, &mut state)?;
        let entry =
            state.entries.values_mut().find(|entry| entry.id == id).ok_or(LeaseError::NotFound)?;
        entry.status = LeaseStatus::Broken;
        Ok(())
    }
}

fn open_directory(path: &Path) -> LeaseResult<File> {
    let mut directory = File::from(
        open(Path::new("/"), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| LeaseError::AuthorityRefused)?,
    );
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, DIRECTORY_FLAGS, Mode::empty())
                        .map_err(|_| LeaseError::AuthorityRefused)?,
                );
            }
            _ => return Err(LeaseError::AuthorityRefused),
        }
    }
    Ok(directory)
}

struct Reservation {
    core: Arc<Core>,
    path: PathBuf,
    id: LeaseId,
    fence: u64,
    owner: LeaseId,
    quarantined: AtomicBool,
    shutdown_quarantined: AtomicBool,
}
impl Reservation {
    fn current<'a>(&self, state: &'a mut State) -> LeaseResult<&'a mut Entry> {
        let entry = state.entries.get_mut(&self.path).ok_or(LeaseError::Fenced)?;
        if entry.id != self.id || entry.fence != self.fence || entry.owner.id != self.owner {
            return Err(LeaseError::Fenced);
        }
        Ok(entry)
    }
    fn validate(&self) -> LeaseResult<()> {
        self.validate_with(|authority, path, common, _directory| {
            validate_authority(authority, path, common)
        })
    }
    fn validated_directory(&self) -> LeaseResult<Arc<File>> {
        self.validate_with(|authority, path, common, directory| {
            validate_authority(authority, path, common)?;
            authority.validate_directory(directory)?;
            Ok(Arc::clone(directory))
        })
    }
    fn validate_with<T>(
        &self,
        validate: impl FnOnce(&Arc<dyn WorktreeAuthority>, &Path, &Path, &Arc<File>) -> LeaseResult<T>,
    ) -> LeaseResult<T> {
        let (authority, common, directory) = {
            let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
            refresh(&self.core, &mut state)?;
            let entry = self.current(&mut state)?;
            if entry.status != LeaseStatus::Active {
                return Err(LeaseError::Fenced);
            }
            (Arc::clone(&entry.authority), entry.common.clone(), Arc::clone(&entry.directory))
        };
        let result = validate(&authority, &self.path, &common, &directory)?;
        let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        refresh(&self.core, &mut state)?;
        if self.current(&mut state)?.status != LeaseStatus::Active {
            return Err(LeaseError::Fenced);
        }
        Ok(result)
    }
    fn cleanup(&self) -> LeaseResult<ReservationCleanup> {
        let mut state = self.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        match self.current(&mut state) {
            Ok(_)
                if self.quarantined.load(Ordering::Acquire)
                    || self.shutdown_quarantined.load(Ordering::Acquire) =>
            {
                Ok(ReservationCleanup::Quarantined)
            }
            Ok(_) => {
                state.entries.remove(&self.path);
                Ok(ReservationCleanup::Released)
            }
            Err(LeaseError::Fenced) => Ok(ReservationCleanup::Fenced),
            Err(error) => Err(error),
        }
    }
}
enum ReservationCleanup {
    Released,
    Fenced,
    Quarantined,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        match self.cleanup() {
            Ok(ReservationCleanup::Released)
            | Ok(ReservationCleanup::Fenced)
            | Ok(ReservationCleanup::Quarantined) => {}
            Err(error) => eprintln!("gitvane-agent-lease cleanup: {error}"),
        }
    }
}

pub struct WorkerLease {
    reservation: Arc<Reservation>,
}
impl WorkerLease {
    pub(crate) fn quarantine(&self) -> LeaseResult<()> {
        let mut state =
            self.reservation.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        self.reservation.current(&mut state)?.status = LeaseStatus::Quarantined;
        self.reservation.quarantined.store(true, Ordering::Release);
        Ok(())
    }
    pub(crate) fn quarantine_for_shutdown(&self) -> LeaseResult<()> {
        let mut state =
            self.reservation.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        self.reservation.current(&mut state)?.status = LeaseStatus::Quarantined;
        self.reservation.shutdown_quarantined.store(true, Ordering::Release);
        Ok(())
    }
    pub(crate) fn finish_shutdown_quarantine(&self) {
        self.reservation.shutdown_quarantined.store(false, Ordering::Release);
    }
    pub(crate) fn quarantined(&self) -> bool {
        self.reservation.quarantined.load(Ordering::Acquire)
            || self.reservation.shutdown_quarantined.load(Ordering::Acquire)
    }
    pub fn id(&self) -> LeaseId {
        self.reservation.id
    }
    pub fn fence(&self) -> u64 {
        self.reservation.fence
    }
    pub fn heartbeat(&self, ttl: Duration) -> LeaseResult<()> {
        duration(ttl)?;
        self.reservation.validate()?;
        let mut state =
            self.reservation.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        refresh(&self.reservation.core, &mut state)?;
        if self.reservation.current(&mut state)?.status != LeaseStatus::Active {
            return Err(LeaseError::Fenced);
        }
        let deadline = state.last_time.checked_add(ttl).ok_or(LeaseError::InvalidClock)?;
        self.reservation.current(&mut state)?.deadline = deadline;
        Ok(())
    }
    pub fn checkpoint(&self) -> LeaseResult<()> {
        self.reservation.validate()
    }
    pub fn cancellation_requested(&self) -> LeaseResult<bool> {
        match self.checkpoint() {
            Ok(()) => Ok(false),
            Err(LeaseError::Fenced | LeaseError::AuthorityRefused) => Ok(true),
            Err(error) => Err(error),
        }
    }
    pub fn begin_mutation(&self) -> LeaseResult<MutationPermit> {
        self.reservation.validate()?;
        let mut state =
            self.reservation.core.state.lock().map_err(|_| LeaseError::StateUnavailable)?;
        refresh(&self.reservation.core, &mut state)?;
        if self.reservation.current(&mut state)?.status != LeaseStatus::Active {
            return Err(LeaseError::Fenced);
        }
        Ok(MutationPermit { reservation: Arc::clone(&self.reservation) })
    }
}
impl Drop for WorkerLease {
    fn drop(&mut self) {
        let mut state = match self.reservation.core.state.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        match self.reservation.current(&mut state) {
            Ok(entry) if entry.status == LeaseStatus::Active => {
                entry.status = LeaseStatus::Draining;
            }
            Ok(_) | Err(LeaseError::Fenced) => {}
            Err(error) => eprintln!("gitvane-agent-lease drop: {error}"),
        }
    }
}
pub struct MutationPermit {
    reservation: Arc<Reservation>,
}
impl MutationPermit {
    pub fn fence(&self) -> u64 {
        self.reservation.fence
    }
    pub fn checkpoint(&self) -> LeaseResult<()> {
        self.reservation.validate()
    }
    pub(crate) fn validated_directory(&self) -> LeaseResult<Arc<File>> {
        self.reservation.validated_directory()
    }
}

fn refresh(core: &Core, state: &mut State) -> LeaseResult<Duration> {
    let now = core.clock.now();
    if now < state.last_time {
        return Err(LeaseError::InvalidClock);
    }
    state.last_time = now;
    for entry in state.entries.values_mut() {
        if entry.status == LeaseStatus::Active {
            if !entry.owner.alive.load(Ordering::Acquire) {
                entry.status = LeaseStatus::OwnerClosed;
            } else if now >= entry.deadline {
                entry.status = LeaseStatus::Expired;
            }
        }
    }
    Ok(now)
}
fn validate_authority(
    authority: &Arc<dyn WorktreeAuthority>,
    path: &Path,
    common: &Path,
) -> LeaseResult<()> {
    authority.validate()?;
    if authority.canonical_path() != path || authority.common_repository_path() != common {
        return Err(LeaseError::AuthorityRefused);
    }
    Ok(())
}
fn same_core(core: &Arc<Core>, candidate: &Weak<Core>) -> LeaseResult<()> {
    match candidate.upgrade() {
        Some(candidate) if Arc::ptr_eq(core, &candidate) => Ok(()),
        _ => Err(LeaseError::ForeignOwner),
    }
}
fn duration(ttl: Duration) -> LeaseResult<()> {
    if ttl.is_zero() || ttl > MAX_LEASE_DURATION {
        return Err(LeaseError::InvalidInput);
    }
    Ok(())
}

pub struct RepositoryMutationPermit {
    core: Arc<Core>,
    common: PathBuf,
    path: PathBuf,
    authority: Arc<dyn WorktreeAuthority>,
}
impl fmt::Debug for RepositoryMutationPermit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RepositoryMutationPermit")
            .field("common", &self.common)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}
impl RepositoryMutationPermit {
    pub fn checkpoint(&self) -> LeaseResult<()> {
        self.authority.validate()?;
        if self.authority.canonical_path() != self.path
            || self.authority.common_repository_path() != self.common
        {
            return Err(LeaseError::AuthorityRefused);
        }
        Ok(())
    }
}
impl Drop for RepositoryMutationPermit {
    fn drop(&mut self) {
        let mut state = match self.core.state.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        match state.repository_mutations.get_mut(&self.common) {
            Some(count) if *count > 1 => *count -= 1,
            Some(_) => {
                state.repository_mutations.remove(&self.common);
            }
            None => eprintln!("gitvane-repository-permit cleanup: missing reservation"),
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/leases.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/private/lease_id.rs"]
mod lease_id_tests;

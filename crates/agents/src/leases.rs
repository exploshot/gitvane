use crate::lease_validation::{validate_absolute_path, validate_label};
use crate::process::process_start_time;
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open, openat};
use rustix::io::Errno;
use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use std::collections::HashMap;
use std::fmt;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;
use store::lease_ledger::{
    LEDGER_ID_BYTES, LeaseLedger, LeaseLedgerStore, LedgerHold, LedgerLease, LedgerLeaseState,
    LedgerProcess,
};

const ID_BYTES: usize = LEDGER_ID_BYTES;
const MAX_LEASE_DURATION: Duration = Duration::from_secs(3600);
const MAX_LEDGER_ATTEMPTS: usize = 64;
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

pub use shared_errors::{LeaseError, LeaseResult};

#[derive(Clone, Copy, Debug)]
pub enum RepositoryReservation<'a> {
    Shared,
    Cleanup(&'a Path),
    Targeted(&'a Path),
    Exclusive,
}

pub trait LeaseClock: Send + Sync {
    fn now(&self) -> LeaseResult<Duration>;
}
#[derive(Default)]
pub struct SystemLeaseClock;
impl LeaseClock for SystemLeaseClock {
    fn now(&self) -> LeaseResult<Duration> {
        let time = clock_gettime(ClockId::Monotonic);
        let seconds = u64::try_from(time.tv_sec).map_err(|_| LeaseError::InvalidClock)?;
        let nanos = u64::try_from(time.tv_nsec).map_err(|_| LeaseError::InvalidClock)?;
        Duration::from_secs(seconds)
            .checked_add(Duration::from_nanos(nanos))
            .ok_or(LeaseError::InvalidClock)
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
        if let Some(core) = self.core.upgrade()
            && let Err(error) = core.close_owner(&self.owner)
        {
            eprintln!("gitvane-agent-lease owner close: {error}");
        }
    }
}
pub struct WorktreeHandle {
    core: Weak<Core>,
    path: PathBuf,
    common: PathBuf,
    directory: Arc<File>,
    authority: Arc<dyn WorktreeAuthority>,
    ledger: Arc<LeaseLedgerStore>,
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

type CachedLedger = (PathBuf, Arc<LeaseLedgerStore>);

struct Core {
    capacity: usize,
    clock: Arc<dyn LeaseClock>,
    last: AtomicU64,
    clock_gate: Mutex<()>,
    process: LedgerProcess,
    ledgers: Mutex<HashMap<PathBuf, Arc<LeaseLedgerStore>>>,
    admitted: Mutex<usize>,
    retained: Mutex<Vec<DirectoryLock>>,
}
impl Core {
    fn now(&self) -> LeaseResult<u64> {
        let _gate = self.clock_gate.lock().map_err(|_| LeaseError::StateUnavailable)?;
        let now = nanos(self.clock.now()?)?;
        if self.last.fetch_max(now, Ordering::AcqRel) > now {
            return Err(LeaseError::InvalidClock);
        }
        Ok(now)
    }
    fn ledger(&self, common: &Path) -> LeaseResult<Arc<LeaseLedgerStore>> {
        let mut ledgers = self.ledgers.lock().map_err(|_| LeaseError::StateUnavailable)?;
        if let Some(ledger) = ledgers.get(common) {
            return Ok(Arc::clone(ledger));
        }
        let ledger = LeaseLedgerStore::open(common).map_err(unavailable)?;
        ledgers.insert(common.to_path_buf(), Arc::clone(&ledger));
        Ok(ledger)
    }
    fn cached_ledgers(&self) -> LeaseResult<Vec<CachedLedger>> {
        let ledgers = self.ledgers.lock().map_err(|_| LeaseError::StateUnavailable)?;
        Ok(ledgers.iter().map(|(common, ledger)| (common.clone(), Arc::clone(ledger))).collect())
    }
    fn holder_live(&self, holder: &LedgerProcess) -> LeaseResult<bool> {
        if *holder == self.process {
            return Ok(true);
        }
        let start = process_start_time(holder.pid).map_err(|_| LeaseError::StateUnavailable)?;
        Ok(start == Some(holder.start_time))
    }
    fn retain_live<T>(
        &self,
        records: &mut Vec<T>,
        holder: impl Fn(&T) -> &LedgerProcess,
    ) -> LeaseResult<()> {
        let mut live = Vec::with_capacity(records.len());
        for record in records.drain(..) {
            if self.holder_live(holder(&record))? {
                live.push(record);
            }
        }
        *records = live;
        Ok(())
    }
    fn transact<T>(
        &self,
        store: &LeaseLedgerStore,
        mut change: impl FnMut(&mut LeaseLedger) -> LeaseResult<T>,
    ) -> LeaseResult<T> {
        for _ in 0..MAX_LEDGER_ATTEMPTS {
            let record = store.read().map_err(unavailable)?;
            let mut ledger = record.value.clone();
            self.retain_live(&mut ledger.leases, |lease| &lease.holder)?;
            self.retain_live(&mut ledger.holds, |hold| &hold.holder)?;
            let result = change(&mut ledger)?;
            if ledger == record.value {
                return Ok(result);
            }
            match store.write(record.version, &ledger) {
                Ok(_) => return Ok(result),
                Err(Error::StoreWriteConflict { .. }) => {}
                Err(error) => return Err(unavailable(error)),
            }
        }
        Err(LeaseError::StateUnavailable)
    }
    fn status(&self, lease: &LedgerLease, now: u64) -> LeaseResult<LeaseStatus> {
        Ok(match lease.state {
            LedgerLeaseState::Active if !self.holder_live(&lease.holder)? => {
                LeaseStatus::OwnerClosed
            }
            LedgerLeaseState::Active if now >= lease.deadline_nanos => LeaseStatus::Expired,
            LedgerLeaseState::Active => LeaseStatus::Active,
            LedgerLeaseState::Broken => LeaseStatus::Broken,
            LedgerLeaseState::OwnerClosed => LeaseStatus::OwnerClosed,
            LedgerLeaseState::Draining => LeaseStatus::Draining,
            LedgerLeaseState::Quarantined => LeaseStatus::Quarantined,
        })
    }
    fn close_owner(&self, owner: &Owner) -> LeaseResult<()> {
        for (_, ledger) in self.cached_ledgers()? {
            self.transact(&ledger, |ledger| {
                ledger
                    .leases
                    .iter_mut()
                    .filter(|lease| {
                        lease.owner_id == owner.id.0 && lease.state == LedgerLeaseState::Active
                    })
                    .for_each(|lease| lease.state = LedgerLeaseState::OwnerClosed);
                Ok(())
            })?;
        }
        Ok(())
    }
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
        let last = nanos(clock.now()?)?;
        let pid = std::process::id();
        let start_time = process_start_time(pid)
            .map_err(|_| LeaseError::StateUnavailable)?
            .ok_or(LeaseError::StateUnavailable)?;
        Ok(Self {
            core: Arc::new(Core {
                capacity,
                clock,
                last: AtomicU64::new(last),
                clock_gate: Mutex::new(()),
                process: LedgerProcess { pid, start_time },
                ledgers: Mutex::new(HashMap::new()),
                admitted: Mutex::new(0),
                retained: Mutex::new(Vec::new()),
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
        let ledger = self.core.ledger(common)?;
        Ok(WorktreeHandle {
            core: Arc::downgrade(&self.core),
            path: path.to_path_buf(),
            common: common.to_path_buf(),
            directory,
            authority,
            ledger,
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
        let ttl = duration(ttl)?;
        same_core(&self.core, &owner.core)?;
        same_core(&self.core, &worktree.core)?;
        if !owner.owner.alive.load(Ordering::Acquire) {
            return Err(LeaseError::Fenced);
        }
        validate_authority(&worktree.authority, &worktree.path, &worktree.common)?;
        let cleanup_lock = open_directory(&worktree.path)?;
        worktree.authority.validate_directory(&cleanup_lock)?;
        let mut admitted = self.core.admitted.lock().map_err(|_| LeaseError::StateUnavailable)?;
        match flock(&cleanup_lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(Errno::WOULDBLOCK) => return Err(occupant(&worktree.ledger, &worktree.path)),
            Err(_) => return Err(LeaseError::StateUnavailable),
        }
        let cleanup_lock = DirectoryLock(cleanup_lock);
        let locked = cleanup_lock.0.metadata().map_err(|_| LeaseError::AuthorityRefused)?;
        let current =
            std::fs::metadata(&worktree.path).map_err(|_| LeaseError::AuthorityRefused)?;
        if locked.dev() != current.dev() || locked.ino() != current.ino() {
            return Err(LeaseError::AuthorityRefused);
        }
        let now = self.core.now()?;
        let deadline_nanos = now.checked_add(ttl).ok_or(LeaseError::InvalidClock)?;
        let id = LeaseId::create()?;
        let full = *admitted >= self.core.capacity;
        let fence = self.core.transact(&worktree.ledger, |ledger| {
            if !ledger.holds.is_empty() {
                return Err(LeaseError::Occupied);
            }
            if full {
                return Err(LeaseError::Capacity);
            }
            ledger.leases.retain(|lease| lease.worktree != worktree.path);
            let fence = ledger.fence.checked_add(1).ok_or(LeaseError::GenerationExhausted)?;
            ledger.fence = fence;
            ledger.leases.push(LedgerLease {
                id: id.0,
                worktree: worktree.path.clone(),
                owner_id: owner.owner.id.0,
                owner: owner.owner.label.clone(),
                task: task_id.to_owned(),
                fence,
                deadline_nanos,
                state: LedgerLeaseState::Active,
                holder: self.core.process,
            });
            Ok(fence)
        })?;
        *admitted = admitted.checked_add(1).ok_or(LeaseError::GenerationExhausted)?;
        Ok(WorkerLease {
            reservation: Arc::new(Reservation {
                core: Arc::clone(&self.core),
                ledger: Arc::clone(&worktree.ledger),
                path: worktree.path.clone(),
                common: worktree.common.clone(),
                id,
                fence,
                owner: Arc::clone(&owner.owner),
                directory: Arc::clone(&worktree.directory),
                authority: Arc::clone(&worktree.authority),
                cleanup_lock: Some(cleanup_lock),
                quarantined: AtomicBool::new(false),
                shutdown_quarantined: AtomicBool::new(false),
            }),
        })
    }
    pub fn reserve_repository(
        &self,
        worktree: &WorktreeHandle,
    ) -> LeaseResult<RepositoryMutationPermit> {
        self.reserve_repository_with(worktree, RepositoryReservation::Shared)
    }
    pub fn reserve_repository_for_cleanup(
        &self,
        worktree: &WorktreeHandle,
        cleanup_path: &Path,
    ) -> LeaseResult<RepositoryMutationPermit> {
        self.reserve_repository_with(worktree, RepositoryReservation::Cleanup(cleanup_path))
    }
    pub fn reserve_repository_with(
        &self,
        worktree: &WorktreeHandle,
        reservation: RepositoryReservation<'_>,
    ) -> LeaseResult<RepositoryMutationPermit> {
        same_core(&self.core, &worktree.core)?;
        validate_authority(&worktree.authority, &worktree.path, &worktree.common)?;
        self.core.now()?;
        let id = LeaseId::create()?;
        let run_worktrees = worktree.common.join(git_engine::AGENT_WORKTREE_DIRECTORY);
        self.core.transact(&worktree.ledger, |ledger| {
            if let Some(lease) = ledger.leases.iter().find(|lease| {
                let outside_runs =
                    lease.worktree == worktree.path || !lease.worktree.starts_with(&run_worktrees);
                match reservation {
                    RepositoryReservation::Shared => outside_runs,
                    RepositoryReservation::Cleanup(path) => lease.worktree == path,
                    RepositoryReservation::Targeted(path) => lease.worktree.starts_with(path),
                    RepositoryReservation::Exclusive => true,
                }
            }) {
                return Err(occupied_by(lease));
            }
            ledger.holds.push(LedgerHold { id: id.0, holder: self.core.process });
            Ok(())
        })?;
        Ok(RepositoryMutationPermit {
            core: Arc::clone(&self.core),
            ledger: Arc::clone(&worktree.ledger),
            id,
            common: worktree.common.clone(),
            path: worktree.path.clone(),
            authority: Arc::clone(&worktree.authority),
        })
    }
    pub fn snapshot(&self) -> LeaseResult<Vec<LeaseSnapshot>> {
        let now = self.core.now()?;
        let mut result = Vec::new();
        for (common, ledger) in self.core.cached_ledgers()? {
            for lease in ledger.read().map_err(unavailable)?.value.leases {
                result.push(LeaseSnapshot {
                    lease_id: LeaseId(lease.id),
                    status: self.core.status(&lease, now)?,
                    remaining: Duration::from_nanos(lease.deadline_nanos.saturating_sub(now)),
                    worktree_path: lease.worktree,
                    common: common.clone(),
                    owner: lease.owner,
                    task_id: lease.task,
                    fence: lease.fence,
                });
            }
        }
        result.sort_by(|left, right| left.worktree_path.cmp(&right.worktree_path));
        Ok(result)
    }
    pub fn break_lease(&self, id: LeaseId) -> LeaseResult<()> {
        self.core.now()?;
        for (_, ledger) in self.core.cached_ledgers()? {
            let broken = self.core.transact(&ledger, |ledger| {
                match ledger.leases.iter_mut().find(|lease| lease.id == id.0) {
                    Some(lease) => {
                        lease.state = LedgerLeaseState::Broken;
                        Ok(true)
                    }
                    None => Ok(false),
                }
            })?;
            if broken {
                return Ok(());
            }
        }
        Err(LeaseError::NotFound)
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

fn nanos(time: Duration) -> LeaseResult<u64> {
    u64::try_from(time.as_nanos()).map_err(|_| LeaseError::InvalidClock)
}
fn unavailable(_: Error) -> LeaseError {
    LeaseError::StateUnavailable
}
fn occupied_by(lease: &LedgerLease) -> LeaseError {
    LeaseError::OccupiedByAgent {
        worktree: lease.worktree.clone(),
        owner: lease.owner.clone(),
        task_id: lease.task.clone(),
    }
}
fn occupant(ledger: &LeaseLedgerStore, path: &Path) -> LeaseError {
    match ledger.read() {
        Ok(record) => match record.value.leases.iter().find(|lease| lease.worktree == path) {
            Some(lease) => occupied_by(lease),
            None => LeaseError::Occupied,
        },
        Err(_) => LeaseError::StateUnavailable,
    }
}

// see NGG-4252
struct DirectoryLock(File);
impl Drop for DirectoryLock {
    fn drop(&mut self) {
        if let Err(error) = flock(&self.0, FlockOperation::Unlock) {
            eprintln!("gitvane-agent-lease unlock: {error}");
        }
    }
}

struct Reservation {
    core: Arc<Core>,
    ledger: Arc<LeaseLedgerStore>,
    path: PathBuf,
    common: PathBuf,
    id: LeaseId,
    fence: u64,
    owner: Arc<Owner>,
    directory: Arc<File>,
    authority: Arc<dyn WorktreeAuthority>,
    cleanup_lock: Option<DirectoryLock>,
    quarantined: AtomicBool,
    shutdown_quarantined: AtomicBool,
}
impl Reservation {
    fn is_current(&self, lease: &LedgerLease) -> bool {
        lease.worktree == self.path
            && lease.id == self.id.0
            && lease.fence == self.fence
            && lease.owner_id == self.owner.id.0
    }
    fn active(&self, lease: &LedgerLease, now: u64) -> bool {
        lease.state == LedgerLeaseState::Active
            && now < lease.deadline_nanos
            && self.owner.alive.load(Ordering::Acquire)
    }
    fn ensure_active(&self) -> LeaseResult<()> {
        let now = self.core.now()?;
        let ledger = self.ledger.read().map_err(unavailable)?.value;
        let lease =
            ledger.leases.iter().find(|lease| self.is_current(lease)).ok_or(LeaseError::Fenced)?;
        if !self.active(lease, now) {
            return Err(LeaseError::Fenced);
        }
        Ok(())
    }
    fn update<T>(
        &self,
        mut change: impl FnMut(&mut LedgerLease) -> LeaseResult<T>,
    ) -> LeaseResult<T> {
        self.core.transact(&self.ledger, |ledger| {
            let lease = ledger
                .leases
                .iter_mut()
                .find(|lease| self.is_current(lease))
                .ok_or(LeaseError::Fenced)?;
            change(lease)
        })
    }
    fn validate(&self) -> LeaseResult<()> {
        self.validate_with(|| validate_authority(&self.authority, &self.path, &self.common))
    }
    fn validated_directory(&self) -> LeaseResult<Arc<File>> {
        self.validate_with(|| {
            validate_authority(&self.authority, &self.path, &self.common)?;
            self.authority.validate_directory(&self.directory)?;
            Ok(Arc::clone(&self.directory))
        })
    }
    fn validate_with<T>(&self, validate: impl FnOnce() -> LeaseResult<T>) -> LeaseResult<T> {
        self.ensure_active()?;
        let result = validate()?;
        self.ensure_active()?;
        Ok(result)
    }
    fn quarantine(&self, flag: &AtomicBool) -> LeaseResult<()> {
        self.update(|lease| {
            lease.state = LedgerLeaseState::Quarantined;
            Ok(())
        })?;
        flag.store(true, Ordering::Release);
        Ok(())
    }
    fn retain(&self, lock: Option<DirectoryLock>) -> LeaseResult<()> {
        let mut retained = self.core.retained.lock().map_err(|_| LeaseError::StateUnavailable)?;
        retained.extend(lock);
        Ok(())
    }
    fn release(&self, cleanup_lock: Option<DirectoryLock>) -> LeaseResult<()> {
        let mut admitted = self.core.admitted.lock().map_err(|_| LeaseError::StateUnavailable)?;
        let result = self.core.transact(&self.ledger, |ledger| {
            ledger.leases.retain(|lease| !self.is_current(lease));
            Ok(())
        });
        drop(cleanup_lock);
        *admitted = admitted.checked_sub(1).ok_or(LeaseError::StateUnavailable)?;
        result
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let outcome = if self.quarantined.load(Ordering::Acquire)
            || self.shutdown_quarantined.load(Ordering::Acquire)
        {
            let lock = self.cleanup_lock.take();
            self.retain(lock)
        } else {
            let lock = self.cleanup_lock.take();
            self.release(lock)
        };
        if let Err(error) = outcome {
            eprintln!("gitvane-agent-lease cleanup: {error}");
        }
    }
}

pub struct WorkerLease {
    reservation: Arc<Reservation>,
}
impl WorkerLease {
    pub(crate) fn quarantine(&self) -> LeaseResult<()> {
        self.reservation.quarantine(&self.reservation.quarantined)
    }
    pub(crate) fn quarantine_for_shutdown(&self) -> LeaseResult<()> {
        self.reservation.quarantine(&self.reservation.shutdown_quarantined)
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
        let ttl = duration(ttl)?;
        self.reservation.validate()?;
        let now = self.reservation.core.now()?;
        let deadline = now.checked_add(ttl).ok_or(LeaseError::InvalidClock)?;
        self.reservation.update(|lease| {
            if !self.reservation.active(lease, now) {
                return Err(LeaseError::Fenced);
            }
            lease.deadline_nanos = deadline;
            Ok(())
        })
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
        self.reservation.ensure_active()?;
        Ok(MutationPermit { reservation: Arc::clone(&self.reservation) })
    }
}
impl Drop for WorkerLease {
    fn drop(&mut self) {
        let observed = self.reservation.core.last.load(Ordering::Acquire);
        let outcome = self.reservation.update(|lease| {
            if lease.state == LedgerLeaseState::Active && lease.deadline_nanos > observed {
                lease.state = LedgerLeaseState::Draining;
            }
            Ok(())
        });
        match outcome {
            Ok(()) | Err(LeaseError::Fenced) => {}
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
fn duration(ttl: Duration) -> LeaseResult<u64> {
    if ttl.is_zero() || ttl > MAX_LEASE_DURATION {
        return Err(LeaseError::InvalidInput);
    }
    nanos(ttl)
}

pub struct RepositoryMutationPermit {
    core: Arc<Core>,
    ledger: Arc<LeaseLedgerStore>,
    id: LeaseId,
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
        let outcome = self.core.transact(&self.ledger, |ledger| {
            ledger.holds.retain(|hold| hold.id != self.id.0);
            Ok(())
        });
        if let Err(error) = outcome {
            eprintln!("gitvane-repository-permit cleanup: {error}");
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/lease_id.rs"]
mod lease_id_tests;

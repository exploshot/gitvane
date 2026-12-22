use crate::ref_transaction::transaction;
mod storage;
mod usage_cache;

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    net::IpAddr,
    os::fd::OwnedFd,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use git2::{
    AutotagOption, Config, Direction, ErrorCode, FetchOptions, FetchPrune, ObjectType, Oid,
    RemoteRedirect, Repository, RepositoryInitOptions,
};
use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, flock, fstat, mkdirat, open, openat,
    statat, unlinkat,
};
use rustix::io::Errno;
use shared_errors::{
    Error, Result, ReviewRepositoryBudget as Budget, ReviewRepositoryRejection as Rejection,
};

use crate::{
    CredentialSource, RemoteIntent,
    ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    remotes::{RemoteSession, SshContext, download_and_disconnect},
};

pub const MAX_HOST_BYTES: usize = 253;
pub const MAX_REMOTE_ID_BYTES: usize = 20;
pub const MAX_LOCATOR_BYTES: usize = 2048;
pub const MAX_LOCATOR_DEPTH: usize = 32;
pub const MAX_LOCATOR_SEGMENT_BYTES: usize = 255;
pub const MAX_REQUESTED_COMMITS: usize = 2;
pub const FETCH_DEPTH: i32 = 1;
pub const MAX_RANGE_COMMITS: usize = 1000;
pub const MAX_REF_FALLBACKS: usize = 1;
pub const MAX_FETCH_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_FETCH_OBJECTS: usize = 100_000;
pub const MAX_OBJECT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TREE_ENTRIES: usize = 100_000;
pub const MAX_TREE_DEPTH: usize = 64;
pub const MAX_SANDBOX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_SANDBOX_REPOSITORIES: usize = 32;
pub const MAX_ACTIVE_PREPARATIONS: usize = 2;
pub const FETCH_DEADLINE: Duration = Duration::from_secs(120);
const MAX_HOST_LABEL_BYTES: usize = 63;
const MIN_LOCATOR_DEPTH: usize = 2;
const MAX_DIRECTORY_ENTRIES: usize = 250_000;
const MAX_DIRECTORY_DEPTH: usize = 72;
const MAX_CONFIG_BYTES: u64 = 4096;
pub const MAX_ADVERTISED_REFS: usize = 100_000;
pub const MAX_REF_BYTES: usize = 1024;
pub const MAX_ADVERTISEMENT_BYTES: usize = 16 * 1024 * 1024;
const PAIR_REF_SEGMENTS: usize = 3;
const PACK_FILE_MODE: u32 = 0o600;
const PACK_THREADS: u32 = 1;
const MANAGED_FETCH_OPERATION: &str = "managed_review_fetch";
const MAX_VERIFIED_PACK_BYTES: usize = MAX_FETCH_BYTES;
const PACK_INSTALL_MARKER: &str = "gitvane-pack-install-incomplete";
const PACK_ROLLBACK_FAILURE: &str = "Managed review pack rollback failed";
const VERIFIED_PACK_DIRECTORY: &str = "verified-pack";
const PACK_NAME_PREFIX: &str = "pack-";
const PACK_EXTENSIONS: [&str; 2] = ["pack", "idx"];
const FILESYSTEM_BLOCK_BYTES: u64 = 512;
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const LOOSE_PREFIX_BYTES: usize = 2;
const PROVIDER_GITHUB: &str = "github";
const PROVIDER_GITLAB: &str = "gitlab";
const MAX_TRACKED_FLIGHTS: usize = 128;
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(25);
const ROOT_NAME: &str = "review-sandboxes-v1";
const STAGING_SUFFIX: &str = ".staging";
const PAIR_REF_PREFIX: &str = "refs/gitvane/review/";
const CURRENT_REF_PREFIX: &str = "refs/gitvane/review/current/";
const GITHUB_HEAD_PREFIX: &str = "refs/pull/";
const GITLAB_HEAD_PREFIX: &str = "refs/merge-requests/";
const HEAD_SUFFIX: &str = "/head";
const CONFIG_NAME: &str = "config";
const HTTPS_PREFIX: &str = "https://";
const PORT_SEPARATOR: char = ':';
const DEFAULT_HTTPS_PORT: u16 = 443;
const GIT_SUFFIX: &str = ".git";
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_MODE: Mode = Mode::RUSR.union(Mode::WUSR);
const DIRECTORY_MODE: Mode = Mode::RUSR.union(Mode::WUSR).union(Mode::XUSR);
const GROUP_OTHER_PERMISSIONS: rustix::fs::RawMode = 0o077;
const INITIAL_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n\tfilemode = true\n\tlogallrefupdates = false\n";
const GITLINK_MODE: i32 = 0o160000;
const EMPTY_REF_MESSAGE: &str = "";
const PIN_SIGNATURE_NAME: &str = "GitVane";
const PIN_SIGNATURE_EMAIL: &str = "managed-review@gitvane.invalid";
const _: () = assert!(MAX_ACTIVE_PREPARATIONS <= MAX_SANDBOX_REPOSITORIES);
const _: () = assert!(MAX_REQUESTED_COMMITS == 2);

fn refused(reason: Rejection) -> Error {
    Error::ReviewRepository { reason }
}
fn storage(_: impl std::fmt::Debug) -> Error {
    refused(Rejection::StorageUnavailable)
}
fn corrupt(_: impl std::fmt::Debug) -> Error {
    refused(Rejection::CorruptRepository)
}
fn budget(resource: Budget) -> Error {
    refused(Rejection::OverBudget { resource })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ManagedReviewKey {
    host: String,
    remote_id: String,
}
impl ManagedReviewKey {
    pub fn parse(host: &str, remote_id: &str) -> Result<Self> {
        validate_host(host)?;
        if remote_id.is_empty()
            || remote_id.len() > MAX_REMOTE_ID_BYTES
            || remote_id.starts_with('0')
            || !remote_id.bytes().all(|b| b.is_ascii_digit())
            || remote_id.parse::<u64>().is_err()
        {
            return Err(refused(Rejection::InvalidRemoteId));
        }
        Ok(Self { host: host.to_owned(), remote_id: remote_id.to_owned() })
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn remote_id(&self) -> &str {
        &self.remote_id
    }
}
fn validate_host(host: &str) -> Result<()> {
    if host.is_empty()
        || host.len() > MAX_HOST_BYTES
        || host.parse::<IpAddr>().is_ok()
        || !host.contains('.')
        || host.bytes().any(|b| b.is_ascii_uppercase())
        || !host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= MAX_HOST_LABEL_BYTES
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return Err(refused(Rejection::InvalidHost));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedReviewRemote {
    url: String,
    host: String,
}
impl ManagedReviewRemote {
    pub fn parse(url: &str, expected_host: &str) -> Result<Self> {
        validate_host(expected_host)?;
        if url.len() > MAX_LOCATOR_BYTES || !url.starts_with(HTTPS_PREFIX) {
            return Err(refused(Rejection::UnsafeTransport));
        }
        let remainder =
            url.strip_prefix(HTTPS_PREFIX).ok_or_else(|| refused(Rejection::UnsafeTransport))?;
        let (authority, path) =
            remainder.split_once('/').ok_or_else(|| refused(Rejection::InvalidLocator))?;
        let (host, port) = match authority.split_once(PORT_SEPARATOR) {
            Some((host, port)) => (
                host,
                Some(port.parse::<u16>().map_err(|_| refused(Rejection::UnsafeTransport))?)
                    .filter(|port| *port != DEFAULT_HTTPS_PORT),
            ),
            None => (authority, None),
        };
        if host != expected_host {
            return Err(refused(Rejection::OriginMismatch));
        }
        let parts: Vec<_> = path.split('/').collect();
        if !(MIN_LOCATOR_DEPTH..=MAX_LOCATOR_DEPTH).contains(&parts.len())
            || !path.ends_with(GIT_SUFFIX)
            || !parts.iter().all(|s| {
                !s.is_empty()
                    && s.len() <= MAX_LOCATOR_SEGMENT_BYTES
                    && *s != "."
                    && *s != ".."
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            })
        {
            return Err(refused(Rejection::InvalidLocator));
        }
        let authority = match port {
            Some(port) => format!("{host}{PORT_SEPARATOR}{port}"),
            None => host.to_owned(),
        };
        Ok(Self { url: format!("{HTTPS_PREFIX}{authority}/{path}"), host: host.to_owned() })
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn host(&self) -> &str {
        &self.host
    }
}

#[derive(Debug, Clone)]
pub struct ManagedReviewRequest {
    pub key: ManagedReviewKey,
    pub remote: ManagedReviewRemote,
    pub base: Oid,
    pub head: Oid,
    pub head_ref: String,
    pub range_commits: usize,
}
impl ManagedReviewRequest {
    fn fetch_depth(&self) -> Result<i32> {
        i32::try_from(self.range_commits)
            .map(|commits| commits.max(FETCH_DEPTH))
            .map_err(|_| budget(Budget::ObjectCount))
    }
    fn kind(&self) -> Result<&'static str> {
        if self.remote.host != self.key.host || self.base.is_zero() || self.head.is_zero() {
            return Err(refused(Rejection::IdentityMismatch));
        }
        if self.range_commits > MAX_RANGE_COMMITS {
            return Err(budget(Budget::ObjectCount));
        }
        let (kind, number) = if let Some(value) = self.head_ref.strip_prefix(GITHUB_HEAD_PREFIX) {
            (PROVIDER_GITHUB, value)
        } else if let Some(value) = self.head_ref.strip_prefix(GITLAB_HEAD_PREFIX) {
            (PROVIDER_GITLAB, value)
        } else {
            return Err(refused(Rejection::InvalidLocator));
        };
        let number =
            number.strip_suffix(HEAD_SUFFIX).ok_or_else(|| refused(Rejection::InvalidLocator))?;
        ManagedReviewKey::parse(self.key.host(), number)?;
        Ok(kind)
    }
    fn config(&self) -> Result<String> {
        Ok(format!(
            "{INITIAL_CONFIG}[gitvane]\n\tmanagedurl = {}\n\tprovider = {}\n",
            self.remote.url(),
            self.kind()?
        ))
    }
    fn current_refs(&self) -> [String; MAX_REQUESTED_COMMITS] {
        let prefix = format!("{CURRENT_REF_PREFIX}{}/", self.head_ref);
        [format!("{prefix}base"), format!("{prefix}head")]
    }
    fn pair_refs(&self) -> [String; MAX_REQUESTED_COMMITS] {
        let prefix = format!("{PAIR_REF_PREFIX}{}/{}/", self.base, self.head);
        [format!("{prefix}base"), format!("{prefix}head")]
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ManagedReviewTransferProgress {
    pub received_bytes: usize,
    pub total_objects: usize,
}

#[derive(Clone)]
pub struct ManagedReviewControl {
    cancelled: Arc<AtomicBool>,
    deadline: Instant,
    checkpoint: Option<Arc<dyn Fn() -> Result<()> + Send + Sync>>,
    progress: Arc<Mutex<ManagedReviewTransferProgress>>,
    protected: Arc<BTreeSet<ManagedReviewKey>>,
    sandbox_bytes: u64,
}
impl Default for ManagedReviewControl {
    fn default() -> Self {
        Self::new()
    }
}
impl ManagedReviewControl {
    pub fn new() -> Self {
        Self {
            checkpoint: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            deadline: Instant::now() + FETCH_DEADLINE,
            progress: Arc::new(Mutex::new(ManagedReviewTransferProgress::default())),
            protected: Arc::default(),
            sandbox_bytes: MAX_SANDBOX_BYTES,
        }
    }
    pub fn with_deadline(deadline: Instant) -> Self {
        Self {
            checkpoint: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            deadline: deadline.min(Instant::now() + FETCH_DEADLINE),
            progress: Arc::new(Mutex::new(ManagedReviewTransferProgress::default())),
            protected: Arc::default(),
            sandbox_bytes: MAX_SANDBOX_BYTES,
        }
    }
    pub fn with_checkpoint(checkpoint: Arc<dyn Fn() -> Result<()> + Send + Sync>) -> Self {
        Self { checkpoint: Some(checkpoint), ..Self::new() }
    }
    pub fn with_protected(self, protected: BTreeSet<ManagedReviewKey>) -> Self {
        Self { protected: Arc::new(protected), ..self }
    }
    pub fn with_sandbox_quota(self, sandbox_bytes: u64) -> Self {
        Self { sandbox_bytes, ..self }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn check(&self) -> Result<()> {
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint()?;
        }
        if self.cancelled.load(Ordering::Acquire) {
            return Err(refused(Rejection::Interrupted));
        }
        if Instant::now() >= self.deadline {
            return Err(refused(Rejection::DeadlineExceeded));
        }
        Ok(())
    }
    pub fn progress(&self) -> Result<ManagedReviewTransferProgress> {
        Ok(*self.progress.lock().map_err(storage)?)
    }
    pub fn check_progress(&self, bytes: usize, objects: usize) -> Result<()> {
        self.check()?;
        if bytes > MAX_FETCH_BYTES {
            return Err(budget(Budget::TransferBytes));
        }
        if u64::try_from(bytes).map_err(storage)? > self.sandbox_bytes {
            return Err(budget(Budget::DiskBytes));
        }
        if objects > MAX_FETCH_OBJECTS {
            return Err(budget(Budget::ObjectCount));
        }
        *self.progress.lock().map_err(storage)? =
            ManagedReviewTransferProgress { received_bytes: bytes, total_objects: objects };
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ManagedReviewRoot {
    path: PathBuf,
    directory: Arc<OwnedFd>,
}
impl ManagedReviewRoot {
    pub fn open(app_data_dir: &Path) -> Result<Self> {
        let parent_path = app_data_dir.canonicalize().map_err(storage)?;
        let parent = open(&parent_path, DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| refused(Rejection::UnsafeDirectory))?;
        let directory = child_directory(&parent, ROOT_NAME, true)?;
        let path = parent_path.join(ROOT_NAME);
        verify_binding(&path, &directory)?;
        Ok(Self { path, directory: Arc::new(directory) })
    }
}

#[derive(Debug)]
pub struct ManagedReviewLease {
    path: PathBuf,
    _directory: OwnedFd,
    _activity: Lock,
    _root: ManagedReviewRoot,
}
impl ManagedReviewLease {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn child_directory(parent: &OwnedFd, name: &str, create: bool) -> Result<OwnedFd> {
    if create {
        match mkdirat(parent, name, DIRECTORY_MODE) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(storage(error)),
        }
    }
    let directory = openat(parent, name, DIRECTORY_FLAGS, Mode::empty()).map_err(|error| {
        if !create && error == Errno::NOENT {
            refused(Rejection::MissingCommit)
        } else {
            refused(Rejection::UnsafeDirectory)
        }
    })?;
    let info = record_stat(|| fstat(&directory)).map_err(storage)?;
    if info.st_mode & GROUP_OTHER_PERMISSIONS != 0
        || info.st_uid != rustix::process::geteuid().as_raw()
    {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    Ok(directory)
}
fn verify_binding(path: &Path, directory: &OwnedFd) -> Result<()> {
    let actual = open(path, DIRECTORY_FLAGS, Mode::empty())
        .map_err(|_| refused(Rejection::UnsafeDirectory))?;
    let expected = record_stat(|| fstat(directory)).map_err(storage)?;
    let actual = record_stat(|| fstat(&actual)).map_err(storage)?;
    if actual.st_dev != expected.st_dev || actual.st_ino != expected.st_ino {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    Ok(())
}

struct DiskUsage {
    bytes: u64,
    entries: usize,
}
#[cfg(debug_assertions)]
thread_local! {
    static FULL_SCAN_COUNT: Cell<usize> = const { Cell::new(0) };
    static STAT_COUNT: Cell<usize> = const { Cell::new(0) };
    static PAIR_VERIFICATION_COUNT: Cell<usize> = const { Cell::new(0) };
}
#[cfg(debug_assertions)]
static PAIR_VERIFICATIONS: OnceLock<Mutex<BTreeMap<PathBuf, usize>>> = OnceLock::new();

#[cfg(debug_assertions)]
pub fn managed_review_repository_verification_count(path: &Path) -> Result<usize> {
    let counts =
        PAIR_VERIFICATIONS.get_or_init(|| Mutex::new(BTreeMap::new())).lock().map_err(storage)?;
    counts.get(path).copied().ok_or_else(|| refused(Rejection::MissingCommit))
}

fn record_stat<T, E>(
    operation: impl FnOnce() -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    #[cfg(debug_assertions)]
    STAT_COUNT.with(|count| count.set(count.get() + 1));
    operation()
}

#[cfg(debug_assertions)]
pub fn managed_review_stat_count() -> usize {
    STAT_COUNT.with(Cell::get)
}

#[cfg(debug_assertions)]
pub fn managed_review_pair_verification_count() -> usize {
    PAIR_VERIFICATION_COUNT.with(Cell::get)
}

#[cfg(debug_assertions)]
pub fn managed_review_usage_stat_count() -> usize {
    usage_cache::stat_count()
}

fn scan(directory: &OwnedFd, depth: usize, usage: &mut DiskUsage, remove: bool) -> Result<()> {
    #[cfg(debug_assertions)]
    if depth == 0 {
        FULL_SCAN_COUNT.with(|count| count.set(count.get() + 1));
    }
    if depth > MAX_DIRECTORY_DEPTH {
        return Err(budget(Budget::TreeDepth));
    }
    let directory_info = record_stat(|| fstat(directory)).map_err(storage)?;
    usage.bytes = usage
        .bytes
        .checked_add(allocated_bytes(&directory_info)?)
        .ok_or_else(|| budget(Budget::DiskBytes))?;
    for entry in Dir::read_from(directory).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        usage.entries += 1;
        if usage.entries > MAX_DIRECTORY_ENTRIES {
            return Err(budget(Budget::TreeEntries));
        }
        let info =
            record_stat(|| statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)).map_err(storage)?;
        let kind = FileType::from_raw_mode(info.st_mode);
        if kind == FileType::Directory {
            let child = openat(directory, name, DIRECTORY_FLAGS, Mode::empty())
                .map_err(|_| refused(Rejection::UnsafeDirectory))?;
            scan(&child, depth + 1, usage, remove)?;
            if remove {
                unlinkat(directory, name, AtFlags::REMOVEDIR).map_err(storage)?;
            }
        } else {
            usage.bytes = usage
                .bytes
                .checked_add(file_usage(&info)?)
                .ok_or_else(|| budget(Budget::DiskBytes))?;
            if remove {
                unlinkat(directory, name, AtFlags::empty()).map_err(storage)?;
            }
        }
    }
    Ok(())
}
fn allocated_bytes(info: &rustix::fs::Stat) -> Result<u64> {
    u64::try_from(info.st_blocks)
        .map_err(storage)?
        .checked_mul(FILESYSTEM_BLOCK_BYTES)
        .ok_or_else(|| budget(Budget::DiskBytes))
}
fn file_usage(info: &rustix::fs::Stat) -> Result<u64> {
    if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
        || info.st_nlink != 1
        || info.st_uid != rustix::process::geteuid().as_raw()
    {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    Ok(allocated_bytes(info)?.max(u64::try_from(info.st_size).map_err(storage)?))
}

fn usage(directory: &OwnedFd) -> Result<DiskUsage> {
    let mut usage = DiskUsage { bytes: 0, entries: 0 };
    scan(directory, 0, &mut usage, false)?;
    Ok(usage)
}
#[cfg(debug_assertions)]
pub fn managed_review_full_scan_count() -> usize {
    FULL_SCAN_COUNT.with(Cell::get)
}
pub fn remove_managed_review_repository(
    root: &ManagedReviewRoot,
    key: &ManagedReviewKey,
) -> Result<bool> {
    storage::remove(root, key)
}
pub fn managed_review_repository_bytes(
    root: &ManagedReviewRoot,
    key: &ManagedReviewKey,
) -> Result<Option<u64>> {
    let host = match child_directory(&root.directory, key.host(), false) {
        Ok(host) => host,
        Err(Error::ReviewRepository { reason: Rejection::MissingCommit }) => return Ok(None),
        Err(error) => return Err(error),
    };
    if !exists(&host, key.remote_id())? {
        return Ok(None);
    }
    let directory = child_directory(&host, key.remote_id(), false)?;
    Ok(Some(usage(&directory)?.bytes))
}
fn cleanup_stage(
    root: &ManagedReviewRoot,
    host: &OwnedFd,
    hostname: &str,
    stage_name: &str,
) -> Result<()> {
    let directory = match openat(host, stage_name, DIRECTORY_FLAGS, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err(refused(Rejection::UnsafeDirectory)),
    };
    let path = root.path.join(hostname).join(stage_name);
    storage::contained(root, &path, &directory)?;
    usage_cache::invalidate(&path)?;
    let mut usage = DiskUsage { bytes: 0, entries: 0 };
    scan(&directory, 0, &mut usage, true)?;
    unlinkat(host, stage_name, AtFlags::REMOVEDIR).map_err(storage)
}

#[derive(Debug)]
struct Lock(OwnedFd);
impl Drop for Lock {
    fn drop(&mut self) {
        if let Err(error) = flock(&self.0, FlockOperation::Unlock) {
            eprintln!("{}: {error}", storage(error));
        }
    }
}
impl Lock {
    fn acquire(directory: &OwnedFd, control: &ManagedReviewControl) -> Result<Self> {
        Self::acquire_mode(directory, control, FlockOperation::NonBlockingLockExclusive)
    }
    fn acquire_shared(directory: &OwnedFd, control: &ManagedReviewControl) -> Result<Self> {
        Self::acquire_mode(directory, control, FlockOperation::NonBlockingLockShared)
    }
    fn acquire_mode(
        directory: &OwnedFd,
        control: &ManagedReviewControl,
        operation: FlockOperation,
    ) -> Result<Self> {
        let fd = openat(directory, ".", DIRECTORY_FLAGS, Mode::empty()).map_err(storage)?;
        loop {
            control.check()?;
            match flock(&fd, operation) {
                Ok(()) => {
                    let lock = Self(fd);
                    control.check()?;
                    return Ok(lock);
                }
                Err(Errno::WOULDBLOCK) => std::thread::sleep(LOCK_POLL_INTERVAL),
                Err(error) => return Err(storage(error)),
            }
        }
    }
    fn try_acquire(directory: &OwnedFd) -> Result<Option<Self>> {
        let fd = openat(directory, ".", DIRECTORY_FLAGS, Mode::empty()).map_err(storage)?;
        match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self(fd))),
            Err(Errno::WOULDBLOCK) => Ok(None),
            Err(error) => Err(storage(error)),
        }
    }
    fn descriptor(&self) -> &OwnedFd {
        &self.0
    }
}

#[derive(Default)]
struct FlightState {
    running: bool,
    generation: u64,
    failures: BTreeMap<u64, Rejection>,
    waiters: usize,
}
struct Flight {
    state: Mutex<FlightState>,
    changed: Condvar,
}
static FLIGHTS: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Flight>>>> = OnceLock::new();
#[cfg(debug_assertions)]
pub type PreStageHook = dyn Fn(&ManagedReviewRoot, &ManagedReviewKey) + Send + Sync;

#[cfg(debug_assertions)]
static PRE_STAGE_HOOK: OnceLock<Mutex<Option<Arc<PreStageHook>>>> = OnceLock::new();

#[cfg(debug_assertions)]
pub fn managed_review_set_pre_stage_hook(hook: Option<Arc<PreStageHook>>) -> Result<()> {
    let mut current = PRE_STAGE_HOOK.get_or_init(|| Mutex::new(None)).lock().map_err(storage)?;
    *current = hook;
    Ok(())
}

#[cfg(debug_assertions)]
pub fn managed_review_root_lock_available(root: &ManagedReviewRoot) -> Result<bool> {
    Ok(Lock::try_acquire(&root.directory)?.is_some())
}

#[cfg(debug_assertions)]
pub fn managed_review_stage_exists(
    root: &ManagedReviewRoot,
    key: &ManagedReviewKey,
) -> Result<bool> {
    let host = child_directory(&root.directory, key.host(), false)?;
    let stage_name = format!("{}{}", key.remote_id(), STAGING_SUFFIX);
    exists(&host, &stage_name)
}

#[cfg(debug_assertions)]
fn observe_after_stage(root: &ManagedReviewRoot, key: &ManagedReviewKey) -> Result<()> {
    let hook = PRE_STAGE_HOOK.get_or_init(|| Mutex::new(None)).lock().map_err(storage)?.clone();
    if let Some(hook) = hook {
        hook(root, key);
    }
    Ok(())
}

fn flight(path: PathBuf) -> Result<Arc<Flight>> {
    let mut flights =
        FLIGHTS.get_or_init(|| Mutex::new(BTreeMap::new())).lock().map_err(storage)?;
    if let Some(flight) = flights.get(&path) {
        return Ok(Arc::clone(flight));
    }
    flights.retain(|_, flight| Arc::strong_count(flight) > 1);
    if flights.len() >= MAX_TRACKED_FLIGHTS {
        return Err(budget(Budget::ConcurrentPreparations));
    }
    let flight =
        Arc::new(Flight { state: Mutex::new(FlightState::default()), changed: Condvar::new() });
    flights.insert(path, Arc::clone(&flight));
    Ok(flight)
}

#[cfg(debug_assertions)]
pub fn managed_review_waiter_count(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
) -> Result<usize> {
    let path = root.path.join(request.key.host()).join(request.key.remote_id());
    let flight = flight(path)?;
    let state = flight.state.lock().map_err(storage)?;
    Ok(state.waiters)
}

pub fn ensure_managed_review_repository(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    credentials: &dyn CredentialSource,
    control: &ManagedReviewControl,
) -> Result<ManagedReviewLease> {
    ensure_with_driver(root, request, control, &|repo, wanted, control| {
        fetch(repo, request, credentials, wanted, control)
    })
}

type FetchDriver<'a> = dyn Fn(&Repository, &[Oid], &ManagedReviewControl) -> Result<()> + 'a;
#[cfg(debug_assertions)]
pub fn ensure_managed_review_repository_with_driver(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
    driver: &FetchDriver<'_>,
) -> Result<ManagedReviewLease> {
    ensure_with_driver(root, request, control, driver)
}
fn ensure_with_driver(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
    driver: &FetchDriver<'_>,
) -> Result<ManagedReviewLease> {
    request.kind()?;
    control.check()?;
    let path = root.path.join(request.key.host()).join(request.key.remote_id());
    let flight = flight(path)?;
    let mut state = flight.state.lock().map_err(storage)?;
    while state.running {
        let generation = state.generation;
        if state.waiters >= MAX_TRACKED_FLIGHTS {
            return Err(budget(Budget::ConcurrentPreparations));
        }
        state.waiters += 1;
        loop {
            let waited = flight.changed.wait_timeout(state, LOCK_POLL_INTERVAL).map_err(storage)?;
            state = waited.0;
            if let Err(error) = control.check() {
                state.waiters -= 1;
                return Err(error);
            }
            if !state.running || state.generation != generation {
                break;
            }
        }
        state.waiters -= 1;
        if let Some(reason) = state.failures.get(&generation) {
            return Err(refused(*reason));
        }
    }
    if state.waiters == 0 {
        state.failures.clear();
    }
    if state.failures.len() >= MAX_TRACKED_FLIGHTS {
        return Err(budget(Budget::ConcurrentPreparations));
    }
    state.generation =
        state.generation.checked_add(1).ok_or_else(|| refused(Rejection::StorageUnavailable))?;
    let generation = state.generation;
    state.running = true;
    drop(state);
    let outcome = match catch_unwind(AssertUnwindSafe(|| prepare(root, request, control, driver))) {
        Ok(outcome) => outcome,
        Err(_) => Err(refused(Rejection::PreparationPanicked)),
    };
    let mut state = flight.state.lock().map_err(storage)?;
    state.running = false;
    if let Err(error) = &outcome {
        let reason = match error {
            Error::ReviewRepository { reason } => *reason,
            _ => Rejection::FetchRefused,
        };
        state.failures.insert(generation, reason);
    }
    flight.changed.notify_all();
    outcome
}

fn prepare(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
    driver: &FetchDriver<'_>,
) -> Result<ManagedReviewLease> {
    let path = root.path.join(request.key.host()).join(request.key.remote_id());
    let stage_name = format!("{}{STAGING_SUFFIX}", request.key.remote_id());
    let (host, directory, repository_lock) = loop {
        let root_lock = Lock::acquire(&root.directory, control)?;
        verify_binding(&root.path, &root.directory)?;
        let host = child_directory(&root.directory, request.key.host(), true)?;
        if !exists(&host, request.key.remote_id())? {
            storage::reserve(root, &request.key, &control.protected, control.sandbox_bytes)?;
        }
        let directory = child_directory(&host, request.key.remote_id(), true)?;
        verify_binding(&path, &directory)?;
        if let Some(repository_lock) = Lock::try_acquire(&directory)? {
            cleanup_stage(root, &host, request.key.host(), &stage_name)?;
            child_directory(&host, &stage_name, true)?;
            #[cfg(debug_assertions)]
            observe_after_stage(root, &request.key)?;
            drop(root_lock);
            break (host, directory, repository_lock);
        }
        drop(root_lock);
        let waited = Lock::acquire(&directory, control)?;
        drop(waited);
    };
    let _repository_lock = repository_lock;
    usage_cache::invalidate(&path)?;
    let repo = open_or_init(&directory, &path, request)?;
    let _activity = storage::activity_lease(&directory)?;
    let share = storage::preparation_share(control.sandbox_bytes);
    let growth = match growth_control(root, &path, &directory, control, share) {
        Ok(growth) => growth,
        Err(error) => {
            let cleanup_lock = Lock::acquire(&root.directory, &ManagedReviewControl::new())?;
            let cleanup = cleanup_stage(root, &host, request.key.host(), &stage_name);
            drop(cleanup_lock);
            cleanup?;
            return Err(error);
        }
    };
    if pinned(&repo, request)? && range_complete(&repo, request, control)? {
        pin(&repo, request, control)?;
        usage_cache::measure(root, &path, &directory, share)?;
        let cleanup_lock = Lock::acquire(&root.directory, &ManagedReviewControl::new())?;
        let cleanup = cleanup_stage(root, &host, request.key.host(), &stage_name);
        drop(cleanup_lock);
        cleanup?;
        return lease(root, path, directory);
    }
    let root_lock = Lock::acquire(&root.directory, control)?;
    storage::reserve(root, &request.key, &control.protected, control.sandbox_bytes)?;
    let stage = child_directory(&host, &stage_name, true)?;
    let stage_path = root.path.join(request.key.host()).join(&stage_name);
    drop(root_lock);
    let staged = open_or_init(&stage, &stage_path, request)?;
    let outcome = (|| {
        let mut missing = Vec::new();
        let mut copied = false;
        let mut staged_usage = usage(&stage)?;
        for oid in [request.base, request.head] {
            if missing.contains(&oid) {
                continue;
            }
            if request.range_commits == 0 && published_commit(&repo, oid)? {
                copy_commit(&repo, &staged, oid, &growth, &mut staged_usage)?;
                copied = true;
            } else {
                missing.push(oid);
            }
        }
        if copied && usage(&stage)?.bytes > growth.sandbox_bytes {
            return Err(budget(Budget::DiskBytes));
        }
        if !missing.is_empty() {
            usage_cache::invalidate(&stage_path)?;
            let remaining = growth
                .sandbox_bytes
                .checked_sub(usage(&stage)?.bytes)
                .ok_or_else(|| budget(Budget::DiskBytes))?;
            driver(&staged, &missing, &growth.clone().with_sandbox_quota(remaining))?;
        }
        control.check()?;
        verify_pair(&staged, request, control)?;
        if usage(&stage)?.bytes > growth.sandbox_bytes {
            return Err(budget(Budget::DiskBytes));
        }
        verify_binding(&path, &directory)?;
        verify_binding(&stage_path, &stage)?;
        install_verified_pack(&staged, &repo, &stage, &directory, request, &growth)?;
        pin(&repo, request, control)?;
        usage_cache::measure(root, &path, &directory, share)?;
        Ok(())
    })();
    drop(staged);
    let cleanup_lock = Lock::acquire(&root.directory, &ManagedReviewControl::new())?;
    let cleanup = cleanup_stage(root, &host, request.key.host(), &stage_name);
    drop(cleanup_lock);
    outcome?;
    cleanup?;
    control.check()?;
    lease(root, path, directory)
}
fn growth_control(
    root: &ManagedReviewRoot,
    path: &Path,
    directory: &OwnedFd,
    control: &ManagedReviewControl,
    share: u64,
) -> Result<ManagedReviewControl> {
    let repository_bytes = usage_cache::measure(root, path, directory, share)?.bytes();
    let growth_bytes =
        share.checked_sub(repository_bytes).ok_or_else(|| budget(Budget::DiskBytes))?;
    Ok(control.clone().with_sandbox_quota(growth_bytes))
}

fn lease(
    root: &ManagedReviewRoot,
    path: PathBuf,
    directory: OwnedFd,
) -> Result<ManagedReviewLease> {
    verify_binding(&path, &directory)?;
    let activity = storage::activity_lease(&directory)?;
    Ok(ManagedReviewLease { path, _directory: directory, _activity: activity, _root: root.clone() })
}
pub fn find_managed_review_repository(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    sandbox_bytes: u64,
) -> Result<Option<ManagedReviewLease>> {
    request.kind()?;
    {
        let control = ManagedReviewControl::new();
        let _lock = Lock::acquire_shared(&root.directory, &control)?;
        verify_binding(&root.path, &root.directory)?;
        if !exists(&root.directory, request.key.host())? {
            return Ok(None);
        }
        let host = child_directory(&root.directory, request.key.host(), false)?;
        if !exists(&host, request.key.remote_id())? {
            return Ok(None);
        }
    }
    match open_managed_review_repository(root, request, sandbox_bytes) {
        Ok(lease) => Ok(Some(lease)),
        Err(Error::ReviewRepository { reason: Rejection::MissingCommit }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn open_managed_review_repository(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    sandbox_bytes: u64,
) -> Result<ManagedReviewLease> {
    open_managed_review_repository_controlled(
        root,
        request,
        &ManagedReviewControl::new().with_sandbox_quota(sandbox_bytes),
    )
}

pub fn open_managed_review_repository_controlled(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<ManagedReviewLease> {
    with_managed_review_repository_controlled(root, request, false, control, |path| {
        let directory = open(path, DIRECTORY_FLAGS, Mode::empty()).map_err(storage)?;
        lease(root, path.to_owned(), directory)
    })
}

pub fn with_managed_review_repository<T>(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    successful_analysis: bool,
    sandbox_bytes: u64,
    operation: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    with_managed_review_repository_controlled(
        root,
        request,
        successful_analysis,
        &ManagedReviewControl::new().with_sandbox_quota(sandbox_bytes),
        operation,
    )
}

pub fn with_managed_review_repository_controlled<T>(
    root: &ManagedReviewRoot,
    request: &ManagedReviewRequest,
    successful_analysis: bool,
    control: &ManagedReviewControl,
    operation: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    request.kind()?;
    let root_lock = Lock::acquire_shared(&root.directory, control)?;
    verify_binding(&root.path, &root.directory)?;
    let host = child_directory(&root.directory, request.key.host(), false)?;
    let directory = child_directory(&host, request.key.remote_id(), false)?;
    let path = root.path.join(request.key.host()).join(request.key.remote_id());
    verify_binding(&path, &directory)?;
    let _activity = storage::activity_lease(&directory)?;
    drop(root_lock);
    let repository_lock = Lock::acquire_shared(&directory, control)?;
    verify_binding(&path, &directory)?;
    let repo = open_verified(&directory, &path, request)?;
    if !current_pair(&repo, request)? {
        return Err(refused(Rejection::MissingCommit));
    }
    usage_cache::check(root, &path, &directory, control.sandbox_bytes)?;
    control.check()?;
    let result = operation(&path)?;
    control.check()?;
    if successful_analysis {
        drop(repo);
        drop(repository_lock);
        let _repository_lock = Lock::acquire(&directory, control)?;
        verify_binding(&path, &directory)?;
        storage::mark_analysis(&path, &directory)?;
        usage_cache::measure(root, &path, &directory, control.sandbox_bytes)?;
    }
    Ok(result)
}
fn exists(directory: &OwnedFd, name: &str) -> Result<bool> {
    match record_stat(|| statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(storage(error)),
    }
}
fn open_or_init(
    directory: &OwnedFd,
    path: &Path,
    request: &ManagedReviewRequest,
) -> Result<Repository> {
    if exists(directory, CONFIG_NAME)? {
        return open_verified(directory, path, request);
    }
    let measured = usage(directory)?;
    if measured.entries != 0 {
        return Err(refused(Rejection::CorruptRepository));
    }
    let mut options = RepositoryInitOptions::new();
    options.bare(true).no_reinit(true).external_template(false);
    let repo = Repository::init_opts(path, &options).map_err(corrupt)?;
    let fd = openat(
        directory,
        CONFIG_NAME,
        OFlags::WRONLY | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        FILE_MODE,
    )
    .map_err(storage)?;
    let mut file = File::from(fd);
    file.write_all(request.config()?.as_bytes()).map_err(storage)?;
    file.sync_all().map_err(storage)?;
    drop(repo);
    open_verified(directory, path, request)
}
fn open_verified(
    directory: &OwnedFd,
    path: &Path,
    request: &ManagedReviewRequest,
) -> Result<Repository> {
    if exists(directory, PACK_INSTALL_MARKER)? {
        return Err(refused(Rejection::CorruptRepository));
    }

    let fd = openat(directory, CONFIG_NAME, FILE_FLAGS, Mode::empty()).map_err(storage)?;
    let mut content = String::new();
    File::from(fd).take(MAX_CONFIG_BYTES + 1).read_to_string(&mut content).map_err(corrupt)?;
    if content != request.config()? {
        return Err(refused(Rejection::IdentityMismatch));
    }
    let objects = child_directory_relaxed(directory, "objects")?;
    let info = child_directory_relaxed(&objects, "info")?;
    if exists(&info, "alternates")? || exists(&info, "http-alternates")? {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    if exists(directory, "commondir")? || exists(directory, "gitdir")? {
        return Err(refused(Rejection::UnsafeDirectory));
    }
    verify_binding(path, directory)?;
    let repo = Repository::open_bare(path).map_err(corrupt)?;
    repo.set_config(&Config::new().map_err(corrupt)?).map_err(corrupt)?;
    if !repo.is_bare() {
        return Err(refused(Rejection::CorruptRepository));
    }
    Ok(repo)
}
fn child_directory_relaxed(parent: &OwnedFd, name: &str) -> Result<OwnedFd> {
    openat(parent, name, DIRECTORY_FLAGS, Mode::empty())
        .map_err(|_| refused(Rejection::UnsafeDirectory))
}
fn pinned(repo: &Repository, request: &ManagedReviewRequest) -> Result<bool> {
    for (name, expected) in request.pair_refs().iter().zip([request.base, request.head]) {
        match repo.find_reference(name) {
            Ok(reference) if reference.target() == Some(expected) => {}
            Ok(_) => return Err(refused(Rejection::CorruptRepository)),
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(corrupt(error)),
        }
    }
    Ok(true)
}
fn current_pair(repo: &Repository, request: &ManagedReviewRequest) -> Result<bool> {
    for (name, expected) in request.current_refs().iter().zip([request.base, request.head]) {
        match repo.find_reference(name) {
            Ok(reference) if reference.target() == Some(expected) => {}
            Ok(_) => return Ok(false),
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(corrupt(error)),
        }
    }
    pinned(repo, request)
}
fn published_commit(repo: &Repository, oid: Oid) -> Result<bool> {
    let mut count = 0;
    for reference in repo.references_glob(&format!("{PAIR_REF_PREFIX}*/*/*")).map_err(corrupt)? {
        count += 1;
        if count > MAX_FETCH_OBJECTS {
            return Err(budget(Budget::ObjectCount));
        }
        let reference = reference.map_err(corrupt)?;
        if reference.target() != Some(oid) {
            continue;
        }
        let name = reference.name().map_err(corrupt)?;
        if name.starts_with(CURRENT_REF_PREFIX) {
            continue;
        }
        let parts: Vec<_> = name
            .strip_prefix(PAIR_REF_PREFIX)
            .ok_or_else(|| refused(Rejection::CorruptRepository))?
            .split('/')
            .collect();
        if parts.len() != PAIR_REF_SEGMENTS {
            return Err(refused(Rejection::CorruptRepository));
        }
        let base = crate::validation::parse_repository_oid(repo, parts[0]).map_err(corrupt)?;
        let head = crate::validation::parse_repository_oid(repo, parts[1]).map_err(corrupt)?;
        let base_name = format!("{PAIR_REF_PREFIX}{base}/{head}/base");
        let head_name = format!("{PAIR_REF_PREFIX}{base}/{head}/head");
        let pair = [(base_name, base), (head_name, head)];
        let mut complete = true;
        for (name, target) in pair {
            match repo.find_reference(&name) {
                Ok(value) => complete &= value.target() == Some(target),
                Err(error) if error.code() == ErrorCode::NotFound => complete = false,
                Err(error) => return Err(corrupt(error)),
            }
        }
        if complete {
            return Ok(true);
        }
    }
    Ok(false)
}
fn pin(
    repo: &Repository,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<()> {
    usage_cache::invalidate(repo.path())?;
    verify_pair(repo, request, control)?;
    let names = [request.pair_refs(), request.current_refs()].concat();
    let signature =
        git2::Signature::now(PIN_SIGNATURE_NAME, PIN_SIGNATURE_EMAIL).map_err(corrupt)?;
    let mut transaction =
        transaction(repo, crate::GitEnvironmentPolicy::ScrubInherited, MANAGED_FETCH_OPERATION)?;
    for name in &names {
        transaction.lock_ref(name)?;
    }
    for (name, oid) in names.iter().zip([request.base, request.head].into_iter().cycle()) {
        transaction.set_target(name, oid, Some(&signature), EMPTY_REF_MESSAGE)?;
    }
    transaction.finish()
}

#[derive(Default)]
struct ObjectWalk {
    seen: BTreeSet<Oid>,
}

fn verify_object(
    odb: &git2::Odb<'_>,
    oid: Oid,
    kind: ObjectType,
    walk: &mut ObjectWalk,
) -> Result<()> {
    let (size, actual_kind) =
        odb.read_header(oid).map_err(|_| refused(Rejection::MissingCommit))?;
    if size > MAX_OBJECT_BYTES {
        return Err(budget(Budget::ObjectBytes));
    }
    if actual_kind != kind {
        return Err(refused(Rejection::CorruptRepository));
    }
    if walk.seen.insert(oid) {
        if walk.seen.len() > MAX_FETCH_OBJECTS {
            return Err(budget(Budget::ObjectCount));
        }
        let object = odb.read(oid).map_err(corrupt)?;
        if Oid::hash_object_ext(actual_kind, object.data(), oid.object_format()).map_err(corrupt)?
            != oid
        {
            return Err(refused(Rejection::CorruptRepository));
        }
    }
    Ok(())
}

fn collect_commit(
    repo: &Repository,
    oid: Oid,
    control: &ManagedReviewControl,
    walk: &mut ObjectWalk,
) -> Result<()> {
    let odb = repo.odb().map_err(corrupt)?;
    let mut counted: BTreeMap<(Oid, i32), usize> = BTreeMap::new();
    let mut pending = vec![(oid, ObjectType::Commit, 0)];
    let mut entries = 0_usize;
    while let Some((oid, kind, depth)) = pending.pop() {
        control.check()?;
        if depth > MAX_TREE_DEPTH {
            return Err(budget(Budget::TreeDepth));
        }
        let covered = counted.get(&(oid, kind as i32)).is_some_and(|previous| *previous >= depth);
        if covered {
            continue;
        }
        counted.insert((oid, kind as i32), depth);
        verify_object(&odb, oid, kind, walk)?;
        match kind {
            ObjectType::Commit => {
                let commit = repo.find_commit(oid).map_err(corrupt)?;
                pending.push((commit.tree_id(), ObjectType::Tree, depth));
            }
            ObjectType::Tree => {
                let tree = repo.find_tree(oid).map_err(corrupt)?;
                entries =
                    entries.checked_add(tree.len()).ok_or_else(|| budget(Budget::TreeEntries))?;
                if entries > MAX_TREE_ENTRIES {
                    return Err(budget(Budget::TreeEntries));
                }
                for entry in tree.iter() {
                    if entry.filemode() == GITLINK_MODE {
                        continue;
                    }
                    let kind = entry.kind().ok_or_else(|| refused(Rejection::CorruptRepository))?;
                    if !matches!(kind, ObjectType::Tree | ObjectType::Blob) {
                        return Err(refused(Rejection::CorruptRepository));
                    }
                    pending.push((entry.id(), kind, depth + usize::from(kind == ObjectType::Tree)));
                }
            }
            ObjectType::Blob => {}
            _ => return Err(refused(Rejection::CorruptRepository)),
        }
    }
    Ok(())
}
fn verify_pair(
    repo: &Repository,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<()> {
    #[cfg(debug_assertions)]
    {
        PAIR_VERIFICATION_COUNT.with(|count| count.set(count.get() + 1));
        let mut counts = PAIR_VERIFICATIONS
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock()
            .map_err(storage)?;
        *counts.entry(repo.path().to_owned()).or_insert(0) += 1;
    }
    request_objects(repo, request, control)?;
    Ok(())
}
pub(crate) fn range_oids(
    repo: &Repository,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<Vec<Oid>> {
    if request.range_commits == 0 {
        return Ok(Vec::new());
    }
    let mut walk = repo.revwalk().map_err(corrupt)?;
    walk.push(request.head).map_err(|_| refused(Rejection::MissingCommit))?;
    walk.hide(request.base).map_err(|_| refused(Rejection::MissingCommit))?;
    let mut oids = Vec::with_capacity(request.range_commits);
    for item in walk {
        control.check()?;
        if oids.len() == request.range_commits {
            return Err(budget(Budget::ObjectCount));
        }
        oids.push(item.map_err(|_| refused(Rejection::MissingCommit))?);
    }
    if oids.len() != request.range_commits {
        return Err(refused(Rejection::MissingCommit));
    }
    Ok(oids)
}
fn range_complete(
    repo: &Repository,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<bool> {
    match range_oids(repo, request, control) {
        Ok(_) => Ok(true),
        Err(Error::ReviewRepository { reason: Rejection::MissingCommit }) => Ok(false),
        Err(error) => Err(error),
    }
}
fn request_objects(
    repo: &Repository,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<BTreeSet<Oid>> {
    let mut walk = ObjectWalk::default();
    let commits =
        [request.base, request.head].into_iter().chain(range_oids(repo, request, control)?);
    for oid in commits {
        collect_commit(repo, oid, control, &mut walk)?;
    }
    Ok(walk.seen)
}
fn copy_commit(
    from: &Repository,
    to: &Repository,
    oid: Oid,
    control: &ManagedReviewControl,
    usage: &mut DiskUsage,
) -> Result<()> {
    usage_cache::invalidate(to.path())?;
    let mut walk = ObjectWalk::default();
    collect_commit(from, oid, control, &mut walk)?;
    let objects = walk.seen;
    let destination = open(to.path(), DIRECTORY_FLAGS, Mode::empty()).map_err(storage)?;
    let object_directory = child_directory_relaxed(&destination, "objects")?;
    let from = from.odb().map_err(corrupt)?;
    let to = to.odb().map_err(corrupt)?;
    for oid in objects {
        control.check()?;
        let name = oid.to_string();
        let (prefix, filename) = name
            .get(..LOOSE_PREFIX_BYTES)
            .zip(name.get(LOOSE_PREFIX_BYTES..))
            .ok_or_else(|| refused(Rejection::CorruptRepository))?;
        let before = loose_object_usage(&object_directory, prefix, filename)?;
        let object = from.read(oid).map_err(corrupt)?;
        let copied = to.write(object.kind(), object.data()).map_err(corrupt)?;
        if copied != oid {
            return Err(refused(Rejection::CorruptRepository));
        }
        let after = loose_object_usage(&object_directory, prefix, filename)?;
        account_copied_object(usage, before, after, control.sandbox_bytes)?;
    }
    Ok(())
}

fn loose_object_usage(objects: &OwnedFd, prefix: &str, filename: &str) -> Result<DiskUsage> {
    let objects_bytes = allocated_bytes(&record_stat(|| fstat(objects)).map_err(storage)?)?;
    let directory = match openat(objects, prefix, DIRECTORY_FLAGS, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(DiskUsage { bytes: objects_bytes, entries: 0 }),
        Err(_) => return Err(refused(Rejection::UnsafeDirectory)),
    };
    let mut result = DiskUsage {
        bytes: objects_bytes
            .checked_add(allocated_bytes(&record_stat(|| fstat(&directory)).map_err(storage)?)?)
            .ok_or_else(|| budget(Budget::DiskBytes))?,
        entries: 1,
    };
    match record_stat(|| statat(&directory, filename, AtFlags::SYMLINK_NOFOLLOW)) {
        Ok(info) => {
            result.bytes = result
                .bytes
                .checked_add(file_usage(&info)?)
                .ok_or_else(|| budget(Budget::DiskBytes))?;
            result.entries += 1;
        }
        Err(Errno::NOENT) => {}
        Err(error) => return Err(storage(error)),
    }
    Ok(result)
}

fn account_copied_object(
    usage: &mut DiskUsage,
    before: DiskUsage,
    after: DiskUsage,
    limit_bytes: u64,
) -> Result<()> {
    let added_bytes = after
        .bytes
        .checked_sub(before.bytes)
        .ok_or_else(|| refused(Rejection::CorruptRepository))?;
    let added_entries = after
        .entries
        .checked_sub(before.entries)
        .ok_or_else(|| refused(Rejection::CorruptRepository))?;
    usage.bytes = usage.bytes.checked_add(added_bytes).ok_or_else(|| budget(Budget::DiskBytes))?;
    usage.entries =
        usage.entries.checked_add(added_entries).ok_or_else(|| budget(Budget::TreeEntries))?;
    if usage.bytes > limit_bytes {
        return Err(budget(Budget::DiskBytes));
    }
    if usage.entries > MAX_DIRECTORY_ENTRIES {
        return Err(budget(Budget::TreeEntries));
    }
    Ok(())
}

#[cfg(debug_assertions)]
pub fn managed_review_account_copy_bytes(
    current: u64,
    added: u64,
    limit_bytes: u64,
) -> Result<u64> {
    let mut usage = DiskUsage { bytes: current, entries: 0 };
    account_copied_object(
        &mut usage,
        DiskUsage { bytes: 0, entries: 0 },
        DiskUsage { bytes: added, entries: 0 },
        limit_bytes,
    )?;
    Ok(usage.bytes)
}

#[cfg(debug_assertions)]
pub fn managed_review_copy_commit_with_budget(
    from: &Repository,
    to: &Repository,
    oid: Oid,
    current_bytes: u64,
    limit_bytes: u64,
) -> Result<u64> {
    let mut usage = DiskUsage { bytes: current_bytes, entries: 0 };
    copy_commit(
        from,
        to,
        oid,
        &ManagedReviewControl::new().with_sandbox_quota(limit_bytes),
        &mut usage,
    )?;
    Ok(usage.bytes)
}

fn install_verified_pack(
    from: &Repository,
    to: &Repository,
    stage: &OwnedFd,
    destination: &OwnedFd,
    request: &ManagedReviewRequest,
    control: &ManagedReviewControl,
) -> Result<()> {
    usage_cache::invalidate(to.path())?;
    let objects = request_objects(from, request, control)?;
    let pack_directory = child_directory(stage, VERIFIED_PACK_DIRECTORY, true)?;
    let mut builder = from.packbuilder().map_err(corrupt)?;
    builder.set_threads(PACK_THREADS);
    builder.set_progress_callback(|_, _, _| control.check().is_ok()).map_err(corrupt)?;
    for oid in objects {
        control.check()?;
        builder.insert_object(oid, None).map_err(corrupt)?;
    }
    let mut indexer =
        git2::Indexer::new(None, &from.path().join(VERIFIED_PACK_DIRECTORY), PACK_FILE_MODE, false)
            .map_err(corrupt)?;
    let pack_budget = control
        .sandbox_bytes
        .checked_sub(usage(stage)?.bytes)
        .ok_or_else(|| budget(Budget::DiskBytes))?;
    let mut written = 0_usize;
    let mut write_failure = None;
    let outcome = builder.foreach(|bytes| {
        let write = (|| {
            control.check()?;
            written = written.checked_add(bytes.len()).ok_or_else(|| budget(Budget::DiskBytes))?;
            if written > MAX_VERIFIED_PACK_BYTES
                || u64::try_from(written).map_err(storage)? > pack_budget
            {
                return Err(budget(Budget::DiskBytes));
            }
            indexer.write_all(bytes).map_err(storage)
        })();
        match write {
            Ok(()) => true,
            Err(error) => {
                write_failure = Some(error);
                false
            }
        }
    });
    if let Some(error) = write_failure {
        return Err(error);
    }
    outcome.map_err(corrupt)?;
    control.check()?;
    let name = indexer.commit().map_err(corrupt)?;
    if !crate::validation::is_full_oid_hex(&name) {
        return Err(refused(Rejection::CorruptRepository));
    }
    let added = usage(&pack_directory)?.bytes;
    if usage(stage)?.bytes.checked_add(added).ok_or_else(|| budget(Budget::DiskBytes))?
        > control.sandbox_bytes
    {
        return Err(budget(Budget::DiskBytes));
    }
    let object_directory = child_directory_relaxed(destination, "objects")?;
    let target_directory = child_directory_relaxed(&object_directory, "pack")?;
    let marker = openat(
        destination,
        PACK_INSTALL_MARKER,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        FILE_MODE,
    )
    .map_err(storage)?;
    File::from(marker).sync_all().map_err(storage)?;
    let mut installed = Vec::new();
    let outcome = (|| {
        for extension in PACK_EXTENSIONS {
            let filename = format!("{PACK_NAME_PREFIX}{name}.{extension}");
            let source = openat(&pack_directory, filename.as_str(), FILE_FLAGS, Mode::empty())
                .map_err(storage)?;
            let mut source = File::from(source);
            if exists(&target_directory, &filename)? {
                let target =
                    openat(&target_directory, filename.as_str(), FILE_FLAGS, Mode::empty())
                        .map_err(storage)?;
                let mut target = File::from(target);
                let mut source_buffer = [0; COPY_BUFFER_BYTES];
                let mut target_buffer = [0; COPY_BUFFER_BYTES];
                loop {
                    control.check()?;
                    let count = source.read(&mut source_buffer).map_err(storage)?;
                    target.read_exact(&mut target_buffer[..count]).map_err(corrupt)?;
                    if source_buffer[..count] != target_buffer[..count] {
                        return Err(refused(Rejection::CorruptRepository));
                    }
                    if count == 0 {
                        if target.read(&mut target_buffer).map_err(storage)? != 0 {
                            return Err(refused(Rejection::CorruptRepository));
                        }
                        break;
                    }
                }
                continue;
            }
            let temporary = format!("{filename}.incoming");
            if exists(&target_directory, &temporary)? {
                unlinkat(&target_directory, temporary.as_str(), AtFlags::empty())
                    .map_err(storage)?;
            }
            let fd = openat(
                &target_directory,
                temporary.as_str(),
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                FILE_MODE,
            )
            .map_err(storage)?;
            let mut target = File::from(fd);
            let copied = std::io::copy(
                &mut source.take(control.sandbox_bytes.saturating_add(1)),
                &mut target,
            )
            .map_err(storage)?;
            if copied > control.sandbox_bytes {
                return Err(budget(Budget::DiskBytes));
            }
            target.sync_all().map_err(storage)?;
            rustix::fs::renameat(
                &target_directory,
                temporary.as_str(),
                &target_directory,
                filename.as_str(),
            )
            .map_err(storage)?;
            installed.push(filename);
        }
        to.odb().map_err(corrupt)?.refresh().map_err(corrupt)?;
        verify_pair(to, request, control)?;
        Ok(())
    })();
    finish_pack_install(outcome, &installed, |filename| {
        unlinkat(&target_directory, filename, AtFlags::empty()).map_err(storage)
    })?;
    unlinkat(destination, PACK_INSTALL_MARKER, AtFlags::empty()).map_err(storage)
}

fn finish_pack_install(
    outcome: Result<()>,
    installed: &[String],
    mut unlink: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    if let Err(original) = outcome {
        for filename in installed {
            if let Err(error) = unlink(filename) {
                eprintln!("{PACK_ROLLBACK_FAILURE}: {error}");
            }
        }
        return Err(original);
    }
    Ok(())
}

#[cfg(debug_assertions)]
pub fn managed_review_finish_pack_install(
    outcome: Result<()>,
    installed: &[String],
    unlink: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    finish_pack_install(outcome, installed, unlink)
}

fn fetch(
    repo: &Repository,
    request: &ManagedReviewRequest,
    credentials: &dyn CredentialSource,
    wanted: &[Oid],
    control: &ManagedReviewControl,
) -> Result<()> {
    usage_cache::invalidate(repo.path())?;
    let cancelled = || control.check().is_err();
    let context = SshContext {
        cancelled: Some(&cancelled),
        ..SshContext::new(repo, crate::GitEnvironmentPolicy::ScrubInherited)
    };
    let session =
        RemoteSession::open(request.remote.url(), credentials, RemoteIntent::Fetch, context)
            .map_err(|_| refused(Rejection::CredentialUnavailable))?;
    let mut remote = repo
        .remote_anonymous(request.remote.url())
        .map_err(|_| refused(Rejection::FetchRefused))?;
    remote
        .set_advertisement_limits(MAX_ADVERTISEMENT_BYTES, MAX_ADVERTISED_REFS)
        .map_err(|_| refused(Rejection::FetchRefused))?;
    let failure = Cell::<Option<Error>>::new(None);
    let totals = Cell::new((0_usize, 0_usize));
    let mut refs: Vec<String> = wanted.iter().map(Oid::to_string).collect();
    for attempt in 0..=MAX_REF_FALLBACKS {
        control.check()?;
        let previous = totals.get();
        let (mut callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Fetch)?;
        callbacks.transfer_progress(|progress| {
            let bytes = previous.0.saturating_add(progress.received_bytes());
            let observed = progress.indexed_objects().max(progress.received_objects());
            let objects = previous.1.saturating_add(observed.max(progress.total_objects()));
            totals.set((bytes, objects));
            match control.check_progress(bytes, objects) {
                Ok(()) => true,
                Err(error) => {
                    failure.set(Some(error));
                    false
                }
            }
        });
        callbacks.sideband_progress(|_| {
            crate::remotes::continue_transport(&|| control.check(), &failure)
        });
        let (mut connect_callbacks, connect_proxy) =
            session.connection_options(&remote, RemoteIntent::Fetch)?;
        connect_callbacks.sideband_progress(|_| {
            crate::remotes::continue_transport(&|| control.check(), &failure)
        });
        let mut connection = match remote.connect_auth_with_checkpoint(
            Direction::Fetch,
            Box::new(connect_callbacks),
            connect_proxy,
            RemoteRedirect::None,
            || crate::remotes::continue_transport(&|| control.check(), &failure),
        ) {
            Ok(connection) => connection,
            Err(error) => {
                if let Some(cause) = failure.take() {
                    return Err(cause);
                }
                control.check()?;
                return Err(managed_fetch_error(session.error(MANAGED_FETCH_OPERATION, error)));
            }
        };
        control.check()?;
        let advertised = match connection.list() {
            Ok(advertised) => advertised,
            Err(_) => {
                if let Some(cause) = failure.take() {
                    return Err(cause);
                }
                control.check()?;
                return Err(refused(Rejection::FetchRefused));
            }
        };
        control.check()?;
        check_advertised_ref_count(advertised.len())?;
        let mut bounded = Vec::with_capacity(advertised.len());
        for reference in advertised {
            let name = catch_unwind(AssertUnwindSafe(|| reference.name()))
                .map_err(|_| refused(Rejection::InvalidLocator))?;
            check_advertised_ref_name(name)?;
            bounded.push((name.to_owned(), reference.oid()));
        }
        let mut options = FetchOptions::new();
        options
            .remote_callbacks(callbacks)
            .depth(request.fetch_depth()?)
            .download_tags(AutotagOption::None)
            .prune(FetchPrune::Off)
            .update_fetchhead(false)
            .follow_redirects(RemoteRedirect::None)
            .proxy_options(proxy);
        let outcome = download_after_advertisement(&bounded, || {
            let (downloaded, closed) = download_and_disconnect(connection.remote(), &refs, options);
            downloaded.and(closed).map_err(|error| session.error(MANAGED_FETCH_OPERATION, error))
        });
        control.check()?;
        if let Some(error) = failure.take() {
            return Err(error);
        }
        match outcome {
            Ok(()) => return verify_pair(repo, request, control),
            Err(error) => {
                if !matches!(error, Error::Git { .. }) {
                    return Err(managed_fetch_error(error));
                }
                if attempt == MAX_REF_FALLBACKS {
                    return Err(refused(Rejection::FetchRefused));
                }
            }
        }
        refs = matching_fallback_refs(request, wanted, &bounded)?;
    }
    Err(refused(Rejection::FetchRefused))
}

fn check_advertised_ref_count(count: usize) -> Result<()> {
    if count > MAX_ADVERTISED_REFS {
        return Err(budget(Budget::ObjectCount));
    }
    Ok(())
}

fn check_advertised_ref_name(name: &str) -> Result<()> {
    if name.len() > MAX_REF_BYTES {
        return Err(refused(Rejection::InvalidLocator));
    }
    Ok(())
}

fn download_after_advertisement<T>(
    advertised: &[(String, Oid)],
    download: impl FnOnce() -> Result<T>,
) -> Result<T> {
    check_advertised_ref_count(advertised.len())?;
    for (name, _) in advertised {
        check_advertised_ref_name(name)?;
    }
    download()
}

#[cfg(debug_assertions)]
pub fn managed_review_download_after_advertisement<T>(
    advertised: &[(String, Oid)],
    download: impl FnOnce() -> Result<T>,
) -> Result<T> {
    download_after_advertisement(advertised, download)
}

fn managed_fetch_error(error: Error) -> Error {
    match error {
        Error::ReviewRepository { .. } => error,
        Error::Authentication { .. } | Error::MissingCredential { .. } => {
            refused(Rejection::CredentialUnavailable)
        }
        Error::Transport { .. } => refused(Rejection::Offline),
        _ => refused(Rejection::FetchRefused),
    }
}

fn matching_fallback_refs(
    request: &ManagedReviewRequest,
    wanted: &[Oid],
    advertised: &[(String, Oid)],
) -> Result<Vec<String>> {
    request.kind()?;
    if wanted.is_empty()
        || wanted.len() > MAX_REQUESTED_COMMITS
        || advertised.len() > MAX_ADVERTISED_REFS
    {
        return Err(budget(Budget::ObjectCount));
    }
    let mut refs = Vec::with_capacity(wanted.len());
    for oid in wanted {
        if *oid != request.base && *oid != request.head {
            return Err(refused(Rejection::IdentityMismatch));
        }
        let candidate = advertised
            .iter()
            .find(|(name, advertised_oid)| {
                *advertised_oid == *oid
                    && name.len() <= MAX_REF_BYTES
                    && git2::Reference::is_valid_name(name)
                    && if *oid == request.head {
                        name == &request.head_ref
                    } else {
                        name.starts_with(LOCAL_BRANCH_REF_PREFIX)
                    }
            })
            .ok_or_else(|| refused(Rejection::MissingCommit))?;
        refs.push(candidate.0.clone());
    }
    Ok(refs)
}

#[cfg(debug_assertions)]
pub fn managed_review_matching_fallback_refs(
    request: &ManagedReviewRequest,
    wanted: &[Oid],
    advertised: &[(String, Oid)],
) -> Result<Vec<String>> {
    matching_fallback_refs(request, wanted, advertised)
}

#[cfg(test)]
#[path = "../tests/unit/managed_review_mutations.rs"]
mod mutation_tests;

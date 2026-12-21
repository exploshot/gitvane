use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use agents::{
    LeaseError, LeaseResult, PublicationPermit, RepositoryLeaseAcquire, RepositoryLeaseBackend,
    RepositoryLeaseControlRecord, RepositoryLeaseFence, RepositoryLeaseGrant,
    RepositoryLeasePermit, RepositoryLeaseStatus,
};
use rustix::fs::{
    AtFlags, FileType, FlockOperation, Mode, OFlags, flock, fstat, open, openat, renameat, unlinkat,
};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_types::agent_runtime::AgentRunId;
use std::fs::File;
use std::io::copy;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const LOCK: &str = "gitvane-lease.lock";
const ARBITER: &str = "gitvane-lease-arbiter";
const TRANSPORT_LOCK: &str = "gitvane-lease-transport";
const CHECKOUT_COORDINATION: &str = "gitvane-lease-checkout-coordination";
pub const BACKUP_RETENTION: usize = 5;
const BACKUP_SUFFIX_BYTES: usize = 8;
const BACKUP_SUFFIX_HEX_DIGITS: usize = BACKUP_SUFFIX_BYTES * 2;
const ARBITER_ATTEMPTS: usize = 50;
const ARBITER_RETRY: std::time::Duration = std::time::Duration::from_millis(10);
const ROTATING_LOCK: &str = "gitvane-lease-rotating";
const CONTROL: &str = "gitvane-lease-control";
const RUN_LOCK: &str = "gitvane-lease-run";
const WORKTREE_LOCK: &str = "gitvane-lease-worktree";
const WORKTREE_KEY_BYTES: usize = 16;
const DROP_UNLOCK_FAILURE: &str = "repository lease drop unlock failed";
pub const LEASE_REINITIALIZED_EVENT: &str = "repository-lease-reinitialized";
static REINITIALIZATION_NOTICE: OnceLock<Arc<dyn Fn(PathBuf) + Send + Sync>> = OnceLock::new();

pub fn set_reinitialization_notice(
    notice: Arc<dyn Fn(PathBuf) + Send + Sync>,
) -> Result<(), Arc<dyn Fn(PathBuf) + Send + Sync>> {
    REINITIALIZATION_NOTICE.set(notice)
}

fn report_reinitialization(backup: PathBuf) {
    if let Some(notice) = REINITIALIZATION_NOTICE.get() {
        notice(backup);
    } else {
        eprintln!("repository lease control reinitialized; backup: {}", backup.display());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryLeaseDiagnosis {
    Healthy,
    Foreign,
    Malformed,
    HalfRemoved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryLeaseRepair {
    pub diagnosis: RepositoryLeaseDiagnosis,
    pub repaired: bool,
    pub backup: Option<PathBuf>,
}
#[cfg(feature = "lease-test-support")]
const CONTENDED_MARKER_ENV: &str = "GITVANE_TEST_LEASE_CONTENDED_MARKER";
fn mode() -> Mode {
    Mode::RUSR | Mode::WUSR
}
const LOCK_SLOT: usize = 2048;
const HEADER: usize = 512;
const FRAME: usize = 8192;
const LOCK_FORMAT: u16 = 1;
const CONTROL_FORMAT: u16 = 1;
const FRAME_FORMAT: u16 = 1;
pub const HANDOFF_FD_ENV: &str = "GITVANE_LEASE_FD";
pub const HANDOFF_FENCE_ENV: &str = "GITVANE_LEASE_FENCE";
pub const HANDOFF_COMMON_ENV: &str = "GITVANE_LEASE_COMMON";

pub struct RepositoryLeaseHandoff {
    descriptor: File,
    fence: u64,
    common: PathBuf,
}
impl RepositoryLeaseHandoff {
    pub fn descriptor(&self) -> i32 {
        self.descriptor.as_raw_fd()
    }
    pub fn fence(&self) -> u64 {
        self.fence
    }
    pub fn common(&self) -> &Path {
        &self.common
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Id {
    dev: u64,
    ino: u64,
}
impl Id {
    fn same_inode(self, other: Self) -> bool {
        self.ino == other.ino
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
enum Stage {
    NoControl,
    Bound(Id),
    Established(Id),
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LockState {
    format: u16,
    version: u16,
    sequence: u64,
    instance: String,
    lock: Id,
    stage: Stage,
}
impl LockState {
    fn successor(&self, stage: Stage) -> LeaseResult<Self> {
        let sequence = self.sequence.checked_add(1).ok_or(LeaseError::GenerationExhausted)?;
        Ok(Self::new(sequence, self.instance.clone(), self.lock, stage))
    }

    fn new(sequence: u64, instance: String, lock: Id, stage: Stage) -> Self {
        Self { format: LOCK_FORMAT, version: LOCK_FORMAT, sequence, instance, lock, stage }
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ControlHeader {
    format: u16,
    version: u16,
    instance: String,
    lock: Id,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    format: u16,
    version: u16,
    sequence: u64,
    instance: String,
    record: RepositoryLeaseControlRecord,
}

#[cfg(feature = "lease-test-support")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepositoryLeaseTestPhase {
    BeforeLockCreate,
    LockCreated,
    NoControlSlotWrittenBeforeFileSync,
    NoControlFileSyncedBeforeDirectorySync,
    NoControlWritten,
    ControlCreated,
    ControlBoundSlotWrittenBeforeFileSync,
    ControlBoundFileSyncedBeforeDirectorySync,
    ControlBoundWritten,
    ControlHeaderFrameWrittenBeforeFileSync,
    ControlWritten,
    EstablishedSlotWrittenBeforeFileSync,
    EstablishedFileSyncedBeforeDirectorySync,
    EstablishedWritten,
    BeforeInactiveFrameWrite,
    InactiveFrameWrittenBeforeFileSync,
    InactiveFrameWritten,
    BeforeReleaseFrameWrite,
    BeforeDropReleaseFrameWrite,
    BeforeReleaseUnlock,
    BeforeBreakUnlock,
    RepositoryLockAcquired,
    AfterRunLeaseCheck,
    BeforeRotationRegularCheck,
    BeforeRotationFileId,
    BeforeRotationControlId,
    BeforeRotationSlotWrite,
    BeforeRotationFileSync,
    BeforeRotationRename,
}
#[cfg(feature = "lease-test-support")]
pub trait RepositoryLeaseTestHook: Send + Sync {
    fn reached(&self, phase: RepositoryLeaseTestPhase);
    fn drop_release_failure(&self, _error: &LeaseError) {}
    fn drop_unlock_failure(&self) -> Option<LeaseError> {
        None
    }
    fn drop_unlock_report(&self, _error: &LeaseError) {}
    fn rotation_failure(&self, _phase: RepositoryLeaseTestPhase) -> Option<LeaseError> {
        None
    }
    fn release_failure(&self, _phase: RepositoryLeaseTestPhase) -> Option<LeaseError> {
        None
    }
    fn publication_unlock_failure(&self) -> Option<LeaseError> {
        None
    }
}

pub struct RepositoryLocalLeaseBackend {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    canonical: PathBuf,
    common: PathBuf,
    directory: Arc<File>,
    directory_id: Id,
    lock_name: String,
    control_name: String,
    rotating_lock_prefix: String,
    run_worktree: bool,
    #[cfg(feature = "lease-test-support")]
    hook: Option<Arc<dyn RepositoryLeaseTestHook>>,
}
pub(crate) struct RepositoryLeaseAcquisitionBarrier {
    lock: File,
    common: PathBuf,
    directory_id: Id,
}

impl RepositoryLeaseAcquisitionBarrier {
    pub(crate) fn release(self) -> LeaseResult<()> {
        flock(&self.lock, FlockOperation::Unlock).map_err(io)
    }
}

impl RepositoryLocalLeaseBackend {
    fn unlink_if_present(&self, name: &str) -> LeaseResult<()> {
        match unlinkat(&*self.directory, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => self.directory.sync_all().map_err(state_error),
            Err(error) => Err(io(error)),
        }
    }

    fn unlink(&self, name: &str) -> LeaseResult<()> {
        unlinkat(&*self.directory, name, AtFlags::empty()).map_err(io)
    }

    fn install_lock(&self, temporary: &str) -> LeaseResult<()> {
        renameat(&*self.directory, temporary, &*self.directory, self.lock_name.as_str()).map_err(io)
    }

    pub fn new(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
    ) -> shared_errors::Result<Self> {
        scope.validate_repository_admission(&admission)?;
        let directory: File = open(
            admission.common(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(directory_unavailable)?
        .into();
        let directory_id = id(&directory).map_err(directory_unavailable)?;
        scope.validate_repository_admission(&admission)?;
        let current: File = open(
            admission.common(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(directory_unavailable)?
        .into();
        if id(&current).map_err(directory_unavailable)? != directory_id {
            return Err(shared_errors::Error::Validation {
                reason: "repository lease directory identity changed".to_owned(),
            });
        }
        Ok(Self {
            canonical: admission.canonical().to_path_buf(),
            common: admission.common().to_path_buf(),
            scope,
            admission,
            directory: Arc::new(directory),
            directory_id,
            lock_name: LOCK.to_owned(),
            control_name: CONTROL.to_owned(),
            rotating_lock_prefix: ROTATING_LOCK.to_owned(),
            run_worktree: false,
            #[cfg(feature = "lease-test-support")]
            hook: None,
        })
    }

    pub(crate) fn for_run_worktree(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        worktree_path: &Path,
    ) -> shared_errors::Result<Self> {
        let invalid = || {
            shared_errors::Error::invalid_agent_run(
                shared_errors::InvalidRequestSite::RunWorktreeInvalid,
            )
        };
        if !worktree_path.is_absolute()
            || worktree_path.parent()
                != Some(admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).as_path())
        {
            return Err(invalid());
        }
        let name = worktree_path.file_name().and_then(|name| name.to_str()).ok_or_else(invalid)?;
        let run_id = AgentRunId::try_from(name.to_owned()).map_err(|_| invalid())?;
        Ok(Self::new(scope, admission)?
            .scoped(worktree_path.to_path_buf(), format!("{RUN_LOCK}-{}", run_id.to_hex())))
    }

    pub(crate) fn for_local_worktree(
        scope: Arc<RepositoryScope>,
        admission: Arc<RepositoryAdmission>,
        canonical: &Path,
    ) -> shared_errors::Result<Self> {
        let canonical = canonical.to_path_buf();
        let key: String = Sha256::digest(canonical.as_os_str().as_bytes())[..WORKTREE_KEY_BYTES]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Self::new(scope, admission)?.scoped(canonical, format!("{WORKTREE_LOCK}-{key}")))
    }

    pub(crate) fn discard_worktree_files(
        scope: &Arc<RepositoryScope>,
        admission: &Arc<RepositoryAdmission>,
        worktree: &Path,
    ) -> shared_errors::Result<()> {
        let backend = Self::for_local_worktree(Arc::clone(scope), Arc::clone(admission), worktree)?;
        let discarded = (|| -> LeaseResult<()> {
            backend.validate()?;
            let _arbiter = arbiter(&backend)?;
            if let Some(lock) = open_existing(
                &backend,
                backend.lock_name.as_str(),
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            )? {
                probe_free(&lock)?;
            }
            for name in [&backend.lock_name, &backend.control_name] {
                backend.unlink_if_present(name)?;
            }
            Ok(())
        })();
        discarded.map_err(crate::lease_gate::lease_error(admission))
    }

    fn scoped(mut self, canonical: PathBuf, prefix: String) -> Self {
        self.canonical = canonical;
        self.lock_name = format!("{prefix}.lock");
        self.control_name = format!("{prefix}-control");
        self.rotating_lock_prefix = format!("{prefix}-rotating");
        self.run_worktree = true;
        self
    }
    #[cfg(feature = "lease-test-support")]
    pub fn with_test_hook(mut self, hook: Arc<dyn RepositoryLeaseTestHook>) -> Self {
        self.hook = Some(hook);
        self
    }
    pub fn diagnose(&self) -> LeaseResult<RepositoryLeaseDiagnosis> {
        self.validate()?;
        let _arbiter = arbiter(self)?;
        diagnose_under_arbiter(self)
    }
    pub fn repair(&self, dry_run: bool) -> LeaseResult<RepositoryLeaseRepair> {
        self.validate()?;
        let _arbiter = arbiter(self)?;
        if dry_run {
            return Ok(RepositoryLeaseRepair {
                diagnosis: diagnose_under_arbiter(self)?,
                repaired: false,
                backup: None,
            });
        }
        repair_under_arbiter(self, false)
    }
    pub fn current_record(&self) -> LeaseResult<Option<RepositoryLeaseControlRecord>> {
        self.validate()?;
        let _arbiter = arbiter(self)?;
        ensure_healthy(self)?;
        let Some((lock, state)) = optional_lock(self)? else {
            return Ok(None);
        };
        if !matches!(state.stage, Stage::Established(_)) {
            return Ok(None);
        }
        let control = existing_control(self)?;
        established(&lock, &state, &control)?;
        Ok(Some(frame(&control, &state.instance, state.lock)?.record))
    }
    pub fn live_record(&self) -> LeaseResult<Option<RepositoryLeaseControlRecord>> {
        self.validate()?;
        let _arbiter = arbiter(self)?;
        self.live_record_under_arbiter()
    }
    pub(crate) fn transport_lock(&self) -> LeaseResult<File> {
        self.validate()?;
        let file: File = openat(
            &*self.directory,
            TRANSPORT_LOCK,
            OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            mode(),
        )
        .map_err(io)?
        .into();
        regular(&file)?;
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(file),
            Err(Errno::WOULDBLOCK) => Err(LeaseError::Occupied),
            Err(error) => Err(io(error)),
        }
    }

    pub(crate) fn acquisition_barrier(&self) -> LeaseResult<RepositoryLeaseAcquisitionBarrier> {
        self.validate()?;
        Ok(RepositoryLeaseAcquisitionBarrier {
            lock: arbiter(self)?,
            common: self.common.clone(),
            directory_id: self.directory_id,
        })
    }
    pub(crate) fn live_record_with_barrier(
        &self,
        barrier: &RepositoryLeaseAcquisitionBarrier,
    ) -> LeaseResult<Option<RepositoryLeaseControlRecord>> {
        if barrier.common != self.common || barrier.directory_id != self.directory_id {
            return Err(LeaseError::AuthorityRefused);
        }
        self.validate()?;
        let recovery = repair_under_arbiter(self, true)?;
        if let Some(backup) = recovery.backup {
            report_reinitialization(backup);
        }
        self.live_record_under_arbiter()
    }
    fn live_record_under_arbiter(&self) -> LeaseResult<Option<RepositoryLeaseControlRecord>> {
        ensure_healthy(self)?;
        let Some((lock, state)) = optional_lock(self)? else {
            return Ok(None);
        };
        if !matches!(state.stage, Stage::Established(_)) {
            return Ok(None);
        }
        let control = existing_control(self)?;
        established(&lock, &state, &control)?;
        let record = frame(&control, &state.instance, state.lock)?.record;
        Ok(held_elsewhere(&lock)?.then_some(record))
    }
    pub(crate) fn retire_broken(&self, lease_id: &str) -> LeaseResult<()> {
        self.validate()?;
        let _arbiter = arbiter(self)?;
        let (lock, state) = existing_lock(self)?;
        let mut control = existing_control(self)?;
        established(&lock, &state, &control)?;
        flock(&control, FlockOperation::LockExclusive).map_err(io)?;
        let old = frame(&control, &state.instance, state.lock)?;
        if old.record.holder().lease_id().to_hex() == lease_id
            && old.record.status() == RepositoryLeaseStatus::Broken
        {
            let record = with_status(&old.record, RepositoryLeaseStatus::Released)?;
            write_frame(&mut control, old, record, self)?;
        }
        flock(&control, FlockOperation::Unlock).map_err(io)
    }
    fn validate(&self) -> LeaseResult<()> {
        self.scope
            .validate_repository_admission(&self.admission)
            .map_err(|_| LeaseError::AuthorityRefused)
    }
    fn check_request(&self, request: &RepositoryLeaseAcquire) -> LeaseResult<()> {
        self.validate()?;
        if request.common_repository_path() == self.common
            && request.worktree_path() == self.canonical
        {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
    fn copy(&self) -> Self {
        Self {
            scope: self.scope.clone(),
            admission: self.admission.clone(),
            canonical: self.canonical.clone(),
            common: self.common.clone(),
            directory: self.directory.clone(),
            directory_id: self.directory_id,
            lock_name: self.lock_name.clone(),
            control_name: self.control_name.clone(),
            rotating_lock_prefix: self.rotating_lock_prefix.clone(),
            run_worktree: self.run_worktree,
            #[cfg(feature = "lease-test-support")]
            hook: self.hook.clone(),
        }
    }
    #[cfg(feature = "lease-test-support")]
    fn phase(&self, phase: RepositoryLeaseTestPhase) {
        if let Some(hook) = &self.hook {
            hook.reached(phase);
        }
    }
    #[cfg(feature = "lease-test-support")]
    fn rotation_checkpoint(&self, phase: RepositoryLeaseTestPhase) -> LeaseResult<()> {
        self.phase(phase);
        match self.hook.as_ref().and_then(|hook| hook.rotation_failure(phase)) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
pub struct RepositoryLocalLeasePermit {
    backend: RepositoryLocalLeaseBackend,
    grant: RepositoryLeaseGrant,
    lock: File,
    coordination_guard: Option<File>,
    control: File,
    instance: String,
    lock_id: Id,
    inherited: bool,
    record_closed: bool,
}
impl RepositoryLocalLeasePermit {
    pub fn enter_held_publication(&self) -> LeaseResult<()> {
        let mut publication = self.enter_publication()?;
        publication.active = false;
        Ok(())
    }
    pub fn held_publication_checkpoint(&self) -> LeaseResult<()> {
        RepositoryLocalPublicationPermit { permit: self, active: false }.checkpoint()
    }
    pub fn release_held_publication(&self) -> LeaseResult<()> {
        RepositoryLocalPublicationPermit { permit: self, active: true }.release()
    }
    pub fn release_checkout_coordination(&mut self) -> LeaseResult<()> {
        if let Some(guard) = &self.coordination_guard {
            flock(guard, FlockOperation::Unlock).map_err(io)?;
        }
        self.coordination_guard = None;
        Ok(())
    }

    fn close_record(&mut self, notify: bool) -> LeaseResult<()> {
        flock(&self.control, FlockOperation::LockExclusive).map_err(io)?;
        if lock_rotated(&self.control, &self.instance, self.lock_id)? {
            return Err(fenced(&self.grant));
        }
        let old = frame(&self.control, &self.instance, self.lock_id)?;
        if old.record != *self.grant.record()
            || old.record.status() != RepositoryLeaseStatus::Active
        {
            return Err(fenced(&self.grant));
        }
        let next = with_status(&old.record, RepositoryLeaseStatus::Released)?;
        #[cfg(feature = "lease-test-support")]
        if notify {
            self.backend.phase(RepositoryLeaseTestPhase::BeforeReleaseFrameWrite);
        }
        #[cfg(feature = "lease-test-support")]
        let release_phase = if notify {
            RepositoryLeaseTestPhase::BeforeReleaseFrameWrite
        } else {
            RepositoryLeaseTestPhase::BeforeDropReleaseFrameWrite
        };
        #[cfg(feature = "lease-test-support")]
        if let Some(error) =
            self.backend.hook.as_ref().and_then(|hook| hook.release_failure(release_phase))
        {
            return Err(error);
        }
        #[cfg(not(feature = "lease-test-support"))]
        let _ = notify;
        write_frame(&mut self.control, old, next, &self.backend)?;
        self.record_closed = true;
        #[cfg(feature = "lease-test-support")]
        if notify {
            self.backend.phase(RepositoryLeaseTestPhase::BeforeReleaseUnlock);
            if let Some(error) = self.backend.hook.as_ref().and_then(|hook| {
                hook.release_failure(RepositoryLeaseTestPhase::BeforeReleaseUnlock)
            }) {
                return Err(error);
            }
        }
        flock(&self.control, FlockOperation::Unlock).map_err(io)
    }
    pub fn handoff(&self) -> LeaseResult<RepositoryLeaseHandoff> {
        let handoff = self.in_process_handoff()?;
        rustix::io::fcntl_setfd(&handoff.descriptor, rustix::io::FdFlags::empty()).map_err(io)?;
        Ok(handoff)
    }
    #[cfg(feature = "lease-test-support")]
    pub fn clone_coordination_guard_for_test(&self) -> LeaseResult<Option<File>> {
        self.coordination_guard.as_ref().map(|file| file.try_clone().map_err(state)).transpose()
    }
    pub fn in_process_handoff(&self) -> LeaseResult<RepositoryLeaseHandoff> {
        self.backend.validate()?;
        let descriptor = self.lock.try_clone().map_err(state)?;
        Ok(RepositoryLeaseHandoff {
            descriptor,
            fence: self.grant.record().fence().get(),
            common: self.backend.common.clone(),
        })
    }
}
impl Drop for RepositoryLocalLeasePermit {
    fn drop(&mut self) {
        if !self.inherited
            && !self.record_closed
            && let Err(error) = self.close_record(false)
        {
            eprintln!("repository lease drop release failed: {error}");
            #[cfg(feature = "lease-test-support")]
            if let Some(hook) = &self.backend.hook {
                hook.drop_release_failure(&error);
            }
        }
        unlock_during_drop(&self.control, &self.backend);
        if !self.inherited {
            unlock_during_drop(&self.lock, &self.backend);
        }
        if let Some(coordination_guard) = &self.coordination_guard {
            unlock_during_drop(coordination_guard, &self.backend);
        }
    }
}
fn unlock_during_drop(file: &File, backend: &RepositoryLocalLeaseBackend) {
    let result = {
        #[cfg(feature = "lease-test-support")]
        if let Some(error) = backend.hook.as_ref().and_then(|hook| hook.drop_unlock_failure()) {
            Err(error)
        } else {
            flock(file, FlockOperation::Unlock).map_err(io)
        }
        #[cfg(not(feature = "lease-test-support"))]
        {
            let _ = backend;
            flock(file, FlockOperation::Unlock).map_err(io)
        }
    };
    if let Err(error) = result {
        eprintln!("{DROP_UNLOCK_FAILURE}: {error}");
        #[cfg(feature = "lease-test-support")]
        if let Some(hook) = &backend.hook {
            hook.drop_unlock_report(&error);
        }
    }
}
pub struct RepositoryLocalPublicationPermit<'a> {
    permit: &'a RepositoryLocalLeasePermit,
    active: bool,
}
impl Drop for RepositoryLocalPublicationPermit<'_> {
    fn drop(&mut self) {
        if self.active {
            unlock_during_drop(&self.permit.control, &self.permit.backend);
        }
    }
}
impl PublicationPermit for RepositoryLocalPublicationPermit<'_> {
    fn checkpoint(&self) -> LeaseResult<()> {
        self.permit.backend.validate()?;
        let (current_lock, _) = existing_lock(&self.permit.backend)?;
        if !self.permit.lock_id.same_inode(id(&current_lock)?) {
            return Err(fenced(&self.permit.grant));
        }
        if !held_elsewhere(&current_lock)? {
            return Err(fenced(&self.permit.grant));
        }
        let frame = frame(&self.permit.control, &self.permit.instance, self.permit.lock_id)?;
        if frame.record == *self.permit.grant.record()
            && frame.record.status() == RepositoryLeaseStatus::Active
        {
            Ok(())
        } else {
            Err(fenced(&self.permit.grant))
        }
    }
    fn release(mut self) -> LeaseResult<()> {
        #[cfg(feature = "lease-test-support")]
        if let Some(error) =
            self.permit.backend.hook.as_ref().and_then(|hook| hook.publication_unlock_failure())
        {
            return Err(error);
        }
        flock(&self.permit.control, FlockOperation::Unlock).map_err(io)?;
        self.active = false;
        Ok(())
    }
}
impl RepositoryLeasePermit for RepositoryLocalLeasePermit {
    type Publication<'a>
        = RepositoryLocalPublicationPermit<'a>
    where
        Self: 'a;
    fn grant(&self) -> &RepositoryLeaseGrant {
        &self.grant
    }
    fn enter_publication(&self) -> LeaseResult<Self::Publication<'_>> {
        self.backend.validate()?;
        match flock(&self.control, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(error) if error == Errno::WOULDBLOCK => return Err(pending(&self.grant)),
            Err(error) => return Err(io(error)),
        }
        let guard = RepositoryLocalPublicationPermit { permit: self, active: true };
        guard.checkpoint()?;
        Ok(guard)
    }
    fn release(mut self) -> LeaseResult<()> {
        if self.inherited {
            return Ok(());
        }
        let validation = self.backend.validate();
        let close = self.close_record(true);
        let release = close.and_then(|()| {
            flock(&self.lock, FlockOperation::Unlock).map_err(io)?;
            if let Some(coordination_guard) = &self.coordination_guard {
                flock(coordination_guard, FlockOperation::Unlock).map_err(io)?;
            }
            Ok(())
        });
        match validation {
            Ok(()) => release,
            Err(error) => Err(error),
        }
    }
}
impl RepositoryLocalLeaseBackend {
    pub(crate) fn try_acquire_with_barrier(
        &self,
        request: RepositoryLeaseAcquire,
        barrier: &RepositoryLeaseAcquisitionBarrier,
    ) -> LeaseResult<RepositoryLocalLeasePermit> {
        self.check_request(&request)?;
        if barrier.common != self.common || barrier.directory_id != self.directory_id {
            return Err(LeaseError::AuthorityRefused);
        }
        let coordination = coordinate_checkout(self, self.run_worktree)?;
        let coordination_guard = if self.run_worktree {
            let mut checkout = self.copy();
            checkout.canonical = self.admission.canonical().to_path_buf();
            checkout.lock_name = LOCK.to_owned();
            checkout.control_name = CONTROL.to_owned();
            checkout.rotating_lock_prefix = ROTATING_LOCK.to_owned();
            checkout.run_worktree = false;
            let recovery = repair_under_arbiter(&checkout, true)?;
            if let Some(backup) = recovery.backup {
                report_reinitialization(backup);
            }
            ensure_healthy(&checkout)?;
            let (lock, state) = lock_state(&checkout, request.holder().lease_id().to_hex())?;
            match flock(&lock, FlockOperation::NonBlockingLockShared) {
                Ok(()) => Some(coordination),
                Err(error) if error == Errno::WOULDBLOCK => {
                    if !matches!(&state.stage, Stage::Established(_)) {
                        return Err(LeaseError::Occupied);
                    }
                    let control = existing_control(&checkout)?;
                    established(&lock, &state, &control)?;
                    let incumbent = frame(&control, &state.instance, state.lock)?;
                    if incumbent.record.status() != RepositoryLeaseStatus::Active {
                        return Err(LeaseError::Occupied);
                    }
                    return Err(occupied(&incumbent.record));
                }
                Err(error) => return Err(io(error)),
            }
        } else {
            None
        };
        let recovery = repair_under_arbiter(self, true)?;
        if let Some(backup) = recovery.backup {
            report_reinitialization(backup);
        }
        ensure_healthy(self)?;
        let (mut lock, state) = lock_state(self, request.holder().lease_id().to_hex())?;
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {
                #[cfg(feature = "lease-test-support")]
                self.phase(RepositoryLeaseTestPhase::RepositoryLockAcquired);
            }
            Err(error) if error == Errno::WOULDBLOCK => {
                #[cfg(feature = "lease-test-support")]
                if let Some(path) = std::env::var_os(CONTENDED_MARKER_ENV) {
                    std::fs::write(path, b"").map_err(|_| LeaseError::StateUnavailable)?;
                }
                if !matches!(&state.stage, Stage::Established(_)) {
                    return Err(LeaseError::Occupied);
                }
                let mut control = existing_control(self)?;
                established(&lock, &state, &control)?;
                let incumbent = frame(&control, &state.instance, state.lock)?;
                if incumbent.record.status() != RepositoryLeaseStatus::Active {
                    if incumbent.record.status() != RepositoryLeaseStatus::Broken {
                        return Err(LeaseError::Occupied);
                    }
                    flock(&control, FlockOperation::LockExclusive).map_err(io)?;
                    let current = frame(&control, &state.instance, state.lock)?;
                    if current.record.status() != RepositoryLeaseStatus::Broken {
                        return Err(LeaseError::Occupied);
                    }
                    rotate_broken_lock(self, &state, &mut control)?;
                    flock(&control, FlockOperation::Unlock).map_err(io)?;
                    drop(lock);
                    let (replacement, replacement_state) = existing_lock(self)?;
                    lock = replacement;
                    flock(&lock, FlockOperation::NonBlockingLockExclusive).map_err(io)?;
                    return self.acquire_held(request, lock, replacement_state, coordination_guard);
                }
                return Err(occupied(&incumbent.record));
            }
            Err(error) => return Err(io(error)),
        }
        self.acquire_held(request, lock, state, coordination_guard)
    }
}
impl RepositoryLeaseBackend for RepositoryLocalLeaseBackend {
    type Permit = RepositoryLocalLeasePermit;
    fn try_acquire(&self, request: RepositoryLeaseAcquire) -> LeaseResult<Self::Permit> {
        let barrier = self.acquisition_barrier()?;
        self.try_acquire_with_barrier(request, &barrier)
    }
    fn inspect(&self, common: &Path) -> LeaseResult<RepositoryLeaseControlRecord> {
        self.validate()?;
        if common != self.common {
            return Err(LeaseError::AuthorityRefused);
        }
        let _arbiter = arbiter(self)?;
        ensure_healthy(self)?;
        let (lock, state) = existing_lock(self)?;
        let control = existing_control(self)?;
        established(&lock, &state, &control)?;
        Ok(frame(&control, &state.instance, state.lock)?.record)
    }
    fn break_lease(&self, grant: &RepositoryLeaseGrant) -> LeaseResult<()> {
        self.validate()?;
        if grant.common_repository_path() != self.common {
            return Err(LeaseError::AuthorityRefused);
        }
        let _arbiter = arbiter(self).map_err(|error| match error {
            LeaseError::Occupied => pending(grant),
            error => error,
        })?;
        ensure_healthy(self)?;
        let _coordination = if self.run_worktree {
            None
        } else {
            Some(coordinate_checkout(self, false).map_err(|error| match error {
                LeaseError::CheckoutCoordinationOccupied => pending(grant),
                error => error,
            })?)
        };
        let (lock, state) = existing_lock(self)?;
        let mut control = existing_control(self)?;
        established(&lock, &state, &control)?;
        match flock(&control, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(error) if error == Errno::WOULDBLOCK => return Err(pending(grant)),
            Err(error) => return Err(io(error)),
        }
        let old = frame(&control, &state.instance, state.lock)?;
        if old.record != *grant.record() || old.record.status() != RepositoryLeaseStatus::Active {
            return Err(fenced(grant));
        }
        let record = with_status(&old.record, RepositoryLeaseStatus::Broken)?;
        write_frame(&mut control, old, record, self)?;
        rotate_broken_lock(self, &state, &mut control)?;
        #[cfg(feature = "lease-test-support")]
        self.phase(RepositoryLeaseTestPhase::BeforeBreakUnlock);
        flock(&control, FlockOperation::Unlock).map_err(io)
    }
}
impl RepositoryLocalLeaseBackend {
    fn acquire_held(
        &self,
        request: RepositoryLeaseAcquire,
        lock: File,
        state: LockState,
        coordination_guard: Option<File>,
    ) -> LeaseResult<RepositoryLocalLeasePermit> {
        let held = lock.try_clone().map_err(|_| LeaseError::StateUnavailable)?;
        match self.acquire_locked(request, lock, state, coordination_guard) {
            Ok(permit) => Ok(permit),
            Err(error) => {
                flock(&held, FlockOperation::Unlock).map_err(io)?;
                Err(error)
            }
        }
    }
    fn acquire_locked(
        &self,
        request: RepositoryLeaseAcquire,
        mut lock: File,
        state: LockState,
        coordination_guard: Option<File>,
    ) -> LeaseResult<RepositoryLocalLeasePermit> {
        let (mut control, initialized, state) = control_state(self, &mut lock, state)?;
        if initialized {
            established(&lock, &state, &control)?;
        }
        flock(&control, FlockOperation::LockExclusive).map_err(io)?;
        let old =
            if initialized { Some(frame(&control, &state.instance, state.lock)?) } else { None };
        let fence = match old.as_ref() {
            Some(frame) => {
                frame.record.fence().get().checked_add(1).ok_or(LeaseError::GenerationExhausted)?
            }
            None => 1,
        };
        let record = RepositoryLeaseControlRecord::new(
            request.holder().clone(),
            request.worktree_path().to_path_buf(),
            RepositoryLeaseFence::new(fence)?,
            RepositoryLeaseStatus::Active,
        )?;
        if let Some(old) = old {
            #[cfg(feature = "lease-test-support")]
            self.phase(RepositoryLeaseTestPhase::BeforeInactiveFrameWrite);
            write_frame(&mut control, old, record.clone(), self)?;
            #[cfg(feature = "lease-test-support")]
            self.phase(RepositoryLeaseTestPhase::InactiveFrameWritten);
        } else {
            initial_control(&mut control, &state, record.clone(), self)?;
            #[cfg(feature = "lease-test-support")]
            self.phase(RepositoryLeaseTestPhase::ControlWritten);
            self.directory.sync_all().map_err(|_| LeaseError::StateUnavailable)?;
            establish(&mut lock, &state, &self.directory, self)?;
            #[cfg(feature = "lease-test-support")]
            self.phase(RepositoryLeaseTestPhase::EstablishedWritten);
        }
        flock(&control, FlockOperation::Unlock).map_err(io)?;
        Ok(RepositoryLocalLeasePermit {
            backend: self.copy(),
            grant: RepositoryLeaseGrant::new(self.common.clone(), record)?,
            lock,
            coordination_guard,
            control,
            instance: state.instance,
            lock_id: state.lock,
            inherited: false,
            record_closed: false,
        })
    }
}
impl RepositoryLocalLeaseBackend {
    pub fn inherit(
        &self,
        descriptor: i32,
        fence: u64,
        common: &Path,
    ) -> LeaseResult<RepositoryLocalLeasePermit> {
        self.validate()?;
        if common != self.common || fence == 0 || descriptor < 0 {
            return Err(LeaseError::AuthorityRefused);
        }
        let duplicated = unsafe { libc::fcntl(descriptor, libc::F_DUPFD_CLOEXEC, 0) };
        if duplicated < 0 {
            return Err(LeaseError::AuthorityRefused);
        }
        let lock = unsafe { File::from_raw_fd(duplicated) };
        let (independent, state) = existing_lock(self)?;
        if id(&lock)? != id(&independent)? {
            return Err(LeaseError::AuthorityRefused);
        }
        if !held_elsewhere(&independent)? {
            return Err(LeaseError::Fenced);
        }
        flock(&lock, FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| LeaseError::AuthorityRefused)?;
        let control = existing_control(self)?;
        established(&independent, &state, &control)?;
        let record = frame(&control, &state.instance, state.lock)?.record;
        if record.status() != RepositoryLeaseStatus::Active || record.fence().get() != fence {
            return Err(LeaseError::Fenced);
        }
        let grant = RepositoryLeaseGrant::new(self.common.clone(), record)?;
        Ok(RepositoryLocalLeasePermit {
            backend: self.copy(),
            grant,
            lock,
            coordination_guard: None,
            control,
            instance: state.instance,
            lock_id: state.lock,
            inherited: true,
            record_closed: false,
        })
    }
}
fn diagnose_under_arbiter(
    backend: &RepositoryLocalLeaseBackend,
) -> LeaseResult<RepositoryLeaseDiagnosis> {
    let lock_file = open_existing(
        backend,
        backend.lock_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
    )?;
    let control_file = open_existing(
        backend,
        backend.control_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
    )?;
    let Some(lock_file) = lock_file else {
        return Ok(match (control_file.is_some(), backend.run_worktree) {
            (false, _) => RepositoryLeaseDiagnosis::Healthy,
            (true, true) => RepositoryLeaseDiagnosis::HalfRemoved,
            (true, false) => RepositoryLeaseDiagnosis::Malformed,
        });
    };
    regular(&lock_file)?;
    let lock_stat = fstat(&lock_file).map_err(io)?;
    let state = match lock(&lock_file) {
        Ok(state) => state,
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. }) => {
            return Ok(RepositoryLeaseDiagnosis::Malformed);
        }
        Err(error) => return Err(error),
    };
    let foreign_lock = state.lock != id(&lock_file)?;
    let local_lock = !foreign_lock && lock_stat.st_nlink == 1;
    match &state.stage {
        Stage::NoControl => {
            return Ok(match (foreign_lock, local_lock, control_file.is_none()) {
                (true, _, true) => RepositoryLeaseDiagnosis::Foreign,
                (false, true, true) => RepositoryLeaseDiagnosis::Healthy,
                _ => RepositoryLeaseDiagnosis::Malformed,
            });
        }
        Stage::Bound(expected) => {
            return match control_file.as_ref() {
                Some(control) if foreign_lock => {
                    regular(control)?;
                    Ok(RepositoryLeaseDiagnosis::Foreign)
                }
                Some(control) if local_lock && *expected == id(control)? => {
                    regular(control)?;
                    Ok(if fstat(control).map_err(io)?.st_nlink == 1 {
                        RepositoryLeaseDiagnosis::Healthy
                    } else {
                        RepositoryLeaseDiagnosis::Malformed
                    })
                }
                _ => Ok(RepositoryLeaseDiagnosis::Malformed),
            };
        }
        Stage::Established(_) => {}
    }
    let Some(control_file) = control_file else {
        return Ok(if foreign_lock {
            RepositoryLeaseDiagnosis::Foreign
        } else {
            RepositoryLeaseDiagnosis::Malformed
        });
    };
    regular(&control_file)?;
    let header: ControlHeader = match get(&control_file, 0, HEADER) {
        Ok(header) => header,
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. }) => {
            return Ok(RepositoryLeaseDiagnosis::Malformed);
        }
        Err(error) => return Err(error),
    };
    let frame: Frame = match select(&control_file, HEADER, FRAME) {
        Ok(frame) => frame,
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. }) => {
            return Ok(RepositoryLeaseDiagnosis::Malformed);
        }
        Err(error) => return Err(error),
    };
    if let Err(error) = frame.record.encode() {
        return match error {
            LeaseError::RepositoryLeaseMalformedControlRecord { .. } => {
                Ok(RepositoryLeaseDiagnosis::Malformed)
            }
            error => Err(error),
        };
    }
    if header.format != CONTROL_FORMAT
        || header.version != CONTROL_FORMAT
        || frame.format != FRAME_FORMAT
        || frame.version != FRAME_FORMAT
        || header.instance != state.instance
        || frame.instance != state.instance
    {
        return Ok(RepositoryLeaseDiagnosis::Malformed);
    }
    let Stage::Established(expected_control) = &state.stage else {
        return Ok(RepositoryLeaseDiagnosis::Malformed);
    };
    let own_run_worktree =
        backend.run_worktree && frame.record.worktree_path() == backend.canonical;
    let own_repository = own_run_worktree
        || recorded_worktree_belongs(frame.record.worktree_path(), &backend.common);
    if header.lock != state.lock {
        Ok(RepositoryLeaseDiagnosis::Malformed)
    } else if foreign_lock || !own_repository {
        Ok(RepositoryLeaseDiagnosis::Foreign)
    } else if *expected_control != id(&control_file)?
        || !local_lock
        || fstat(&control_file).map_err(io)?.st_nlink != 1
    {
        Ok(RepositoryLeaseDiagnosis::Malformed)
    } else {
        Ok(RepositoryLeaseDiagnosis::Healthy)
    }
}

fn recorded_worktree_belongs(worktree: &Path, common: &Path) -> bool {
    let Some(path) = worktree.to_str() else {
        return false;
    };
    match git_engine::repository_identity(path) {
        Ok(identity) => identity == common,
        Err(_) => matches!(worktree.try_exists(), Ok(false)),
    }
}

fn backup_stamp(name: &str, prefix: &str) -> Option<u128> {
    let (stamp, suffix) = name.strip_prefix(prefix)?.split_once('-')?;
    let suffix_valid = suffix.len() == BACKUP_SUFFIX_HEX_DIGITS
        && suffix.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    let stamp_valid = !stamp.is_empty() && stamp.bytes().all(|byte| byte.is_ascii_digit());
    if suffix_valid && stamp_valid { stamp.parse().ok() } else { None }
}

fn prune_backups(
    backend: &RepositoryLocalLeaseBackend,
    source_name: &str,
    written: &str,
) -> LeaseResult<()> {
    let prefix = format!("{source_name}.backup-");
    let mut stamped: Vec<(u128, String)> = Vec::new();
    for entry in std::fs::read_dir(&backend.common).map_err(state_error)? {
        let entry = entry.map_err(state_error)?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name == written || !entry.file_type().map_err(state_error)?.is_file() {
            continue;
        }
        if let Some(stamp) = backup_stamp(name, prefix.as_str()) {
            stamped.push((stamp, name.to_owned()));
        }
    }
    stamped.sort_unstable();
    let excess = stamped.len().saturating_sub(BACKUP_RETENTION.saturating_sub(1));
    for (_, name) in stamped.iter().take(excess) {
        backend.unlink(name)?;
    }
    Ok(())
}

fn probe_free(file: &File) -> LeaseResult<()> {
    match flock(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(()),
        Err(Errno::WOULDBLOCK) => Err(LeaseError::Occupied),
        Err(error) => Err(io(error)),
    }
}

fn remove_orphan_control(backend: &RepositoryLocalLeaseBackend) -> LeaseResult<()> {
    backend.unlink_if_present(backend.control_name.as_str())
}

fn held_elsewhere(file: &File) -> LeaseResult<bool> {
    match flock(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            flock(file, FlockOperation::Unlock).map_err(io)?;
            Ok(false)
        }
        Err(Errno::WOULDBLOCK) => Ok(true),
        Err(error) => Err(io(error)),
    }
}

fn directory_unavailable<E>(_: E) -> shared_errors::Error {
    shared_errors::Error::Validation { reason: "repository lease directory unavailable".to_owned() }
}

fn ensure_healthy(backend: &RepositoryLocalLeaseBackend) -> LeaseResult<()> {
    match diagnose_under_arbiter(backend)? {
        RepositoryLeaseDiagnosis::Healthy => Ok(()),
        RepositoryLeaseDiagnosis::HalfRemoved => remove_orphan_control(backend),
        RepositoryLeaseDiagnosis::Foreign => Err(LeaseError::RepositoryLeaseForeignControlRecord),
        RepositoryLeaseDiagnosis::Malformed => Err(malformed()),
    }
}

fn repair_under_arbiter(
    backend: &RepositoryLocalLeaseBackend,
    foreign_only: bool,
) -> LeaseResult<RepositoryLeaseRepair> {
    let diagnosis = diagnose_under_arbiter(backend)?;
    if diagnosis == RepositoryLeaseDiagnosis::Healthy
        || foreign_only && diagnosis != RepositoryLeaseDiagnosis::Foreign
    {
        return Ok(RepositoryLeaseRepair { diagnosis, repaired: false, backup: None });
    }
    if diagnosis == RepositoryLeaseDiagnosis::HalfRemoved {
        remove_orphan_control(backend)?;
        return Ok(RepositoryLeaseRepair { diagnosis, repaired: true, backup: None });
    }
    let lock_file = open_existing(
        backend,
        backend.lock_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
    )?;
    if let Some(lock_file) = &lock_file {
        regular(lock_file)?;
        probe_free(lock_file)?;
    }
    let diagnosis = diagnose_under_arbiter(backend)?;
    if diagnosis == RepositoryLeaseDiagnosis::Healthy
        || foreign_only && diagnosis != RepositoryLeaseDiagnosis::Foreign
    {
        if let Some(lock_file) = &lock_file {
            flock(lock_file, FlockOperation::Unlock).map_err(io)?;
        }
        return Ok(RepositoryLeaseRepair { diagnosis, repaired: false, backup: None });
    }
    let lock_stat = lock_file.as_ref().map(fstat).transpose().map_err(io)?;
    let lock_id = lock_file.as_ref().map(id).transpose()?;
    let control_file = open_existing(
        backend,
        backend.control_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
    )?;
    if let Some(control) = &control_file {
        regular(control)?;
        let control_stat = fstat(control).map_err(io)?;
        if control_stat.st_nlink > 1 {
            probe_free(control)?;
            if lock_stat.as_ref().is_none_or(|stat| stat.st_nlink == 1) {
                let frame: Frame = match select(control, HEADER, FRAME) {
                    Ok(frame) => frame,
                    Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. }) => {
                        return Err(LeaseError::Occupied);
                    }
                    Err(error) => return Err(error),
                };
                if frame.record.status() == RepositoryLeaseStatus::Active {
                    return Err(LeaseError::Occupied);
                }
            }
        }
    }
    let lock_backup =
        if lock_file.is_some() { backup_file(backend, backend.lock_name.as_str())? } else { None };
    let control_backup = backup_file(backend, backend.control_name.as_str())?;
    let remove_control = control_backup.is_some();
    let backup = control_backup.or(lock_backup);
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|_| LeaseError::RandomUnavailable)?;
    let instance = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let temporary = format!("{}-repair-{suffix}", backend.rotating_lock_prefix);
    let replacement: File = openat(
        &*backend.directory,
        temporary.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    )
    .map_err(io)?
    .into();
    let mut replacement = replacement;
    regular(&replacement)?;
    flock(&replacement, FlockOperation::NonBlockingLockExclusive).map_err(io)?;
    let state = LockState::new(1, instance, id(&replacement)?, Stage::NoControl);
    let prepared = (|| -> LeaseResult<()> {
        let current_lock = open_existing(
            backend,
            backend.lock_name.as_str(),
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        )?;
        if current_lock.as_ref().map(id).transpose()? != lock_id {
            return Err(LeaseError::StateUnavailable);
        }
        put(&mut replacement, 0, LOCK_SLOT, &state)?;
        put(&mut replacement, LOCK_SLOT, LOCK_SLOT, &state)?;
        replacement.sync_all().map_err(state_error)?;
        backend.install_lock(&temporary)
    })();
    if let Err(error) = prepared {
        backend.unlink(temporary.as_str())?;
        return Err(error);
    }
    if remove_control {
        backend.unlink(backend.control_name.as_str())?;
    }
    backend.directory.sync_all().map_err(state_error)?;
    flock(&replacement, FlockOperation::Unlock).map_err(io)?;
    if let Some(lock_file) = &lock_file {
        flock(lock_file, FlockOperation::Unlock).map_err(io)?;
    }
    Ok(RepositoryLeaseRepair { diagnosis, repaired: true, backup })
}

fn backup_file(
    backend: &RepositoryLocalLeaseBackend,
    source_name: &str,
) -> LeaseResult<Option<PathBuf>> {
    let Some(control) =
        open_existing(backend, source_name, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW)?
    else {
        return Ok(None);
    };
    regular(&control)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(state_error)?.as_nanos();
    let mut random = [0_u8; BACKUP_SUFFIX_BYTES];
    getrandom::fill(&mut random).map_err(|_| LeaseError::RandomUnavailable)?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let name = format!("{source_name}.backup-{stamp}-{suffix}");
    let backup: File = openat(
        &*backend.directory,
        name.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    )
    .map_err(io)?
    .into();
    let copied = (|| -> LeaseResult<()> {
        let mut source = control;
        let mut destination = backup;
        copy(&mut source, &mut destination).map_err(state_error)?;
        destination.sync_all().map_err(state_error)
    })();
    if let Err(error) = copied {
        backend.unlink(name.as_str())?;
        return Err(error);
    }
    backend.directory.sync_all().map_err(state_error)?;
    prune_backups(backend, source_name, name.as_str())?;
    Ok(Some(backend.common.join(name)))
}

fn occupied(record: &RepositoryLeaseControlRecord) -> LeaseError {
    LeaseError::RepositoryLeaseOccupied {
        worktree: record.worktree_path().to_path_buf(),
        owner: record.holder().owner().to_owned(),
        task_id: record.holder().task_id().to_owned(),
    }
}
fn state_error<T>(_error: T) -> LeaseError {
    LeaseError::StateUnavailable
}
fn with_status(
    record: &RepositoryLeaseControlRecord,
    status: RepositoryLeaseStatus,
) -> LeaseResult<RepositoryLeaseControlRecord> {
    RepositoryLeaseControlRecord::new(
        record.holder().clone(),
        record.worktree_path().to_path_buf(),
        record.fence(),
        status,
    )
}
fn arbiter(backend: &RepositoryLocalLeaseBackend) -> LeaseResult<File> {
    let file: File = openat(
        &*backend.directory,
        ARBITER,
        OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    )
    .map_err(io)?
    .into();
    regular(&file)?;
    for _ in 0..ARBITER_ATTEMPTS {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(file),
            Err(error) if error == Errno::WOULDBLOCK => std::thread::sleep(ARBITER_RETRY),
            Err(error) => return Err(io(error)),
        }
    }
    Err(LeaseError::Occupied)
}
fn coordinate_checkout(backend: &RepositoryLocalLeaseBackend, run: bool) -> LeaseResult<File> {
    let file: File = openat(
        &*backend.directory,
        CHECKOUT_COORDINATION,
        OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    )
    .map_err(io)?
    .into();
    regular(&file)?;
    let operation = if run {
        FlockOperation::NonBlockingLockShared
    } else {
        FlockOperation::NonBlockingLockExclusive
    };
    match flock(&file, operation) {
        Ok(()) => Ok(file),
        Err(error) if error == Errno::WOULDBLOCK => Err(LeaseError::CheckoutCoordinationOccupied),
        Err(error) => Err(io(error)),
    }
}
fn rotate_broken_lock(
    backend: &RepositoryLocalLeaseBackend,
    lock_state: &LockState,
    control: &mut File,
) -> LeaseResult<()> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| LeaseError::RandomUnavailable)?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let temporary = format!("{}-{suffix}", backend.rotating_lock_prefix);
    let file: File = openat(
        &*backend.directory,
        temporary.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    )
    .map_err(io)?
    .into();
    let prepared = (|| -> LeaseResult<Id> {
        #[cfg(feature = "lease-test-support")]
        backend.rotation_checkpoint(RepositoryLeaseTestPhase::BeforeRotationRegularCheck)?;
        regular(&file)?;
        let mut replacement = file;
        #[cfg(feature = "lease-test-support")]
        backend.rotation_checkpoint(RepositoryLeaseTestPhase::BeforeRotationFileId)?;
        let replacement_id = id(&replacement)?;
        #[cfg(feature = "lease-test-support")]
        backend.rotation_checkpoint(RepositoryLeaseTestPhase::BeforeRotationControlId)?;
        let control_id = id(control)?;
        let next = LockState::new(
            1,
            lock_state.instance.clone(),
            replacement_id,
            Stage::Established(control_id),
        );
        #[cfg(feature = "lease-test-support")]
        backend.rotation_checkpoint(RepositoryLeaseTestPhase::BeforeRotationSlotWrite)?;
        put(&mut replacement, 0, LOCK_SLOT, &next)?;
        #[cfg(feature = "lease-test-support")]
        backend.rotation_checkpoint(RepositoryLeaseTestPhase::BeforeRotationFileSync)?;
        replacement.sync_all().map_err(state)?;
        #[cfg(feature = "lease-test-support")]
        backend.rotation_checkpoint(RepositoryLeaseTestPhase::BeforeRotationRename)?;
        backend.install_lock(&temporary)?;
        Ok(replacement_id)
    })();
    let replacement_id = match prepared {
        Ok(replacement_id) => replacement_id,
        Err(error) => {
            backend.unlink(temporary.as_str())?;
            return Err(error);
        }
    };
    backend.directory.sync_all().map_err(state)?;
    put(
        control,
        0,
        HEADER,
        &ControlHeader {
            format: CONTROL_FORMAT,
            version: CONTROL_FORMAT,
            instance: lock_state.instance.clone(),
            lock: replacement_id,
        },
    )?;
    control.sync_all().map_err(state)
}
fn lock_state(
    backend: &RepositoryLocalLeaseBackend,
    instance: String,
) -> LeaseResult<(File, LockState)> {
    match openat(
        &*backend.directory,
        backend.lock_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    ) {
        Ok(file) => {
            let file: File = file.into();
            regular(&file)?;
            let state = lock(&file)?;
            if state.lock != id(&file)? {
                return Err(LeaseError::RepositoryLeaseForeignControlRecord);
            }
            Ok((file.try_clone().map_err(|_| LeaseError::StateUnavailable)?, state))
        }
        Err(error) if error == Errno::NOENT => {
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::BeforeLockCreate);
            let file = openat(
                &*backend.directory,
                backend.lock_name.as_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                mode(),
            )
            .map_err(io)?;
            let mut file: File = file.into();
            regular(&file)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::LockCreated);
            let state = LockState::new(1, instance, id(&file)?, Stage::NoControl);
            put(&mut file, 0, LOCK_SLOT, &state)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::NoControlSlotWrittenBeforeFileSync);
            file.sync_all().map_err(|_| LeaseError::StateUnavailable)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::NoControlFileSyncedBeforeDirectorySync);
            backend.directory.sync_all().map_err(|_| LeaseError::StateUnavailable)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::NoControlWritten);
            Ok((file, state))
        }
        Err(error) => Err(io(error)),
    }
}
fn existing_lock(backend: &RepositoryLocalLeaseBackend) -> LeaseResult<(File, LockState)> {
    optional_lock(backend)?.ok_or(LeaseError::StateUnavailable)
}
fn open_existing(
    backend: &RepositoryLocalLeaseBackend,
    name: &str,
    flags: OFlags,
) -> LeaseResult<Option<File>> {
    match openat(&*backend.directory, name, flags, mode()) {
        Ok(file) => Ok(Some(file.into())),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(io(error)),
    }
}
fn optional_lock(backend: &RepositoryLocalLeaseBackend) -> LeaseResult<Option<(File, LockState)>> {
    let Some(file) = open_existing(
        backend,
        backend.lock_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
    )?
    else {
        return Ok(None);
    };
    regular(&file)?;
    let state = lock(&file)?;
    if state.lock == id(&file)? {
        Ok(Some((file, state)))
    } else {
        Err(LeaseError::RepositoryLeaseForeignControlRecord)
    }
}
fn control_state(
    backend: &RepositoryLocalLeaseBackend,
    lock_file: &mut File,
    state: LockState,
) -> LeaseResult<(File, bool, LockState)> {
    match state.stage {
        Stage::Established(expected) => {
            let control = existing_control(backend)?;
            if expected.same_inode(id(&control)?) {
                Ok((control, true, state))
            } else {
                Err(malformed())
            }
        }
        Stage::NoControl => {
            let file = openat(
                &*backend.directory,
                backend.control_name.as_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                mode(),
            )
            .map_err(io)?;
            let file: File = file.into();
            regular(&file)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::ControlCreated);
            let next = state.successor(Stage::Bound(id(&file)?))?;
            next_lock(lock_file, &state, &next)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::ControlBoundSlotWrittenBeforeFileSync);
            lock_file.sync_all().map_err(|_| LeaseError::StateUnavailable)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::ControlBoundFileSyncedBeforeDirectorySync);
            backend.directory.sync_all().map_err(|_| LeaseError::StateUnavailable)?;
            #[cfg(feature = "lease-test-support")]
            backend.phase(RepositoryLeaseTestPhase::ControlBoundWritten);
            Ok((file, false, next))
        }
        Stage::Bound(expected) => {
            let control = existing_control(backend)?;
            if expected.same_inode(id(&control)?) {
                Ok((control, false, state))
            } else {
                Err(malformed())
            }
        }
    }
}
fn existing_control(backend: &RepositoryLocalLeaseBackend) -> LeaseResult<File> {
    let file = openat(
        &*backend.directory,
        backend.control_name.as_str(),
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        mode(),
    )
    .map_err(io)?;
    let file: File = file.into();
    regular(&file)?;
    Ok(file)
}
fn establish(
    lock_file: &mut File,
    state: &LockState,
    directory: &File,
    _backend: &RepositoryLocalLeaseBackend,
) -> LeaseResult<()> {
    let expected = match &state.stage {
        Stage::Bound(value) => *value,
        _ => return Err(malformed()),
    };
    let next = state.successor(Stage::Established(expected))?;
    next_lock(lock_file, state, &next)?;
    #[cfg(feature = "lease-test-support")]
    _backend.phase(RepositoryLeaseTestPhase::EstablishedSlotWrittenBeforeFileSync);
    lock_file.sync_all().map_err(|_| LeaseError::StateUnavailable)?;
    #[cfg(feature = "lease-test-support")]
    _backend.phase(RepositoryLeaseTestPhase::EstablishedFileSyncedBeforeDirectorySync);
    directory.sync_all().map_err(|_| LeaseError::StateUnavailable)
}
fn established(lock_file: &File, state: &LockState, control: &File) -> LeaseResult<()> {
    match &state.stage {
        Stage::Established(expected)
            if expected.same_inode(id(control)?) && state.lock.same_inode(id(lock_file)?) =>
        {
            let header: ControlHeader = get(control, 0, HEADER)?;
            if header.format == CONTROL_FORMAT
                && header.version == CONTROL_FORMAT
                && header.instance == state.instance
                && header.lock.same_inode(state.lock)
            {
                Ok(())
            } else {
                Err(malformed())
            }
        }
        _ => Err(malformed()),
    }
}
fn initial_control(
    file: &mut File,
    state: &LockState,
    record: RepositoryLeaseControlRecord,
    _backend: &RepositoryLocalLeaseBackend,
) -> LeaseResult<()> {
    put(
        file,
        0,
        HEADER,
        &ControlHeader {
            format: CONTROL_FORMAT,
            version: CONTROL_FORMAT,
            instance: state.instance.clone(),
            lock: state.lock,
        },
    )?;
    put(
        file,
        HEADER,
        FRAME,
        &Frame {
            format: FRAME_FORMAT,
            version: FRAME_FORMAT,
            sequence: 1,
            instance: state.instance.clone(),
            record,
        },
    )?;
    #[cfg(feature = "lease-test-support")]
    _backend.phase(RepositoryLeaseTestPhase::ControlHeaderFrameWrittenBeforeFileSync);
    file.sync_all().map_err(|_| LeaseError::StateUnavailable)
}
fn lock(file: &File) -> LeaseResult<LockState> {
    let state: LockState = select(file, 0, LOCK_SLOT)?;
    if state.format == LOCK_FORMAT && state.version == LOCK_FORMAT {
        Ok(state)
    } else {
        Err(malformed())
    }
}
fn lock_rotated(file: &File, instance: &str, lock: Id) -> LeaseResult<bool> {
    let header: ControlHeader = get(file, 0, HEADER)?;
    Ok(header.format == CONTROL_FORMAT
        && header.version == CONTROL_FORMAT
        && header.instance == instance
        && !header.lock.same_inode(lock))
}
fn frame(file: &File, instance: &str, lock: Id) -> LeaseResult<Frame> {
    let header: ControlHeader = get(file, 0, HEADER)?;
    if header.format != CONTROL_FORMAT
        || header.version != CONTROL_FORMAT
        || header.instance != instance
        || !header.lock.same_inode(lock)
    {
        return Err(malformed());
    }
    let frame: Frame = select(file, HEADER, FRAME)?;
    if frame.format == FRAME_FORMAT && frame.version == FRAME_FORMAT && frame.instance == instance {
        Ok(frame)
    } else {
        Err(malformed())
    }
}
fn next_lock(file: &mut File, old: &LockState, next: &LockState) -> LeaseResult<()> {
    put(file, if old.sequence.is_multiple_of(2) { 0 } else { LOCK_SLOT }, LOCK_SLOT, next)
}
fn write_frame(
    file: &mut File,
    old: Frame,
    record: RepositoryLeaseControlRecord,
    _backend: &RepositoryLocalLeaseBackend,
) -> LeaseResult<()> {
    let next = Frame {
        format: FRAME_FORMAT,
        version: FRAME_FORMAT,
        sequence: old.sequence.checked_add(1).ok_or(LeaseError::GenerationExhausted)?,
        instance: old.instance,
        record,
    };
    put(file, HEADER + if old.sequence.is_multiple_of(2) { 0 } else { FRAME }, FRAME, &next)?;
    #[cfg(feature = "lease-test-support")]
    _backend.phase(RepositoryLeaseTestPhase::InactiveFrameWrittenBeforeFileSync);
    file.sync_all().map_err(state)
}
fn select<T>(file: &File, start: usize, size: usize) -> LeaseResult<T>
where
    T: for<'a> Deserialize<'a> + Serialize,
{
    let a = get(file, start, size);
    let b = get(file, start + size, size);
    select_slots(a, b)
}
fn select_slots<T>(a: LeaseResult<T>, b: LeaseResult<T>) -> LeaseResult<T>
where
    T: Serialize,
{
    let a = match a {
        Ok(value) => Some(value),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. }) => None,
        Err(error) => return Err(error),
    };
    let b = match b {
        Ok(value) => Some(value),
        Err(LeaseError::RepositoryLeaseMalformedControlRecord { .. }) => None,
        Err(error) => return Err(error),
    };
    match (a, b) {
        (Some(a), None) => Ok(a),
        (None, Some(b)) => Ok(b),
        (Some(a), Some(b)) => {
            let av = serde_json::to_value(&a).map_err(|_| malformed())?["sequence"]
                .as_u64()
                .ok_or_else(malformed)?;
            let bv = serde_json::to_value(&b).map_err(|_| malformed())?["sequence"]
                .as_u64()
                .ok_or_else(malformed)?;
            if av >= bv { Ok(a) } else { Ok(b) }
        }
        (None, None) => Err(malformed()),
    }
}
#[cfg(feature = "test-support")]
pub fn select_journal_slots_for_test(
    a: LeaseResult<serde_json::Value>,
    b: LeaseResult<serde_json::Value>,
) -> LeaseResult<serde_json::Value> {
    select_slots(a, b)
}
fn put<T: Serialize>(file: &mut File, offset: usize, size: usize, value: &T) -> LeaseResult<()> {
    let payload = serde_json::to_vec(value).map_err(|_| malformed())?;
    if payload.len() > size - 36 {
        return Err(malformed());
    }
    let mut bytes = vec![0; size];
    bytes[..4].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes[4..4 + payload.len()].copy_from_slice(&payload);
    bytes[4 + payload.len()..36 + payload.len()].copy_from_slice(&Sha256::digest(&payload));
    file.write_all_at(&bytes, offset as u64).map_err(state)
}
fn get<T: for<'a> Deserialize<'a>>(file: &File, offset: usize, size: usize) -> LeaseResult<T> {
    let mut bytes = vec![0; size];
    file.read_exact_at(&mut bytes, offset as u64).map_err(|error| match error.kind() {
        std::io::ErrorKind::UnexpectedEof => malformed(),
        _ => state(error),
    })?;
    let length = u32::from_be_bytes(bytes[..4].try_into().map_err(|_| malformed())?) as usize;
    if length > size - 36 {
        return Err(malformed());
    }
    let payload = &bytes[4..4 + length];
    if bytes[4 + length..36 + length] != Sha256::digest(payload).as_slice()[..] {
        return Err(malformed());
    }
    serde_json::from_slice(payload).map_err(|_| malformed())
}
fn id(file: &File) -> LeaseResult<Id> {
    let stat = fstat(file).map_err(io)?;
    Ok(Id { dev: stat.st_dev as u64, ino: stat.st_ino as u64 })
}
fn regular(file: &File) -> LeaseResult<()> {
    if FileType::from_raw_mode(fstat(file).map_err(io)?.st_mode) == FileType::RegularFile {
        Ok(())
    } else {
        Err(malformed())
    }
}
fn state<T>(_error: T) -> LeaseError {
    LeaseError::StateUnavailable
}
fn io(_error: Errno) -> LeaseError {
    LeaseError::StateUnavailable
}
fn malformed() -> LeaseError {
    LeaseError::RepositoryLeaseMalformedControlRecord {
        reason: "repository lease state is malformed",
    }
}
fn fenced(grant: &RepositoryLeaseGrant) -> LeaseError {
    LeaseError::RepositoryLeaseFenced {
        lease_id: grant.record().holder().lease_id().to_hex(),
        fence: grant.record().fence().get(),
    }
}
fn pending(grant: &RepositoryLeaseGrant) -> LeaseError {
    LeaseError::RepositoryLeasePending {
        lease_id: grant.record().holder().lease_id().to_hex(),
        fence: grant.record().fence().get(),
    }
}

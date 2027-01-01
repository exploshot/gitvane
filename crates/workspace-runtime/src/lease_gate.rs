use crate::mutations::{
    HeldPublication, MutationAdmission, MutationGuard, MutationLeaseScope, MutationOperation,
    MutationResult,
};
use crate::random_hex::random_hex;
use crate::repository_leases::{
    HANDOFF_COMMON_ENV, HANDOFF_FD_ENV, HANDOFF_FENCE_ENV, RepositoryLeaseAcquisitionBarrier,
    RepositoryLeaseHandoff, RepositoryLocalLeaseBackend, RepositoryLocalLeasePermit,
};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use agents::{
    LeaseError, LeaseId, LeaseService, PublicationPermit, RepositoryLeaseAcquire,
    RepositoryLeaseControlRecord, RepositoryLeaseHolder, RepositoryLeasePermit,
    RepositoryMutationPermit, RepositoryReservation, WorktreeAuthority, WorktreeHandle,
};
use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use rustix::io::Errno;
use shared_errors::Error;
use shared_types::{MergeCleanupRecoveryOutcome, StagedPathStatus};
use std::any::Any;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const LEASE_ID_BYTES: usize = 16;
const RUNTIME_LEASE_OWNER: &str = "runtime";
const RUNTIME_LEASE_TASK: &str = "mutation";
pub(crate) const MUTATION_LEASE_WAIT: Duration = Duration::from_secs(5);
pub(crate) const MUTATION_LEASE_RETRY: Duration = Duration::from_millis(25);

pub struct LeaseMutationAdmission {
    scope: Arc<RepositoryScope>,
    leases: Arc<LeaseService>,
    handoff: Option<Arc<RepositoryLeaseHandoff>>,
}
impl LeaseMutationAdmission {
    pub fn new(scope: Arc<RepositoryScope>, leases: Arc<LeaseService>) -> Self {
        Self { scope, leases, handoff: None }
    }
    pub fn with_handoff(mut self, handoff: Arc<RepositoryLeaseHandoff>) -> Self {
        self.handoff = Some(handoff);
        self
    }

    pub fn admit_worktree(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<WorktreeHandle, Error> {
        self.scope.validate_repository_admission(&admission)?;
        let advisory_directory = admission.pinned_gitdir()?;
        let registered = Arc::clone(&admission);
        self.leases
            .register_worktree(Arc::new(PinnedAuthority {
                scope: Arc::clone(&self.scope),
                admission,
                advisory_directory,
            }))
            .map_err(lease_error(&registered))
    }

    pub fn acquire_run_lease(
        &self,
        admission: Arc<RepositoryAdmission>,
        owner: &str,
        task: &str,
        worktree_path: &Path,
    ) -> Result<RepositoryLocalLeasePermit, Error> {
        self.acquire_run_lease_over(admission, owner, task, worktree_path, &mut None)
    }

    pub fn acquire_run_lease_over(
        &self,
        admission: Arc<RepositoryAdmission>,
        owner: &str,
        task: &str,
        worktree_path: &Path,
        held: &mut Option<Arc<RepositoryLocalLeasePermit>>,
    ) -> Result<RepositoryLocalLeasePermit, Error> {
        self.scope.validate_repository_admission(&admission)?;
        let backend = RepositoryLocalLeaseBackend::for_run_worktree(
            Arc::clone(&self.scope),
            Arc::clone(&admission),
            worktree_path,
        )?;
        let checkout =
            RepositoryLocalLeaseBackend::new(Arc::clone(&self.scope), Arc::clone(&admission))?;
        let request = repository_lease_request_at(&admission, owner, task, worktree_path)?;
        let barrier = backend.acquisition_barrier().map_err(lease_error(&admission))?;
        let occupant =
            checkout.live_record_with_barrier(&barrier).map_err(lease_error(&admission))?;
        if let Some(record) = occupant {
            return Err(occupied_by(&record));
        }
        drop(held.take());
        backend.try_acquire_with_barrier(request, &barrier, None).map_err(lease_error(&admission))
    }
}
struct PinnedAuthority {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    advisory_directory: File,
}
impl WorktreeAuthority for PinnedAuthority {
    fn canonical_path(&self) -> &Path {
        self.admission.canonical()
    }
    fn common_repository_path(&self) -> &Path {
        self.admission.common()
    }
    fn advisory_directory(&self) -> Option<&File> {
        Some(&self.advisory_directory)
    }
    fn validate(&self) -> Result<(), LeaseError> {
        self.scope
            .validate_repository_admission(&self.admission)
            .map_err(|_| LeaseError::AuthorityRefused)
    }
    fn validate_directory(&self, directory: &File) -> Result<(), LeaseError> {
        if self.admission.matches_directory(directory).map_err(|_| LeaseError::AuthorityRefused)? {
            Ok(())
        } else {
            Err(LeaseError::AuthorityRefused)
        }
    }
}
struct Guard {
    admission: Arc<RepositoryAdmission>,
    reservation: RepositoryMutationPermit,
    permit: RepositoryLocalLeasePermit,
    worktree_permit: Option<RepositoryLocalLeasePermit>,
    locks: Vec<File>,
}
struct HeldGuard {
    admission: Arc<RepositoryAdmission>,
    reservation: RepositoryMutationPermit,
    permit: RepositoryLocalLeasePermit,
    worktree_permit: Option<RepositoryLocalLeasePermit>,
    locks: Vec<File>,
}
impl HeldPublication for HeldGuard {
    fn checkpoint(&self) -> Result<(), Error> {
        self.reservation.checkpoint().map_err(lease_error(&self.admission))?;
        self.permit.held_publication_checkpoint().map_err(lease_error(&self.admission))
    }

    fn release(self: Box<Self>) -> Result<(), Error> {
        let HeldGuard { admission, reservation, permit, worktree_permit, locks } = *self;
        let publication = permit.release_held_publication().map_err(lease_error(&admission));
        let lease = release_permits(permit, worktree_permit, &admission);
        drop(reservation);
        drop(locks);
        settle(publication, lease)
    }
}
fn release_permits(
    permit: RepositoryLocalLeasePermit,
    worktree_permit: Option<RepositoryLocalLeasePermit>,
    admission: &RepositoryAdmission,
) -> Result<(), Error> {
    let lease = permit.release().map_err(lease_error(admission));
    let worktree = match worktree_permit {
        Some(permit) => permit.release().map_err(lease_error(admission)),
        None => Ok(()),
    };
    settle(lease, worktree)
}
fn occupied_by(record: &RepositoryLeaseControlRecord) -> Error {
    Error::WorktreeOccupiedByAgent {
        worktree_path: record.worktree_path().display().to_string(),
        owner: record.holder().owner().to_owned(),
        task_id: record.holder().task_id().to_owned(),
    }
}
pub(crate) fn settlement(primary: Error, cleanup: Result<(), Error>) -> Error {
    match cleanup {
        Ok(()) => primary,
        Err(cleanup) => Error::LeaseSettlement {
            operation: "repository_mutation",
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        },
    }
}
fn settle(primary: Result<(), Error>, cleanup: Result<(), Error>) -> Result<(), Error> {
    match (primary, cleanup) {
        (Ok(()), cleanup) => cleanup,
        (Err(primary), cleanup) => Err(settlement(primary, cleanup)),
    }
}
fn settle_panic(payload: Box<dyn Any + Send>, cleanup: Result<(), Error>) -> Box<dyn Any + Send> {
    match cleanup {
        Ok(()) => payload,
        Err(cleanup) => Box::new(LeasePanicSettlement { payload, cleanup }),
    }
}
struct LeasePanicSettlement {
    payload: Box<dyn Any + Send>,
    cleanup: Error,
}
impl Drop for LeasePanicSettlement {
    fn drop(&mut self) {
        let _ = (&self.payload, &self.cleanup);
    }
}
impl MutationGuard for Guard {
    fn checkpoint(&self) -> Result<(), Error> {
        self.reservation.checkpoint().map_err(lease_error(&self.admission))
    }
    fn enter_publication(self: Box<Self>) -> Result<Box<dyn HeldPublication>, Error> {
        let Guard { admission, reservation, permit, worktree_permit, locks } = *self;
        match permit.enter_held_publication() {
            Ok(()) => {
                Ok(Box::new(HeldGuard { admission, reservation, permit, worktree_permit, locks }))
            }
            Err(entry) => {
                let released = release_permits(permit, worktree_permit, &admission);
                drop(reservation);
                drop(locks);
                Err(settlement(map_lease_error(&admission, entry), released))
            }
        }
    }
    fn release(self: Box<Self>) -> Result<(), Error> {
        let Guard { admission, reservation, permit, worktree_permit, locks } = *self;
        let result = release_permits(permit, worktree_permit, &admission);
        drop(reservation);
        drop(locks);
        result
    }
    fn execute_with_publication(
        self: Box<Self>,
        operation: &mut super::mutations::MutationPublicationOperation<'_>,
    ) -> Result<(), Error> {
        let Guard { admission, reservation, permit, worktree_permit, locks } = *self;
        let result = {
            match permit.enter_publication() {
                Ok(publication) => {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        operation(&|| {
                            reservation.checkpoint().map_err(lease_error(&admission))?;
                            publication.checkpoint().map_err(lease_error(&admission))
                        })
                    }));
                    let released = publication.release().map_err(lease_error(&admission));
                    Ok(match result {
                        Ok(result) => Ok(settle(result, released)),
                        Err(payload) => Err(settle_panic(payload, released)),
                    })
                }
                Err(entry) => Err(entry),
            }
        };
        let released = release_permits(permit, worktree_permit, &admission);
        drop(reservation);
        drop(locks);
        match result {
            Err(entry) => Err(settlement(map_lease_error(&admission, entry), released)),
            Ok(Ok(result)) => settle(result, released),
            Ok(Err(payload)) => std::panic::resume_unwind(settle_panic(payload, released)),
        }
    }
}
impl MutationAdmission for LeaseMutationAdmission {
    fn try_acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.acquire_repository(
            admission,
            RepositoryReservation::Exclusive,
            MutationLeaseScope::Repository,
            Duration::ZERO,
        )
    }

    fn try_acquire_shared(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.acquire_repository(
            admission,
            RepositoryReservation::Shared,
            MutationLeaseScope::Repository,
            Duration::ZERO,
        )
    }

    fn acquire_for_operation(
        &self,
        admission: Arc<RepositoryAdmission>,
        operation: &MutationOperation,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        let moves_every_bookmark = match admission.require_without_jujutsu() {
            _ if operation.keeps_jujutsu_state() => false,
            Err(Error::JujutsuRepository) if crate::jujutsu::writes(operation) => true,
            outcome => {
                outcome?;
                false
            }
        };
        let Some(branch_name) = operation.cleanup_branch_name() else {
            let target = reservation_target(&admission, operation)?;
            let reservation = match (&target, operation) {
                (Some(path), _) => RepositoryReservation::Targeted(path),
                (
                    None,
                    MutationOperation::PurgeHistory { .. }
                    | MutationOperation::PruneWorktrees { .. },
                ) => RepositoryReservation::Exclusive,
                _ => RepositoryReservation::Shared,
            };
            let scope = if moves_every_bookmark {
                MutationLeaseScope::Repository
            } else {
                operation.lease_scope()
            };
            let own = match (&target, scope) {
                (Some(path), _) => Some(path.as_path()),
                (None, MutationLeaseScope::Worktree) => Some(admission.canonical()),
                (None, MutationLeaseScope::Repository) => None,
            };
            return self
                .acquire_repository(Arc::clone(&admission), reservation, scope, MUTATION_LEASE_WAIT)
                .map_err(|error| sibling_occupant_as_repository_busy(error, own));
        };
        self.scope.validate_repository_admission(&admission)?;
        let mut matching = engine_git::list_worktrees(repository_str(&admission)?)?
            .into_iter()
            .filter(|worktree| worktree.branch_name.as_deref() == Some(branch_name));
        let Some(worktree) = matching.next() else {
            return self.acquire_ref_only_cleanup(admission, None);
        };
        if matching.next().is_some() {
            return self.acquire_ref_only_cleanup(admission, None);
        }
        let path = Path::new(&worktree.path);
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let identity = missing_worktree_identity(path)?;
                return self.acquire_ref_only_cleanup(admission, Some(&identity));
            }
            Err(_) => return Err(Error::RepositoryLeaseStateUnavailable),
            Ok(_) => {}
        }
        self.acquire_worktree_cleanup(admission, path)
    }

    fn acquire_for_transport(
        &self,
        admission: Arc<RepositoryAdmission>,
        operation: &crate::transport::TransportOperation,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        use crate::transport::TransportOperation;
        let only_adds = match operation {
            TransportOperation::Fetch { request } | TransportOperation::Unshallow { request } => {
                engine_git::fetch_preserves_local_branches(&request.refspecs)?
            }
            TransportOperation::FetchMissing { .. } => true,
            _ => false,
        };
        let follows_git = match admission.require_without_jujutsu() {
            Ok(()) => false,
            Err(Error::JujutsuRepository) => true,
            Err(error) => return Err(error),
        };
        if !only_adds || follows_git {
            return self.acquire(admission);
        }
        self.acquire_repository(
            Arc::clone(&admission),
            RepositoryReservation::Cleanup(admission.canonical()),
            MutationLeaseScope::Worktree,
            MUTATION_LEASE_WAIT,
        )
    }

    fn acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.acquire_repository(
            admission,
            RepositoryReservation::Shared,
            MutationLeaseScope::Repository,
            MUTATION_LEASE_WAIT,
        )
    }
}
const NO_CLEANUP_RECOVERY_SLOT: &str = "mutation result cannot carry retained lease files";
pub(crate) const QUEUED_RUN_OWNER_PREFIX: &str = "agent-queued-";
const RUN_LOCK_FILE_PREFIX: &str = "gitvane-lease-run-";
const RUN_LOCK_FILE_SUFFIX: &str = ".lock";

fn run_worktree_paths(common: &Path) -> Result<Vec<String>, Error> {
    let mut runs = Vec::new();
    for entry in std::fs::read_dir(common).map_err(|_| Error::RepositoryLeaseStateUnavailable)? {
        let entry = entry.map_err(|_| Error::RepositoryLeaseStateUnavailable)?;
        let name = entry.file_name();
        let run = name
            .to_str()
            .and_then(|name| name.strip_prefix(RUN_LOCK_FILE_PREFIX))
            .and_then(|name| name.strip_suffix(RUN_LOCK_FILE_SUFFIX));
        if let Some(run) = run {
            runs.push(run.to_owned());
        }
    }
    Ok(runs)
}
pub(crate) fn repository_str(admission: &RepositoryAdmission) -> Result<&str, Error> {
    admission.canonical().to_str().ok_or_else(|| Error::RepositoryPathUnavailable {
        path: admission.canonical().to_path_buf(),
    })
}
pub(crate) fn worktree_identity(
    admission: &RepositoryAdmission,
    raw: &str,
) -> Result<PathBuf, Error> {
    let path = admission.canonical().join(raw);
    match std::fs::canonicalize(&path) {
        Ok(canonical) => Ok(canonical),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            missing_worktree_identity(&path)
        }
        Err(_) => Err(Error::RepositoryLeaseStateUnavailable),
    }
}
pub(crate) fn removed_worktrees(
    admission: &RepositoryAdmission,
    operation: &MutationOperation,
) -> Result<Vec<PathBuf>, Error> {
    match operation {
        MutationOperation::RemoveWorktree { .. }
        | MutationOperation::RemoveWorktreeRegistration { .. }
        | MutationOperation::RemoveWorktreeWithBranch { .. } => {
            Ok(reservation_target(admission, operation)?.into_iter().collect())
        }
        MutationOperation::RemoveBranchAndWorktree { request, .. } => {
            engine_git::list_worktrees(repository_str(admission)?)?
                .iter()
                .filter(|worktree| worktree.branch_name.as_deref() == Some(&request.branch_name))
                .map(|worktree| worktree_identity(admission, &worktree.path))
                .collect()
        }
        MutationOperation::StopBisect { worktree_path, .. } => {
            if engine_git::is_own_bisect_worktree_path(repository_str(admission)?, worktree_path)? {
                Ok(vec![worktree_identity(admission, worktree_path)?])
            } else {
                Ok(Vec::new())
            }
        }
        _ => Ok(Vec::new()),
    }
}
fn result_removed_paths(result: &MutationResult) -> Vec<&str> {
    match result {
        MutationResult::CleanupBranch(cleanup) => {
            cleanup.worktree_removed.iter().map(String::as_str).collect()
        }
        MutationResult::PruneWorktrees(pruned) => {
            pruned.pruned_registrations.iter().map(|worktree| worktree.path.as_str()).collect()
        }
        _ => Vec::new(),
    }
}
pub(crate) fn discard_removed_worktrees(
    scope: &Arc<RepositoryScope>,
    admission: &Arc<RepositoryAdmission>,
    removed: Vec<PathBuf>,
    result: &mut MutationResult,
) -> Result<(), Error> {
    let settled = result_removed_paths(result)
        .into_iter()
        .map(|raw| (raw.to_owned(), worktree_identity(admission, raw)));
    let earlier = removed
        .into_iter()
        .map(|worktree| (worktree.to_string_lossy().into_owned(), Ok::<_, Error>(worktree)));
    let retained: Vec<MergeCleanupRecoveryOutcome> = earlier
        .chain(settled)
        .filter_map(|(name, identity)| {
            identity
                .and_then(|worktree| {
                    RepositoryLocalLeaseBackend::discard_worktree_files(scope, admission, &worktree)
                })
                .err()
                .map(|error| MergeCleanupRecoveryOutcome {
                    path: name,
                    status: StagedPathStatus::RequiresAttention,
                    error_code: Some(error.code().to_owned()),
                    detail: Some(error.to_string()),
                    recovery_command: Vec::new(),
                })
        })
        .collect();
    if retained.is_empty() {
        return Ok(());
    }
    result
        .cleanup_recovery_mut()
        .ok_or_else(|| Error::Validation { reason: NO_CLEANUP_RECOVERY_SLOT.to_owned() })?
        .extend(retained);
    Ok(())
}
fn reservation_target(
    admission: &RepositoryAdmission,
    operation: &MutationOperation,
) -> Result<Option<PathBuf>, Error> {
    let holder: Option<String>;
    let raw: &str = match operation {
        MutationOperation::ResetBranch { request } => {
            holder = engine_git::reset_holder(repository_str(admission)?, request)?;
            match &holder {
                Some(path) => path,
                None => return Ok(None),
            }
        }
        MutationOperation::RemoveWorktree { worktree_path, .. }
        | MutationOperation::RemoveWorktreeRegistration { worktree_path } => worktree_path,
        MutationOperation::WorktreeLock { request } => &request.worktree_path,
        MutationOperation::RemoveWorktreeWithBranch { request, .. } => &request.worktree_path,
        MutationOperation::StepBisect { worktree_path, .. }
        | MutationOperation::StopBisect { worktree_path, .. } => worktree_path,
        _ => return Ok(None),
    };
    worktree_identity(admission, raw).map(Some)
}
pub fn missing_worktree_identity(path: &Path) -> Result<PathBuf, Error> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(path.to_path_buf());
    };
    match std::fs::canonicalize(parent) {
        Ok(parent) => Ok(parent.join(name)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(missing_worktree_identity(parent)?.join(name))
        }
        Err(_) => Err(Error::RepositoryLeaseStateUnavailable),
    }
}

impl LeaseMutationAdmission {
    fn acquire_ref_only_cleanup(
        &self,
        admission: Arc<RepositoryAdmission>,
        own_worktree: Option<&Path>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.acquire_repository(
            admission,
            RepositoryReservation::Shared,
            MutationLeaseScope::Repository,
            MUTATION_LEASE_WAIT,
        )
        .map_err(|error| sibling_occupant_as_repository_busy(error, own_worktree))
    }

    fn acquire_worktree_cleanup(
        &self,
        admission: Arc<RepositoryAdmission>,
        path: &Path,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        let lock: File = open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| Error::RepositoryLeaseStateUnavailable)?
        .into();
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(Errno::WOULDBLOCK) => return Err(Error::AgentLeaseAdvisoryBusy),
            Err(_) => return Err(Error::RepositoryLeaseStateUnavailable),
        }
        let locked = lock.metadata().map_err(|_| Error::RepositoryLeaseStateUnavailable)?;
        let current =
            std::fs::metadata(path).map_err(|_| Error::RepositoryLeaseStateUnavailable)?;
        if locked.dev() != current.dev() || locked.ino() != current.ino() {
            return Err(Error::RepositoryLeaseStateUnavailable);
        }
        let registered = self.admit_worktree(Arc::clone(&admission))?;
        let reservation = self
            .leases
            .reserve_repository_for_cleanup(&registered, path)
            .map_err(lease_error(&admission))?;
        let backend =
            RepositoryLocalLeaseBackend::new(Arc::clone(&self.scope), Arc::clone(&admission))?;
        let canonical =
            std::fs::canonicalize(path).map_err(|_| Error::RepositoryLeaseStateUnavailable)?;
        let local_backend = RepositoryLocalLeaseBackend::for_local_worktree(
            Arc::clone(&self.scope),
            Arc::clone(&admission),
            &canonical,
        )?;
        let run_directory = admission.common().join(engine_git::AGENT_WORKTREE_DIRECTORY);
        let run_backend = (path.parent() == Some(run_directory.as_path()))
            .then(|| {
                RepositoryLocalLeaseBackend::for_run_worktree(
                    Arc::clone(&self.scope),
                    Arc::clone(&admission),
                    path,
                )
            })
            .transpose()?;
        let barrier = backend.acquisition_barrier().map_err(lease_error(&admission))?;
        let mut records = Vec::new();
        for held in
            [Some(&backend), run_backend.as_ref(), Some(&local_backend)].into_iter().flatten()
        {
            records
                .extend(held.live_record_with_barrier(&barrier).map_err(lease_error(&admission))?);
        }
        if let Some(record) =
            records.iter().find(|record| record.worktree_path() == canonical.as_path())
        {
            return Err(occupied_by(record));
        }
        if let Some(record) = records.iter().find(|record| {
            record.holder().owner() == RUNTIME_LEASE_OWNER
                && record.holder().task_id() == RUNTIME_LEASE_TASK
        }) {
            return Err(Error::RepositoryLeaseBusy {
                worktree_path: record.worktree_path().display().to_string(),
                owner: record.holder().owner().to_owned(),
                task_id: record.holder().task_id().to_owned(),
            });
        }
        self.scope.validate_repository_admission(&admission)?;
        let allowed_sibling =
            records.iter().find(|record| record.worktree_path() != canonical.as_path());
        let cleanup_backend = match run_backend.as_ref() {
            Some(backend) => backend,
            None => &local_backend,
        };
        let permit = cleanup_backend
            .try_acquire_with_barrier(
                repository_lease_request_at(
                    &admission,
                    RUNTIME_LEASE_OWNER,
                    RUNTIME_LEASE_TASK,
                    &canonical,
                )?,
                &barrier,
                allowed_sibling,
            )
            .map_err(lease_error(&admission))?;
        let worktree_permit = run_backend
            .as_ref()
            .map(|_| {
                local_backend
                    .try_acquire_with_barrier(
                        repository_lease_request_at(
                            &admission,
                            RUNTIME_LEASE_OWNER,
                            RUNTIME_LEASE_TASK,
                            &canonical,
                        )?,
                        &barrier,
                        allowed_sibling,
                    )
                    .map_err(lease_error(&admission))
            })
            .transpose()?;
        barrier.release().map_err(lease_error(&admission))?;
        Ok(Box::new(Guard { admission, reservation, permit, worktree_permit, locks: vec![lock] }))
    }

    fn run_worktree_candidates(
        admission: &RepositoryAdmission,
        reservation: RepositoryReservation<'_>,
    ) -> Result<Vec<PathBuf>, Error> {
        let run_directory = admission.common().join(engine_git::AGENT_WORKTREE_DIRECTORY);
        Ok(match reservation {
            RepositoryReservation::Shared | RepositoryReservation::Cleanup(_) => Vec::new(),
            RepositoryReservation::Targeted(path) => path
                .strip_prefix(&run_directory)
                .ok()
                .and_then(|rest| rest.components().next())
                .map(|run| run_directory.join(run))
                .into_iter()
                .collect(),
            RepositoryReservation::Exclusive => run_worktree_paths(admission.common())?
                .into_iter()
                .map(|run| run_directory.join(run))
                .collect(),
        })
    }

    fn refuse_live_run_leases(
        &self,
        admission: &Arc<RepositoryAdmission>,
        candidates: &[PathBuf],
        barrier: &RepositoryLeaseAcquisitionBarrier,
    ) -> Result<(), Error> {
        for candidate in candidates {
            let backend = RepositoryLocalLeaseBackend::for_run_worktree(
                Arc::clone(&self.scope),
                Arc::clone(admission),
                candidate,
            )?;
            let occupant = backend
                .live_record_with_barrier(barrier)
                .map_err(lease_error(admission))?
                .filter(|record| !record.holder().owner().starts_with(QUEUED_RUN_OWNER_PREFIX));
            if let Some(record) = occupant {
                return Err(occupied_by(&record));
            }
        }

        Ok(())
    }

    fn acquire_repository(
        &self,
        admission: Arc<RepositoryAdmission>,
        reservation_mode: RepositoryReservation<'_>,
        lease_scope: MutationLeaseScope,
        wait: Duration,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.scope.validate_repository_admission(&admission)?;
        let worktree = self.admit_worktree(Arc::clone(&admission))?;
        let reservation = self
            .leases
            .reserve_repository_with(&worktree, reservation_mode)
            .map_err(lease_error(&admission))?;
        let inherited = match &self.handoff {
            _ if wait.is_zero() => None,
            Some(handoff) => {
                Some((handoff.descriptor(), handoff.fence(), handoff.common().to_path_buf()))
            }
            None => handoff_environment()?,
        };
        let backend = match (lease_scope, &inherited) {
            (MutationLeaseScope::Worktree, None) => {
                RepositoryLocalLeaseBackend::for_local_worktree(
                    Arc::clone(&self.scope),
                    Arc::clone(&admission),
                    admission.canonical(),
                )?
            }
            _ => RepositoryLocalLeaseBackend::new(Arc::clone(&self.scope), Arc::clone(&admission))?,
        };

        let candidates = Self::run_worktree_candidates(&admission, reservation_mode)?;
        let admit = || -> Result<_, Error> {
            let barrier = backend.acquisition_barrier().map_err(lease_error(&admission))?;
            self.refuse_live_run_leases(&admission, &candidates, &barrier)?;
            Ok(barrier)
        };
        let permit = match inherited {
            Some((descriptor, fence, common)) => {
                let _barrier = admit()?;
                backend
                    .inherit(descriptor, fence, &common)
                    .map_err(|_| Error::RepositoryLeaseHandoffRefused)?
            }
            None => {
                let started = Instant::now();
                loop {
                    let attempt = {
                        let barrier = admit()?;
                        backend.try_acquire_with_barrier(lease_request(&admission)?, &barrier, None)
                    };
                    match attempt {
                        Ok(permit) => break permit,
                        Err(error) if retry_runtime_lease(&error) && started.elapsed() < wait => {
                            std::thread::sleep(MUTATION_LEASE_RETRY);
                        }
                        Err(error) => return Err(map_lease_error(&admission, error)),
                    }
                }
            }
        };
        Ok(Box::new(Guard {
            admission,
            reservation,
            permit,
            worktree_permit: None,
            locks: Vec::new(),
        }))
    }
}
fn sibling_occupant_as_repository_busy(error: Error, own: Option<&Path>) -> Error {
    match error {
        Error::WorktreeOccupiedByAgent { worktree_path, owner, task_id }
            if !own.is_some_and(|own| Path::new(&worktree_path) == own) =>
        {
            Error::RepositoryLeaseBusy { worktree_path, owner, task_id }
        }
        other => other,
    }
}
pub(crate) fn retry_runtime_lease(error: &LeaseError) -> bool {
    match error {
        LeaseError::Occupied | LeaseError::CheckoutCoordinationOccupied => true,
        LeaseError::RepositoryLeaseOccupied { owner, task_id, .. } => {
            owner == RUNTIME_LEASE_OWNER && task_id == RUNTIME_LEASE_TASK
        }
        _ => false,
    }
}
fn handoff_number<T: std::str::FromStr>(value: &std::ffi::OsStr) -> Result<T, Error> {
    value
        .to_str()
        .ok_or(Error::RepositoryLeaseHandoffRefused)?
        .parse()
        .map_err(|_| Error::RepositoryLeaseHandoffRefused)
}
fn handoff_environment() -> Result<Option<(i32, u64, PathBuf)>, Error> {
    let descriptor = std::env::var_os(HANDOFF_FD_ENV);
    let fence = std::env::var_os(HANDOFF_FENCE_ENV);
    let common = std::env::var_os(HANDOFF_COMMON_ENV);
    match (descriptor, fence, common) {
        (None, None, None) => Ok(None),
        (Some(descriptor), Some(fence), Some(common)) => {
            let descriptor = handoff_number(&descriptor)?;
            let fence = handoff_number(&fence)?;
            Ok(Some((descriptor, fence, PathBuf::from(common))))
        }
        _ => Err(Error::RepositoryLeaseHandoffRefused),
    }
}
fn lease_request(admission: &RepositoryAdmission) -> Result<RepositoryLeaseAcquire, Error> {
    repository_lease_request(admission, RUNTIME_LEASE_OWNER, RUNTIME_LEASE_TASK)
}
pub(crate) fn repository_lease_request(
    admission: &RepositoryAdmission,
    owner: &str,
    task: &str,
) -> Result<RepositoryLeaseAcquire, Error> {
    repository_lease_request_at(admission, owner, task, admission.canonical())
}

fn repository_lease_request_at(
    admission: &RepositoryAdmission,
    owner: &str,
    task: &str,
    worktree_path: &Path,
) -> Result<RepositoryLeaseAcquire, Error> {
    let identity =
        random_hex::<LEASE_ID_BYTES>().map_err(|_| Error::RepositoryLeaseRandomUnavailable)?;
    let lease_id = LeaseId::from_hex(&identity).map_err(lease_error(admission))?;
    let holder = RepositoryLeaseHolder::new(lease_id, owner.to_owned(), task.to_owned())
        .map_err(lease_error(admission))?;
    RepositoryLeaseAcquire::new(
        admission.common().to_path_buf(),
        worktree_path.to_path_buf(),
        holder,
    )
    .map_err(lease_error(admission))
}
pub(crate) fn lease_error(admission: &RepositoryAdmission) -> impl Fn(LeaseError) -> Error + '_ {
    move |error| map_lease_error(admission, error)
}
pub(crate) fn ledger_storage_failure(detail: String) -> Error {
    Error::Store { operation: "lease", table: "lease_ledger".to_owned(), detail }
}

pub(crate) fn map_lease_error(admission: &RepositoryAdmission, error: LeaseError) -> Error {
    match error {
        LeaseError::OccupiedByAgent { worktree, owner, task_id }
        | LeaseError::RepositoryLeaseOccupied { worktree, owner, task_id } => {
            Error::WorktreeOccupiedByAgent {
                worktree_path: worktree.display().to_string(),
                owner,
                task_id,
            }
        }
        LeaseError::Occupied
        | LeaseError::CheckoutCoordinationOccupied
        | LeaseError::LedgerBusy => Error::RepositoryScopeBusy,
        LeaseError::AuthorityRefused => {
            Error::RepositoryNotInSession { path: Some(admission.local().to_path_buf()) }
        }
        LeaseError::StateUnavailable => Error::RepositoryLeaseStateUnavailable,
        LeaseError::Storage { detail } => ledger_storage_failure(detail),
        LeaseError::HeldByOtherVersion { holders } => Error::StoreHeldByOtherVersion { holders },
        LeaseError::RepositoryLeaseClosed { lease_id, fence } => {
            Error::RepositoryLeaseClosed { lease_id, fence }
        }
        LeaseError::RepositoryLeasePending { lease_id, fence } => {
            Error::RepositoryLeasePending { lease_id, fence }
        }
        error @ (LeaseError::Fenced | LeaseError::RepositoryLeaseFenced { .. }) => {
            Error::RepositoryLeaseFenced { reason: error }
        }
        LeaseError::RepositoryLeaseMalformedControlRecord { reason } => {
            Error::RepositoryLeaseMalformedControlRecord { reason }
        }
        LeaseError::RepositoryLeaseForeignControlRecord => {
            Error::RepositoryLeaseForeignControlRecord
        }
        LeaseError::NotFound => Error::RepositoryLeaseNotFound,
        LeaseError::ForeignOwner => Error::RepositoryLeaseForeignOwner,
        LeaseError::Capacity => Error::RepositoryLeaseCapacity,
        LeaseError::InvalidInput => Error::RepositoryLeaseInvalidInput,
        LeaseError::InvalidClock => Error::RepositoryLeaseInvalidClock,
        LeaseError::GenerationExhausted => Error::RepositoryLeaseGenerationExhausted,
        LeaseError::RandomUnavailable => Error::RepositoryLeaseRandomUnavailable,
    }
}

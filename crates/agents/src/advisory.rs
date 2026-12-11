use crate::{LeaseId, LeaseService, LeaseSnapshot, LeaseStatus};
use rustix::fs::{
    AtFlags, FlockOperation, Mode, OFlags, flock, linkat, openat, renameat, unlinkat,
};
use rustix::io::Errno;
use shared_errors::AgentLeaseAdvisoryError;
use shared_errors::{AGENT_LEASE_ADVISORY_OPERATION, Error, WorkerError, WorkerResult};
use shared_types::agent_lease::{
    AgentLeaseAdvisory, AgentLeaseAdvisoryStatus, MAX_AGENT_LEASE_ADVISORY_BYTES,
    decode_agent_lease_advisory, encode_agent_lease_advisory,
};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MILLIS_PER_SECOND: u64 = 1000;
const NANOS_PER_MILLISECOND: u32 = 1_000_000;
const ADVISORY_FILE: &str = "gitvane-lease.json";
const ADVISORY_LOCK: &str = "gitvane-lease.lock";
const ADVISORY_OWNER_LOCK: &str = "gitvane-lease.owner.lock";
const ADVISORY_MISMATCH: &str = "advisory lease identity changed";
const ADVISORY_LOCK_TIMEOUT: Duration = Duration::from_secs(2);
const ADVISORY_LOCK_RETRY: Duration = Duration::from_millis(10);

#[cfg(feature = "test-support")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdvisoryPublicationStep {
    PublicationLockOpen,
    PublicationLock,
    OwnerLockOpen,
    OwnerLock,
    OwnerTruncate,
    OwnerWrite,
    OwnerSync,
    ExistingOpen,
    TemporaryOpen,
    TemporaryWrite,
    TemporarySync,
    Rename,
    Link,
    TemporaryUnlink,
    DirectorySync,
    CleanupUnlink,
}

pub(crate) struct AdvisoryPublication {
    directory: File,
    worktree_path: PathBuf,
    _owner_lock: File,
    lease_id: LeaseId,
    active: bool,
}

impl AdvisoryPublication {
    pub(crate) fn retain(&mut self) {
        self.active = false;
    }
    pub(crate) fn new(
        directory: &File,
        worktree_path: &Path,
        service: &LeaseService,
        lease_id: LeaseId,
    ) -> WorkerResult<Self> {
        let directory = directory.try_clone().map_err(fault)?;
        let started = Instant::now();
        let (publication_lock, mut owner_lock) = loop {
            #[cfg(feature = "test-support")]
            service
                .notify_advisory_publication(AdvisoryPublicationStep::PublicationLockOpen)
                .map_err(|error| directory_io_error(error, worktree_path))?;
            let publication_lock =
                lock_directory_from(&directory, worktree_path, started, Some(service))?;
            #[cfg(feature = "test-support")]
            service
                .notify_advisory_publication(AdvisoryPublicationStep::OwnerLockOpen)
                .map_err(|error| directory_io_error(error, worktree_path))?;
            let owner_descriptor = openat(
                &directory,
                ADVISORY_OWNER_LOCK,
                OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|error| directory_error(error, worktree_path))?;
            let owner_lock = File::from(owner_descriptor);
            #[cfg(feature = "test-support")]
            service
                .notify_advisory_publication(AdvisoryPublicationStep::OwnerLock)
                .map_err(|error| directory_io_error(error, worktree_path))?;
            match flock(&owner_lock, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => break (publication_lock, owner_lock),
                Err(Errno::WOULDBLOCK) => {
                    #[cfg(feature = "test-support")]
                    service.notify_advisory_attempt()?;
                    drop(publication_lock);
                    retry_lock(started)?;
                }
                Err(error) => return Err(directory_error(error, worktree_path)),
            }
        };
        #[cfg(feature = "test-support")]
        service
            .notify_advisory_publication(AdvisoryPublicationStep::OwnerTruncate)
            .map_err(|error| directory_io_error(error, worktree_path))?;
        owner_lock.set_len(0).map_err(|error| directory_io_error(error, worktree_path))?;
        #[cfg(feature = "test-support")]
        service
            .notify_advisory_publication(AdvisoryPublicationStep::OwnerWrite)
            .map_err(|error| directory_io_error(error, worktree_path))?;
        owner_lock
            .write_all(lease_id.to_hex().as_bytes())
            .map_err(|error| directory_io_error(error, worktree_path))?;
        #[cfg(feature = "test-support")]
        service
            .notify_advisory_publication(AdvisoryPublicationStep::OwnerSync)
            .map_err(|error| directory_io_error(error, worktree_path))?;
        owner_lock.sync_all().map_err(|error| directory_io_error(error, worktree_path))?;
        let mut publication = Self {
            directory,
            worktree_path: worktree_path.to_path_buf(),
            _owner_lock: owner_lock,
            lease_id,
            active: false,
        };
        publication.refresh_locked(service, &publication_lock)?;
        Ok(publication)
    }

    pub(crate) fn refresh(&mut self, service: &LeaseService) -> WorkerResult<()> {
        let publication_lock = self.lock()?;
        self.refresh_locked(service, &publication_lock)
    }

    fn refresh_locked(
        &mut self,
        service: &LeaseService,
        publication_lock: &File,
    ) -> WorkerResult<()> {
        let snapshot = service
            .snapshot()?
            .into_iter()
            .find(|entry| entry.lease_id == self.lease_id)
            .ok_or(WorkerError::Lease(crate::LeaseError::NotFound))?;
        let observed_at = SystemTime::now().duration_since(UNIX_EPOCH).map_err(fault)?;
        let observed_ms = u64::try_from(observed_at.as_millis()).map_err(fault)?;
        let advisory = snapshot.to_advisory(observed_ms).map_err(fault)?;
        let bytes = encode_agent_lease_advisory(&advisory).map_err(fault)?;
        self.write(&bytes, service, publication_lock)
    }

    fn write(
        &mut self,
        bytes: &[u8],
        _service: &LeaseService,
        _publication_lock: &File,
    ) -> WorkerResult<()> {
        let existing = self.read_existing(Some(_service))?;
        if self.active {
            let advisory = decode_agent_lease_advisory(
                existing.as_deref().ok_or_else(|| unavailable(&self.worktree_path))?,
            )
            .map_err(fault)?;
            if advisory.lease_id() != self.lease_id.to_hex() {
                return Err(fault(ADVISORY_MISMATCH));
            }
        }
        let temporary = format!(".gitvane-lease-{}.tmp", self.lease_id.to_hex());
        #[cfg(feature = "test-support")]
        _service
            .notify_advisory_publication(AdvisoryPublicationStep::TemporaryOpen)
            .map_err(|error| directory_io_error(error, &self.worktree_path))?;
        let descriptor = openat(
            &self.directory,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|error| directory_error(error, &self.worktree_path))?;
        let mut file = File::from(descriptor);
        let mut published = false;
        let outcome = (|| -> WorkerResult<()> {
            #[cfg(feature = "test-support")]
            _service
                .notify_advisory_publication(AdvisoryPublicationStep::TemporaryWrite)
                .map_err(|error| directory_io_error(error, &self.worktree_path))?;
            file.write_all(bytes)
                .map_err(|error| directory_io_error(error, &self.worktree_path))?;
            #[cfg(feature = "test-support")]
            _service
                .notify_advisory_publication(AdvisoryPublicationStep::TemporarySync)
                .map_err(|error| directory_io_error(error, &self.worktree_path))?;
            file.sync_all().map_err(|error| directory_io_error(error, &self.worktree_path))?;
            if self.active || existing.is_some() {
                #[cfg(feature = "test-support")]
                _service
                    .notify_advisory_publication(AdvisoryPublicationStep::Rename)
                    .map_err(|error| directory_io_error(error, &self.worktree_path))?;
                renameat(&self.directory, temporary.as_str(), &self.directory, ADVISORY_FILE)
                    .map_err(|error| directory_error(error, &self.worktree_path))?;
                published = true;
            } else {
                #[cfg(feature = "test-support")]
                _service
                    .notify_advisory_publication(AdvisoryPublicationStep::Link)
                    .map_err(|error| directory_io_error(error, &self.worktree_path))?;
                linkat(
                    &self.directory,
                    temporary.as_str(),
                    &self.directory,
                    ADVISORY_FILE,
                    AtFlags::empty(),
                )
                .map_err(|error| directory_error(error, &self.worktree_path))?;
                published = true;
                self.active = true;
                #[cfg(feature = "test-support")]
                _service
                    .notify_advisory_publication(AdvisoryPublicationStep::TemporaryUnlink)
                    .map_err(|error| directory_io_error(error, &self.worktree_path))?;
                unlinkat(&self.directory, temporary.as_str(), AtFlags::empty())
                    .map_err(|error| directory_error(error, &self.worktree_path))?;
            }
            self.active = true;
            #[cfg(feature = "test-support")]
            _service
                .notify_advisory_publication(AdvisoryPublicationStep::DirectorySync)
                .map_err(|error| directory_io_error(error, &self.worktree_path))?;
            self.directory
                .sync_all()
                .map_err(|error| directory_io_error(error, &self.worktree_path))
        })();
        if !published {
            #[cfg(feature = "test-support")]
            _service
                .notify_advisory_publication(AdvisoryPublicationStep::CleanupUnlink)
                .map_err(|error| directory_io_error(error, &self.worktree_path))?;
            unlinkat(&self.directory, temporary.as_str(), AtFlags::empty())
                .map_err(|error| directory_error(error, &self.worktree_path))?;
        }
        outcome
    }

    pub(crate) fn release(&mut self) -> WorkerResult<()> {
        if !self.active {
            return Ok(());
        }
        let _lock = self.lock()?;
        let bytes = self.read_existing(None)?.ok_or_else(|| unavailable(&self.worktree_path))?;
        let lease_id = self.lease_id.to_hex();
        let decode_error = match decode_agent_lease_advisory(&bytes) {
            Ok(advisory) => {
                if advisory.lease_id() != lease_id.as_str() {
                    return Err(fault(ADVISORY_MISMATCH));
                }
                None
            }
            Err(error) => Some(error),
        };
        unlinkat(&self.directory, ADVISORY_FILE, AtFlags::empty())
            .map_err(|error| directory_error(error, &self.worktree_path))?;
        self.active = false;
        self.directory
            .sync_all()
            .map_err(|error| directory_io_error(error, &self.worktree_path))?;
        match decode_error {
            Some(error) => Err(fault(error)),
            None => Ok(()),
        }
    }

    fn lock(&self) -> WorkerResult<File> {
        lock_directory(&self.directory, &self.worktree_path)
    }

    fn read_existing(&self, _service: Option<&LeaseService>) -> WorkerResult<Option<Vec<u8>>> {
        #[cfg(feature = "test-support")]
        if let Some(service) = _service {
            service
                .notify_advisory_publication(AdvisoryPublicationStep::ExistingOpen)
                .map_err(|error| directory_io_error(error, &self.worktree_path))?;
        }
        let descriptor = match openat(
            &self.directory,
            ADVISORY_FILE,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(descriptor) => descriptor,
            Err(Errno::NOENT) => return Ok(None),
            Err(Errno::WOULDBLOCK) => return Err(WorkerError::AdvisoryLockTimedOut),
            Err(error) => return Err(directory_error(error, &self.worktree_path)),
        };
        let file = File::from(descriptor);
        if !file
            .metadata()
            .map_err(|error| directory_io_error(error, &self.worktree_path))?
            .is_file()
        {
            return Err(WorkerError::Operation(Error::AgentLeaseAdvisoryInvalidFile));
        }
        let mut bytes = Vec::new();
        file.take((MAX_AGENT_LEASE_ADVISORY_BYTES + 1) as u64).read_to_end(&mut bytes).map_err(
            |error| {
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    WorkerError::AdvisoryLockTimedOut
                } else {
                    directory_io_error(error, &self.worktree_path)
                }
            },
        )?;
        Ok(Some(bytes))
    }
}

fn lock_directory(directory: &File, worktree_path: &Path) -> WorkerResult<File> {
    lock_directory_from(directory, worktree_path, Instant::now(), None)
}

fn lock_directory_from(
    directory: &File,
    worktree_path: &Path,
    started: Instant,
    _service: Option<&LeaseService>,
) -> WorkerResult<File> {
    let descriptor = openat(
        directory,
        ADVISORY_LOCK,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|error| directory_error(error, worktree_path))?;
    let file = File::from(descriptor);
    #[cfg(feature = "test-support")]
    if let Some(service) = _service {
        service
            .notify_advisory_publication(AdvisoryPublicationStep::PublicationLock)
            .map_err(|error| directory_io_error(error, worktree_path))?;
    }
    lock_file(&file, started, worktree_path)?;
    Ok(file)
}

fn lock_file(file: &File, started: Instant, worktree_path: &Path) -> WorkerResult<()> {
    loop {
        match flock(file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(()),
            Err(Errno::WOULDBLOCK) => retry_lock(started)?,
            Err(error) => return Err(directory_error(error, worktree_path)),
        }
    }
}

fn retry_lock(started: Instant) -> WorkerResult<()> {
    let remaining = ADVISORY_LOCK_TIMEOUT.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(WorkerError::AdvisoryLockTimedOut);
    }
    thread::sleep(ADVISORY_LOCK_RETRY.min(remaining));
    Ok(())
}

impl Drop for AdvisoryPublication {
    fn drop(&mut self) {
        if self.active
            && let Err(error) = self.release()
        {
            eprintln!("{AGENT_LEASE_ADVISORY_OPERATION}: {error}");
        }
    }
}

fn fault(error: impl std::fmt::Display) -> WorkerError {
    WorkerError::Operation(Error::Repo {
        operation: AGENT_LEASE_ADVISORY_OPERATION,
        path: None,
        detail: error.to_string(),
    })
}

fn directory_error(error: Errno, worktree_path: &Path) -> WorkerError {
    if error == Errno::NOENT || error == Errno::NOTDIR {
        unavailable(worktree_path)
    } else {
        fault(error)
    }
}

fn directory_io_error(error: std::io::Error, worktree_path: &Path) -> WorkerError {
    if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) {
        unavailable(worktree_path)
    } else {
        fault(error)
    }
}

fn unavailable(worktree_path: &Path) -> WorkerError {
    WorkerError::Operation(Error::RepositoryPathUnavailable { path: worktree_path.to_path_buf() })
}

impl LeaseSnapshot {
    pub fn to_advisory(
        &self,
        observed_at_unix_ms: u64,
    ) -> Result<AgentLeaseAdvisory, AgentLeaseAdvisoryError> {
        let invalid_expiry = || AgentLeaseAdvisoryError::InvalidField { field: "expires_at" };
        let mut remaining_ms = self
            .remaining
            .as_secs()
            .checked_mul(MILLIS_PER_SECOND)
            .and_then(|seconds| seconds.checked_add(u64::from(self.remaining.subsec_millis())))
            .ok_or_else(invalid_expiry)?;
        if !self.remaining.subsec_nanos().is_multiple_of(NANOS_PER_MILLISECOND) {
            remaining_ms = remaining_ms.checked_add(1).ok_or_else(invalid_expiry)?;
        }
        let expires_at =
            observed_at_unix_ms.checked_add(remaining_ms).ok_or_else(invalid_expiry)?;
        let path = self
            .worktree_path
            .to_str()
            .ok_or(AgentLeaseAdvisoryError::InvalidField { field: "worktree_path" })?;
        let status = match self.status {
            LeaseStatus::Active => AgentLeaseAdvisoryStatus::Active,
            LeaseStatus::Expired => AgentLeaseAdvisoryStatus::Expired,
            LeaseStatus::Broken => AgentLeaseAdvisoryStatus::Broken,
            LeaseStatus::OwnerClosed => AgentLeaseAdvisoryStatus::OwnerClosed,
            LeaseStatus::Draining => AgentLeaseAdvisoryStatus::Draining,
            LeaseStatus::Quarantined => AgentLeaseAdvisoryStatus::Draining,
        };
        AgentLeaseAdvisory::new(
            path.to_owned(),
            self.owner.clone(),
            self.task_id.clone(),
            self.lease_id.to_hex(),
            expires_at,
            status,
        )
    }
}

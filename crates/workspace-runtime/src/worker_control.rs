use crate::repository_scope::RepositoryAdmission;
use rustix::fs::{AtFlags, FlockOperation, Mode, OFlags, flock, open, openat, renameat, unlinkat};
use rustix::io::Errno;
use shared_errors::{Error, Result};
use shared_types::agent_lease::{
    AgentLeaseAdvisoryStatus, MAX_AGENT_LEASE_ADVISORY_BYTES, decode_agent_lease_advisory,
};
use shared_types::{AgentLeaseStatus, AgentWorktreeLease};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::thread;
use std::time::{Duration, Instant};

const ADVISORY: &str = "gitvane-lease.json";
const ADVISORY_LOCK: &str = "gitvane-lease.lock";
const OWNER_LOCK: &str = "gitvane-lease.owner.lock";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const STOP_REQUEST: &str = "gitvane-lease-stop";
const STOP_REQUEST_TEMP_PREFIX: &str = "gitvane-lease-stop-tmp";
const STOP_REQUEST_RANDOM_BYTES: usize = 16;
const STATE_UNAVAILABLE: &str = "remote worker control is unavailable";
const STOP_REQUEST_INVALID: &str = "remote worker stop request is malformed";
const STOP_REQUEST_BYTES: usize = 32;
const OWNER_LEASE_ID_BYTES: usize = STOP_REQUEST_BYTES;
const PUBLICATION_LOCK_TIMEOUT: Duration = Duration::from_secs(2);
const PUBLICATION_LOCK_RETRY: Duration = Duration::from_millis(10);

pub fn listed_worker(admission: &RepositoryAdmission) -> Result<Option<AgentWorktreeLease>> {
    let result = listed_worker_pinned(admission);
    verify_current_path_identity(admission)?;
    result
}

pub fn worker_owner_present(admission: &RepositoryAdmission) -> Result<bool> {
    let directory = worker_metadata_directory(admission)?;
    let owner = match openat(
        &directory,
        OWNER_LOCK,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(descriptor) => File::from(descriptor),
        Err(Errno::NOENT) => {
            verify_current_path_identity(admission)?;
            return Ok(false);
        }
        Err(_) => return Err(unavailable()),
    };
    if !owner.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(unavailable());
    }
    verify_current_path_identity(admission)?;
    Ok(true)
}

fn listed_worker_pinned(admission: &RepositoryAdmission) -> Result<Option<AgentWorktreeLease>> {
    let directory = worker_metadata_directory(admission)?;
    let publication_descriptor = openat(
        &directory,
        ADVISORY_LOCK,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| unavailable())?;
    let publication_lock = File::from(publication_descriptor);
    if !publication_lock.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(unavailable());
    }
    lock_publication(&publication_lock)?;
    let owner = match openat(
        &directory,
        OWNER_LOCK,
        OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(descriptor) => File::from(descriptor),
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    if !owner.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(unavailable());
    }
    match flock(&owner, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => return Ok(None),
        Err(Errno::WOULDBLOCK) => {}
        Err(_) => return Err(unavailable()),
    }
    let mut owner_bytes = Vec::new();
    (&owner)
        .take((OWNER_LEASE_ID_BYTES + 1) as u64)
        .read_to_end(&mut owner_bytes)
        .map_err(|_| unavailable())?;
    validate_stop_request(&owner_bytes).map_err(|_| unavailable())?;
    let descriptor = match openat(
        &directory,
        ADVISORY,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(descriptor) => descriptor,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let file = File::from(descriptor);
    if !file.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    file.take((MAX_AGENT_LEASE_ADVISORY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    let advisory = decode_agent_lease_advisory(&bytes).map_err(|_| unavailable())?;
    if owner_bytes != advisory.lease_id().as_bytes() {
        return Ok(None);
    }
    if advisory.worktree_path() != admission.canonical().to_str().ok_or_else(unavailable)? {
        return Err(unavailable());
    }
    let status = match advisory.status() {
        AgentLeaseAdvisoryStatus::Active => AgentLeaseStatus::Active,
        AgentLeaseAdvisoryStatus::Expired => AgentLeaseStatus::Expired,
        AgentLeaseAdvisoryStatus::Broken => AgentLeaseStatus::Broken,
        AgentLeaseAdvisoryStatus::OwnerClosed => AgentLeaseStatus::OwnerClosed,
        AgentLeaseAdvisoryStatus::Draining => AgentLeaseStatus::Draining,
    };
    Ok(Some(AgentWorktreeLease {
        lease_id: advisory.lease_id().to_owned(),
        worktree_path: advisory.worktree_path().to_owned(),
        owner: advisory.owner().to_owned(),
        task_id: advisory.task_id().to_owned(),
        remaining_ms: 0,
        status,
    }))
}

fn lock_publication(file: &File) -> Result<()> {
    let started = Instant::now();
    loop {
        match flock(file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(()),
            Err(Errno::WOULDBLOCK) => {
                let remaining = PUBLICATION_LOCK_TIMEOUT.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(unavailable());
                }
                thread::sleep(PUBLICATION_LOCK_RETRY.min(remaining));
            }
            Err(_) => return Err(unavailable()),
        }
    }
}

pub fn request_worker_stop(admission: &RepositoryAdmission, lease_id: &str) -> Result<()> {
    validate_stop_request(lease_id.as_bytes())?;
    let directory = worker_metadata_directory(admission)?;
    let existing = match openat(
        &directory,
        STOP_REQUEST,
        OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(descriptor) => Some(File::from(descriptor)),
        Err(Errno::NOENT) => None,
        Err(_) => return Err(unavailable()),
    };
    if let Some(file) = &existing {
        if !file.metadata().map_err(|_| unavailable())?.is_file() {
            return Err(unavailable());
        }
        flock(file, FlockOperation::NonBlockingLockExclusive).map_err(|_| unavailable())?;
        if file.metadata().map_err(|_| unavailable())?.nlink() != 1 {
            return Err(unavailable());
        }
    }
    let mut random = [0u8; STOP_REQUEST_RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let temporary = format!("{STOP_REQUEST_TEMP_PREFIX}-{suffix}");
    let descriptor = openat(
        &directory,
        temporary.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(|_| unavailable())?;
    let mut file = File::from(descriptor);
    let prepared = (|| -> Result<()> {
        file.write_all(lease_id.as_bytes()).map_err(|_| unavailable())?;
        file.sync_all().map_err(|_| unavailable())?;
        verify_current_path_identity(admission)?;
        renameat(&directory, temporary.as_str(), &directory, STOP_REQUEST)
            .map_err(|_| unavailable())
    })();
    if let Err(error) = prepared {
        unlinkat(&directory, temporary.as_str(), AtFlags::empty()).map_err(|_| unavailable())?;
        return Err(error);
    }
    directory.sync_all().map_err(|_| unavailable())
}

pub fn worker_stop_requested(admission: &RepositoryAdmission, lease_id: &str) -> Result<bool> {
    let directory = worker_metadata_directory(admission)?;
    let descriptor = match openat(
        &directory,
        STOP_REQUEST,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(descriptor) => descriptor,
        Err(Errno::NOENT) => return Ok(false),
        Err(_) => return Err(unavailable()),
    };
    let file = File::from(descriptor);
    if !file.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(unavailable());
    }
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(Errno::WOULDBLOCK) => return Ok(false),
        Err(_) => return Err(unavailable()),
    }
    let mut bytes = Vec::new();
    file.take((STOP_REQUEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    validate_stop_request(&bytes)?;
    Ok(bytes == lease_id.as_bytes())
}

fn validate_stop_request(bytes: &[u8]) -> Result<()> {
    if bytes.len() != STOP_REQUEST_BYTES
        || !bytes.iter().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    {
        return Err(Error::Validation { reason: STOP_REQUEST_INVALID.to_owned() });
    }
    Ok(())
}

fn worker_metadata_directory(admission: &RepositoryAdmission) -> Result<File> {
    verify_current_path_identity(admission)?;
    let gitdir = admission.gitdir();
    let common = admission.common();
    if gitdir != common && gitdir.parent() != Some(common.join(WORKTREE_ADMIN_DIRECTORY).as_path())
    {
        return Err(unavailable());
    }
    admission.pinned_gitdir().map_err(|_| unavailable())
}

fn verify_current_path_identity(admission: &RepositoryAdmission) -> Result<()> {
    let current = admission.local().canonicalize().map_err(|_| unavailable())?;
    if current != admission.canonical() {
        return Err(unavailable());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = File::from(open(&current, flags, Mode::empty()).map_err(|_| unavailable())?);
    if !admission.matches_directory(&directory).map_err(|_| unavailable())? {
        return Err(unavailable());
    }
    let path = current.to_str().ok_or_else(unavailable)?;
    if admission
        .with_binding(|| git_engine::repository_metadata(path))
        .map_err(|_| unavailable())?
        != *admission.metadata()
    {
        return Err(unavailable());
    }
    Ok(())
}

fn unavailable() -> Error {
    Error::Validation { reason: STATE_UNAVAILABLE.to_owned() }
}

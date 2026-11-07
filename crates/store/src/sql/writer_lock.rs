use std::path::Path;
use std::time::{Duration, Instant};

use shared_errors::Result;

use crate::sql::database_identity::DatabaseWitness;
use crate::sql::open::sidecar_path;
use crate::sql::tables::SQL_DATABASE_SUBJECT;

pub const WRITER_LOCK_SUFFIX: &str = "-writer.lock";
pub const PEER_PRESENCE_LOCK_SUFFIX: &str = "-peer.lock";
pub const WRITER_LOCK_WAIT: Duration = Duration::from_millis(5_000);
#[cfg(unix)]
const WRITER_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(1);
#[cfg(unix)]
const WRITER_LOCK_OPERATION: &str = "sql_writer_lock";
#[cfg(unix)]
const PEER_PRESENCE_OPERATION: &str = "sql_peer_presence_lock";

#[cfg(unix)]
pub(crate) struct ProfileLock {
    descriptor: std::os::fd::OwnedFd,
    process_id: u32,
}

#[cfg(unix)]
impl Drop for ProfileLock {
    fn drop(&mut self) {
        if self.process_id == std::process::id()
            && rustix::fs::flock(&self.descriptor, rustix::fs::FlockOperation::Unlock).is_err()
        {
            std::process::abort();
        }
    }
}

#[cfg(not(unix))]
pub(crate) struct ProfileLock;

#[cfg(unix)]
fn open_sidecar(
    database_path: &Path,
    suffix: &str,
    operation: &'static str,
) -> Result<std::os::fd::OwnedFd> {
    crate::sidecar_lock::open_private_file(
        &sidecar_path(database_path, suffix),
        rustix::fs::OFlags::empty(),
        operation,
        SQL_DATABASE_SUBJECT,
    )
}

#[cfg(unix)]
fn lock_until(
    database_path: &Path,
    suffix: &str,
    operation: &'static str,
    kind: rustix::fs::FlockOperation,
    deadline: Instant,
) -> Result<ProfileLock> {
    use rustix::io::Errno;
    use shared_errors::Error;

    use crate::sql::error::sql_err;

    let descriptor = open_sidecar(database_path, suffix, operation)?;
    loop {
        match rustix::fs::flock(&descriptor, kind) {
            Ok(()) => return Ok(ProfileLock { descriptor, process_id: std::process::id() }),
            Err(Errno::WOULDBLOCK | Errno::INTR) => {
                if Instant::now() >= deadline {
                    return Err(Error::StoreBusy {
                        operation,
                        table: SQL_DATABASE_SUBJECT.to_owned(),
                    });
                }
                std::thread::sleep(WRITER_LOCK_POLL_INTERVAL);
            }
            Err(error) => return Err(sql_err(operation, SQL_DATABASE_SUBJECT)(error)),
        }
    }
}

pub(crate) fn writer_lock_deadline(dispatched_at: Instant) -> Instant {
    dispatched_at + WRITER_LOCK_WAIT
}

#[cfg(unix)]
pub(crate) fn acquire_writer_lock_until(
    database_path: &Path,
    deadline: Instant,
) -> Result<ProfileLock> {
    lock_until(
        database_path,
        WRITER_LOCK_SUFFIX,
        WRITER_LOCK_OPERATION,
        rustix::fs::FlockOperation::NonBlockingLockExclusive,
        deadline,
    )
}

pub(crate) fn acquire_verified_writer_lock_until(
    database_path: &Path,
    deadline: Instant,
    witness: &DatabaseWitness,
) -> Result<ProfileLock> {
    let lock = acquire_writer_lock_until(database_path, deadline)?;
    witness.verify(database_path)?;
    Ok(lock)
}

#[cfg(unix)]
pub(crate) fn register_peer_presence(database_path: &Path) -> Result<ProfileLock> {
    lock_until(
        database_path,
        PEER_PRESENCE_LOCK_SUFFIX,
        PEER_PRESENCE_OPERATION,
        rustix::fs::FlockOperation::NonBlockingLockShared,
        writer_lock_deadline(Instant::now()),
    )
}

#[cfg(unix)]
pub(crate) fn require_no_live_peers(database_path: &Path) -> Result<ProfileLock> {
    lock_until(
        database_path,
        PEER_PRESENCE_LOCK_SUFFIX,
        PEER_PRESENCE_OPERATION,
        rustix::fs::FlockOperation::NonBlockingLockExclusive,
        Instant::now(),
    )
}

#[cfg(not(unix))]
fn unsupported() -> shared_errors::Error {
    shared_errors::Error::AgentBus { reason: shared_errors::AgentBusRejection::StorageUnavailable }
}

#[cfg(not(unix))]
pub(crate) fn acquire_writer_lock_until(_: &Path, _: Instant) -> Result<ProfileLock> {
    Err(unsupported())
}

#[cfg(not(unix))]
pub(crate) fn register_peer_presence(_: &Path) -> Result<ProfileLock> {
    Err(unsupported())
}

#[cfg(not(unix))]
pub(crate) fn require_no_live_peers(_: &Path) -> Result<ProfileLock> {
    Err(unsupported())
}

#[cfg(all(unix, feature = "test-fixtures"))]
pub struct HeldWriterLock {
    _lock: ProfileLock,
}

#[cfg(all(unix, feature = "test-fixtures"))]
pub fn hold_writer_lock_for_test(database_path: &Path, wait: Duration) -> Result<HeldWriterLock> {
    acquire_writer_lock_until(database_path, Instant::now() + wait)
        .map(|lock| HeldWriterLock { _lock: lock })
}

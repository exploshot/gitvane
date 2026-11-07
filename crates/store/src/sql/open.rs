use std::path::{Path, PathBuf};

use diesel::prelude::*;
use shared_errors::Result;
use shared_errors::{AgentBusRejection, Error};

use crate::secure_fs::{
    create_private_file, create_private_sqlite_file, restrict_existing_sqlite_file,
    restrict_optional_sqlite_file,
};
use crate::sql::connection::establish;
use crate::sql::database_identity::DatabaseWitness;
#[cfg(unix)]
use crate::sql::error::sql_err;
#[cfg(not(unix))]
use crate::sql::error::sql_failure;
use crate::sql::migrate::apply_migrations_under_writer_lock;
use crate::sql::tables::SQL_DATABASE_SUBJECT;

pub const SQL_DATABASE_FILE_NAME: &str = "state.sqlite3";
pub const WAL_SIDECAR_SUFFIX: &str = "-wal";
pub const SHM_SIDECAR_SUFFIX: &str = "-shm";
#[cfg(unix)]
const MIGRATION_LOCK_SUFFIX: &str = "-migration.lock";
const MIGRATION_LOCK_OPERATION: &str = "sql_migration_lock";
const GUI_OWNER_LOCK_SUFFIX: &str = "-gui.lock";
const GUI_OWNER_LOCK_OPERATION: &str = "sql_gui_owner_lock";
const REVIEW_SUBMISSION_LOCK_SUFFIX: &str = "-review-submission.lock";
const REVIEW_SUBMISSION_LOCK_OPERATION: &str = "sql_review_submission_lock";
#[cfg(not(unix))]
const MIGRATION_LOCK_UNSUPPORTED: &str = "cross-process migration locking requires unix";

#[cfg(unix)]
pub(crate) struct GuiOwnerLock {
    descriptor: std::os::fd::OwnedFd,
    process_id: u32,
}

#[cfg(unix)]
impl Drop for GuiOwnerLock {
    fn drop(&mut self) {
        if self.process_id == std::process::id()
            && rustix::fs::flock(&self.descriptor, rustix::fs::FlockOperation::Unlock).is_err()
        {
            std::process::abort();
        }
    }
}
#[cfg(not(unix))]
pub(crate) type GuiOwnerLock = ();
#[cfg(unix)]
pub(crate) type ReviewSubmissionLock = std::os::fd::OwnedFd;
#[cfg(not(unix))]
pub(crate) type ReviewSubmissionLock = ();

#[cfg(unix)]
pub(crate) fn acquire_gui_owner_lock(path: &Path) -> Result<GuiOwnerLock> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let lock_path = sidecar_path(path, GUI_OWNER_LOCK_SUFFIX);
    create_private_file(&lock_path)?;
    let lock = open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(GUI_OWNER_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(GuiOwnerLock { descriptor: lock, process_id: std::process::id() }),
        Err(rustix::io::Errno::WOULDBLOCK) => {
            Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })
        }
        Err(error) => Err(sql_err(GUI_OWNER_LOCK_OPERATION, SQL_DATABASE_SUBJECT)(error)),
    }
}

#[cfg(unix)]
pub(crate) fn acquire_review_submission_lock(
    path: &Path,
    exclusive: bool,
) -> Result<ReviewSubmissionLock> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let lock_path = sidecar_path(path, REVIEW_SUBMISSION_LOCK_SUFFIX);
    create_private_file(&lock_path)?;
    let lock = open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(REVIEW_SUBMISSION_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
    let operation = if exclusive {
        FlockOperation::NonBlockingLockExclusive
    } else {
        FlockOperation::NonBlockingLockShared
    };
    match flock(&lock, operation) {
        Ok(()) => Ok(lock),
        Err(rustix::io::Errno::WOULDBLOCK) => {
            Err(Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy })
        }
        Err(error) => Err(sql_err(REVIEW_SUBMISSION_LOCK_OPERATION, SQL_DATABASE_SUBJECT)(error)),
    }
}

#[cfg(not(unix))]
pub(crate) fn acquire_review_submission_lock(_: &Path, _: bool) -> Result<ReviewSubmissionLock> {
    Err(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })
}

#[cfg(not(unix))]
pub(crate) fn acquire_gui_owner_lock(_: &Path) -> Result<GuiOwnerLock> {
    Err(Error::AgentBus { reason: AgentBusRejection::StorageUnavailable })
}

pub fn sql_database_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(SQL_DATABASE_FILE_NAME)
}

pub fn open_migrated(path: &Path) -> Result<SqliteConnection> {
    open_migrated_witnessed(path).map(|(connection, _)| connection)
}

pub(crate) fn open_migrated_witnessed(path: &Path) -> Result<(SqliteConnection, DatabaseWitness)> {
    with_migration_lock(path, || open_migrated_unlocked(path))
}

#[derive(Clone, Copy)]
pub(crate) enum MigrationLockMode {
    Wait,
    Try,
}

fn open_migrated_unlocked(path: &Path) -> Result<(SqliteConnection, DatabaseWitness)> {
    create_private_sqlite_file(path)?;
    let witness = DatabaseWitness::open(path)?;
    let mut connection = establish(path)?;
    restrict_existing_sqlite_file(path)?;
    restrict_sidecars(path)?;
    apply_migrations_under_writer_lock(&mut connection, path, &witness)?;
    restrict_sidecars(path)?;
    Ok((connection, witness))
}

#[cfg(unix)]
pub(crate) fn with_migration_lock<T>(path: &Path, work: impl FnOnce() -> Result<T>) -> Result<T> {
    with_migration_lock_mode(path, MigrationLockMode::Wait, work)
}

#[cfg(unix)]
pub(crate) fn with_migration_lock_mode<T>(
    path: &Path,
    mode: MigrationLockMode,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let lock_path = sidecar_path(path, MIGRATION_LOCK_SUFFIX);
    create_private_file(&lock_path)?;
    let lock = open(&lock_path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(sql_err(MIGRATION_LOCK_OPERATION, SQL_DATABASE_SUBJECT))?;
    let operation = match mode {
        MigrationLockMode::Wait => FlockOperation::LockExclusive,
        MigrationLockMode::Try => FlockOperation::NonBlockingLockExclusive,
    };
    match flock(&lock, operation) {
        Ok(()) => {}
        Err(rustix::io::Errno::WOULDBLOCK) => {
            return Err(Error::StoreBusy {
                operation: MIGRATION_LOCK_OPERATION,
                table: SQL_DATABASE_SUBJECT.to_owned(),
            });
        }
        Err(error) => return Err(sql_err(MIGRATION_LOCK_OPERATION, SQL_DATABASE_SUBJECT)(error)),
    }
    let result = work();
    drop(lock);
    result
}

#[cfg(all(unix, feature = "test-fixtures"))]
pub fn with_migration_lock_for_test<T>(path: &Path, work: impl FnOnce() -> Result<T>) -> Result<T> {
    with_migration_lock_mode(path, MigrationLockMode::Try, work)
}

#[cfg(not(unix))]
pub(crate) fn with_migration_lock<T>(_: &Path, _work: impl FnOnce() -> Result<T>) -> Result<T> {
    Err(sql_failure(
        MIGRATION_LOCK_OPERATION,
        SQL_DATABASE_SUBJECT,
        MIGRATION_LOCK_UNSUPPORTED.to_string(),
    ))
}

#[cfg(not(unix))]
pub(crate) fn with_migration_lock_mode<T>(
    path: &Path,
    _mode: MigrationLockMode,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    with_migration_lock(path, work)
}

pub(crate) fn restrict_sidecars(path: &Path) -> Result<()> {
    restrict_optional_sqlite_file(&sidecar_path(path, WAL_SIDECAR_SUFFIX))?;
    restrict_optional_sqlite_file(&sidecar_path(path, SHM_SIDECAR_SUFFIX))
}

pub fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut rendered = path.as_os_str().to_os_string();
    rendered.push(suffix);
    PathBuf::from(rendered)
}

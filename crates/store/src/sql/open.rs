use std::path::{Path, PathBuf};

use shared_errors::Result;
use shared_errors::{AgentBusRejection, Error};

use crate::durable_engine::DURABLE_ENGINE_FILE_NAME;
#[cfg(unix)]
use crate::secure_fs::create_private_file;
#[cfg(unix)]
use crate::sql::error::sql_err;
use crate::sql::subjects::SQL_DATABASE_SUBJECT;

pub const GUI_OWNER_LOCK_SUFFIX: &str = "-gui.lock";
const GUI_OWNER_LOCK_OPERATION: &str = "sql_gui_owner_lock";
pub const REVIEW_SUBMISSION_LOCK_SUFFIX: &str = "-review-submission.lock";
const REVIEW_SUBMISSION_LOCK_OPERATION: &str = "sql_review_submission_lock";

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
    app_data_dir.join(DURABLE_ENGINE_FILE_NAME)
}

pub fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut rendered = path.as_os_str().to_os_string();
    rendered.push(suffix);
    PathBuf::from(rendered)
}

use std::path::PathBuf;

#[cfg(unix)]
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

#[cfg(unix)]
use crate::secure_fs::create_private_file;
#[cfg(unix)]
use crate::sql::sidecar_path;

#[cfg(unix)]
const INBOX_LOCK_SUFFIX: &str = "-pr-inbox-";
const INBOX_LOCK_OPERATION: &str = "pull_request_inbox_lock";
const INBOX_LOCK_TABLE: &str = "pull_request_inbox_state";

#[derive(Clone)]
pub struct PullRequestInboxLock {
    #[cfg(unix)]
    database_path: PathBuf,
}

pub struct PullRequestInboxLockGuard {
    #[cfg(unix)]
    _file: std::os::fd::OwnedFd,
}

impl PullRequestInboxLock {
    pub(crate) fn new(database_path: PathBuf) -> Self {
        #[cfg(unix)]
        {
            Self { database_path }
        }
        #[cfg(not(unix))]
        {
            let _ = database_path;
            Self {}
        }
    }

    #[cfg(unix)]
    pub fn acquire(&self, account: &crate::RecordId) -> Result<PullRequestInboxLockGuard> {
        use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

        let digest = Sha256::digest(account.as_str().as_bytes());
        let suffix = format!("{INBOX_LOCK_SUFFIX}{digest:x}");
        let path = sidecar_path(&self.database_path, &suffix);
        create_private_file(&path)?;
        let file = open(&path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(lock_error)?;
        flock(&file, FlockOperation::LockExclusive).map_err(lock_error)?;
        Ok(PullRequestInboxLockGuard { _file: file })
    }

    #[cfg(not(unix))]
    pub fn acquire(&self, _: &crate::RecordId) -> Result<PullRequestInboxLockGuard> {
        Err(Error::Store {
            operation: INBOX_LOCK_OPERATION,
            table: INBOX_LOCK_TABLE.to_owned(),
            detail: "cross-process inbox locking requires Unix".to_owned(),
        })
    }
}

#[cfg(unix)]
fn lock_error(error: rustix::io::Errno) -> Error {
    Error::Store {
        operation: INBOX_LOCK_OPERATION,
        table: INBOX_LOCK_TABLE.to_owned(),
        detail: error.to_string(),
    }
}

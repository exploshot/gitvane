use std::path::PathBuf;

use shared_errors::Result;

#[cfg(not(unix))]
use crate::error::store_failure;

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
        let file = crate::sidecar_lock::acquire(
            &self.database_path,
            INBOX_LOCK_SUFFIX,
            account.as_str(),
            INBOX_LOCK_OPERATION,
            INBOX_LOCK_TABLE,
        )?;
        Ok(PullRequestInboxLockGuard { _file: file })
    }

    #[cfg(not(unix))]
    pub fn acquire(&self, _: &crate::RecordId) -> Result<PullRequestInboxLockGuard> {
        Err(store_failure(
            INBOX_LOCK_OPERATION,
            INBOX_LOCK_TABLE,
            "cross-process inbox locking requires Unix",
        ))
    }
}

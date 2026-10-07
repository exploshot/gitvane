use std::path::PathBuf;

#[cfg(unix)]
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

#[cfg(unix)]
use crate::secure_fs::create_private_file;
#[cfg(unix)]
use crate::sql::sidecar_path;

#[cfg(unix)]
const REFRESH_LOCK_SUFFIX: &str = "-oauth-refresh-";
const REFRESH_LOCK_OPERATION: &str = "provider_oauth_refresh_lock";
const REFRESH_LOCK_TABLE: &str = "provider_profiles_v1";

#[derive(Clone)]
pub struct ProviderRefreshLock {
    #[cfg(unix)]
    database_path: PathBuf,
}

impl ProviderRefreshLock {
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
    pub fn acquire(&self, connection_id: &str) -> Result<std::os::fd::OwnedFd> {
        use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

        let digest = Sha256::digest(connection_id.as_bytes());
        let suffix = format!("{REFRESH_LOCK_SUFFIX}{digest:x}");
        let path = sidecar_path(&self.database_path, &suffix);
        create_private_file(&path)?;
        let lock = open(&path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(lock_error)?;
        flock(&lock, FlockOperation::LockExclusive).map_err(lock_error)?;
        Ok(lock)
    }

    #[cfg(not(unix))]
    pub fn acquire(&self, _: &str) -> Result<()> {
        Err(Error::Store {
            operation: REFRESH_LOCK_OPERATION,
            table: REFRESH_LOCK_TABLE.to_owned(),
            detail: "provider OAuth refresh locking requires Unix".to_owned(),
        })
    }
}

#[cfg(unix)]
fn lock_error(error: rustix::io::Errno) -> Error {
    Error::Store {
        operation: REFRESH_LOCK_OPERATION,
        table: REFRESH_LOCK_TABLE.to_owned(),
        detail: error.to_string(),
    }
}

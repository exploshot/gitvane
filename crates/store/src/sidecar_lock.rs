use std::os::fd::OwnedFd;
use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::Result;

use crate::error::{store_err, store_failure};
use crate::secure_fs::create_private_directory;
use crate::sql::sidecar_path;

const MISSING_PARENT: &str = "sidecar lock path has no parent directory";
const INVALID_FILE: &str = "invalid sidecar lock file";

pub(crate) fn acquire(
    database_path: &Path,
    namespace: &str,
    owner_id: &str,
    operation: &'static str,
    table: &'static str,
) -> Result<OwnedFd> {
    use rustix::fs::{FlockOperation, flock};

    let file = open(database_path, namespace, owner_id, operation, table)?;
    flock(&file, FlockOperation::LockExclusive).map_err(store_err(operation, table))?;
    Ok(file)
}

pub(crate) fn open(
    database_path: &Path,
    namespace: &str,
    owner_id: &str,
    operation: &'static str,
    table: &'static str,
) -> Result<OwnedFd> {
    use std::fs::File;
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::{Mode, OFlags, fchmod};

    let digest = Sha256::digest(owner_id.as_bytes());
    let suffix = format!("{namespace}{digest:x}");
    let path = sidecar_path(database_path, &suffix);
    let parent = path.parent().ok_or_else(|| store_failure(operation, table, MISSING_PARENT))?;
    create_private_directory(parent)?;
    let permissions = Mode::RUSR | Mode::WUSR;
    let file = File::from(
        rustix::fs::open(
            &path,
            OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            permissions,
        )
        .map_err(store_err(operation, table))?,
    );
    let metadata = file.metadata().map_err(store_err(operation, table))?;
    if !metadata.is_file()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.nlink() != 1
    {
        return Err(store_failure(operation, table, INVALID_FILE));
    }
    fchmod(&file, permissions).map_err(store_err(operation, table))?;
    Ok(file.into())
}

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use rustix::fs::{Mode, OFlags, fchmod};
use sha2::{Digest, Sha256};
use shared_errors::Result;

use crate::error::{store_err, store_failure};
use crate::secure_fs::create_private_directory;
use crate::sql::sidecar_path;

const MISSING_PARENT: &str = "sidecar lock path has no parent directory";
const INVALID_FILE: &str = "invalid sidecar lock file";
const PERMISSION_BITS_MASK: u32 = 0o7777;
const PRIVATE_FILE_MODE: u32 = 0o600;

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
    let digest = Sha256::digest(owner_id.as_bytes());
    let suffix = format!("{namespace}{digest:x}");
    let path = sidecar_path(database_path, &suffix);
    let parent = path.parent().ok_or_else(|| store_failure(operation, table, MISSING_PARENT))?;
    create_private_directory(parent)?;
    open_private_file(&path, OFlags::NONBLOCK, operation, table)
}

pub(crate) fn open_private_file(
    path: &Path,
    extra_flags: OFlags,
    operation: &'static str,
    table: &str,
) -> Result<OwnedFd> {
    let file = File::from(
        rustix::fs::open(
            path,
            OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | extra_flags,
            Mode::RUSR | Mode::WUSR,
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
    if metadata.permissions().mode() & PERMISSION_BITS_MASK != PRIVATE_FILE_MODE {
        fchmod(&file, Mode::RUSR | Mode::WUSR).map_err(store_err(operation, table))?;
    }
    Ok(file.into())
}

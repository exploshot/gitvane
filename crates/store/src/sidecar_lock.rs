use std::os::fd::OwnedFd;
use std::path::Path;

use sha2::{Digest, Sha256};
use shared_errors::Result;

use crate::error::store_err;
use crate::secure_fs::create_private_file;
use crate::sql::sidecar_path;

pub(crate) fn acquire(
    database_path: &Path,
    namespace: &str,
    owner_id: &str,
    operation: &'static str,
    table: &'static str,
) -> Result<OwnedFd> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let digest = Sha256::digest(owner_id.as_bytes());
    let suffix = format!("{namespace}{digest:x}");
    let path = sidecar_path(database_path, &suffix);
    create_private_file(&path)?;
    let file = open(&path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(store_err(operation, table))?;
    flock(&file, FlockOperation::LockExclusive).map_err(store_err(operation, table))?;
    Ok(file)
}

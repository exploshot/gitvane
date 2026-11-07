use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::OnceLock;

use shared_errors::{Error, Result};

static RUNTIME_CHILD_LOCK: OnceLock<OwnedFd> = OnceLock::new();

pub fn inherit_into_runtime_children(lock: OwnedFd) -> Result<()> {
    RUNTIME_CHILD_LOCK.set(lock).map_err(|_| Error::OwnedRemoteDataBusy)
}

pub fn runtime_child_lock() -> Option<BorrowedFd<'static>> {
    RUNTIME_CHILD_LOCK.get().map(AsFd::as_fd)
}

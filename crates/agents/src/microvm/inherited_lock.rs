use std::fs::File;
use std::os::fd::OwnedFd;
use std::sync::OnceLock;

use shared_errors::{Error, Result};

const AGENT: &str = "microvm";
const OPERATION: &str = "inherit_owned_data_lock";
const ALREADY_INHERITED: &str = "the owned data lock is already registered for runtime children";

static RUNTIME_CHILD_LOCK: OnceLock<File> = OnceLock::new();

pub fn inherit_into_runtime_children(lock: OwnedFd) -> Result<()> {
    RUNTIME_CHILD_LOCK.set(File::from(lock)).map_err(|_| Error::Agent {
        agent: AGENT.to_owned(),
        operation: OPERATION,
        detail: ALREADY_INHERITED.to_owned(),
    })
}

pub fn runtime_child_lock() -> Option<&'static File> {
    RUNTIME_CHILD_LOCK.get()
}

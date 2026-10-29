use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use shared_errors::{Error, Result};
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::Path;

const RELEASE_UNAVAILABLE: &str = "release directory cannot be held";

pub fn hold_release(executable: &Path) -> Result<File> {
    let unavailable = || Error::StructuralHelperUnavailable {
        path: executable.to_path_buf(),
        reason: RELEASE_UNAVAILABLE,
    };
    let release = executable.parent().ok_or_else(unavailable)?;
    let directory: OwnedFd =
        open(release, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|_| unavailable())?;
    flock(&directory, FlockOperation::LockShared).map_err(|_| unavailable())?;
    Ok(File::from(directory))
}

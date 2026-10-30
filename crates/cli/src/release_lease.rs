use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use shared_errors::{Error, Result};
use std::fs::File;
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const RELEASE_UNAVAILABLE: &str = "release directory cannot be held";
const LAUNCHER_LEASE_UNAVAILABLE: &str = "launcher release lease cannot be closed";
pub const LAUNCHER_LEASE_FD: i32 = 63;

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

pub fn close_launcher_lease(executable: &Path, release: &File) -> Result<()> {
    let unavailable = || Error::StructuralHelperUnavailable {
        path: executable.to_path_buf(),
        reason: LAUNCHER_LEASE_UNAVAILABLE,
    };
    let inherited = match std::fs::metadata(format!("/dev/fd/{LAUNCHER_LEASE_FD}")) {
        Ok(metadata) => metadata,
        Err(error)
            if error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(libc::EBADF) =>
        {
            return Ok(());
        }
        Err(_) => return Err(unavailable()),
    };
    let held = release.metadata().map_err(|_| unavailable())?;
    if inherited.dev() != held.dev() || inherited.ino() != held.ino() {
        return Ok(());
    }
    if unsafe { libc::close(LAUNCHER_LEASE_FD) } != 0 {
        return Err(unavailable());
    }
    Ok(())
}

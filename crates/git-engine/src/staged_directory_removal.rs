use std::io;
use std::path::Path;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, open, openat, statat, unlinkat};
#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::OwnedFd;

const MAX_STAGED_DELETE_ATTEMPTS: usize = 64;
const STAGED_DELETE_RETRY_DELAY: Duration = Duration::from_millis(5);
#[cfg(unix)]
const CURRENT_DIRECTORY_ENTRY: &[u8] = b".";
#[cfg(unix)]
const PARENT_DIRECTORY_ENTRY: &[u8] = b"..";

pub fn remove_staged_directory_with(
    path: &Path,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut attempts_remaining = MAX_STAGED_DELETE_ATTEMPTS;
    loop {
        attempts_remaining -= 1;
        match remove(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error)
                if error.kind() == io::ErrorKind::DirectoryNotEmpty && attempts_remaining > 0 =>
            {
                thread::sleep(STAGED_DELETE_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(unix)]
pub fn remove_staged_directory_without_checkout(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
) -> io::Result<bool> {
    remove_staged_directory_without_checkout_with(
        path,
        provenance_name,
        sidecar_name,
        |directory, name| unlinkat(directory, name, AtFlags::empty()).map_err(io::Error::from),
        |parent, name| unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from),
    )
}

#[cfg(not(unix))]
pub fn remove_staged_directory_without_checkout(
    _path: &Path,
    _provenance_name: Option<&str>,
    _sidecar_name: &str,
) -> io::Result<bool> {
    Ok(false)
}

#[cfg(unix)]
pub fn remove_staged_directory_without_checkout_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    mut remove_file: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
    mut remove_dir: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
) -> io::Result<bool> {
    let Some(parent_path) = path.parent() else {
        return Ok(false);
    };
    let Some(staged_name) = path.file_name() else {
        return Ok(false);
    };
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = match open(parent_path, flags, Mode::empty()) {
        Ok(parent) => parent,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let directory = match openat(&parent, staged_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let entries = Dir::read_from(&directory).map_err(io::Error::from)?;
    for entry in entries {
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name();
        if name.to_bytes() == CURRENT_DIRECTORY_ENTRY || name.to_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        if !provenance_name.is_some_and(|provenance| name.to_bytes() == provenance.as_bytes())
            && name.to_bytes() != sidecar_name.as_bytes()
        {
            return Ok(false);
        }
        let metadata = match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if !FileType::from_raw_mode(metadata.st_mode).is_file() {
            return Ok(false);
        }
    }
    match remove_file(&directory, OsStr::new(sidecar_name)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::IsADirectory | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    }
    if let Some(provenance_name) = provenance_name {
        match remove_file(&directory, OsStr::new(provenance_name)) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::IsADirectory
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
    }
    let staged_metadata = fstat(&directory).map_err(io::Error::from)?;
    let current_metadata = match statat(&parent, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if staged_metadata.st_dev != current_metadata.st_dev
        || staged_metadata.st_ino != current_metadata.st_ino
    {
        return Ok(false);
    }
    match remove_dir(&parent, staged_name) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

use std::fmt::Display;
use std::fs::File;
use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};

pub const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
pub const PRIVATE_FILE_MODE: u32 = 0o600;

const CREATE_DIRECTORY_OPERATION: &str = "create_private_directory";
const CREATE_FILE_OPERATION: &str = "create_private_file";
const RESTRICT_OPERATION: &str = "restrict_permissions";
const SECURE_FS_SUBJECT: &str = "app_data_files";
const MISSING_FILE_DETAIL: &str = "cannot restrict permissions on a file that does not exist";
const NOT_A_DIRECTORY_DETAIL: &str = "path exists and is not a directory";
const FOREIGN_DIRECTORY_DETAIL: &str = "app data directory is not owned by the current user";
const PRIVATE_DIRECTORY_DETAIL: &str = "app data directory permissions are not private";

pub(crate) fn create_private_directory(path: &Path) -> Result<()> {
    for ancestor in absent_ancestors(path) {
        create_owned_directory(&ancestor)?;
    }
    ensure_directory(path)?;
    open_private_directory(path).map(drop)
}

pub(crate) fn create_private_file(path: &Path) -> Result<()> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        create_private_directory(parent)?;
    }
    open_private(path)
}

pub(crate) fn restrict_existing_file(path: &Path) -> Result<()> {
    if restrict_file(path)? {
        return Ok(());
    }
    Err(Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: MISSING_FILE_DETAIL.to_string(),
    })
}

pub(crate) fn restrict_optional_file(path: &Path) -> Result<()> {
    restrict_file(path).map(drop)
}

fn absent_ancestors(path: &Path) -> Vec<PathBuf> {
    let mut absent: Vec<PathBuf> = path
        .ancestors()
        .take_while(|candidate| !candidate.as_os_str().is_empty() && !candidate.exists())
        .map(Path::to_path_buf)
        .collect();
    absent.reverse();
    absent
}

fn create_owned_directory(path: &Path) -> Result<()> {
    match std::fs::create_dir(path) {
        Ok(()) => open_private_directory(path).map(drop),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(secure_fs_err(CREATE_DIRECTORY_OPERATION)(error)),
    }
}

fn ensure_directory(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    Err(Error::Store {
        operation: CREATE_DIRECTORY_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: NOT_A_DIRECTORY_DETAIL.to_string(),
    })
}

#[cfg(unix)]
const PRIVATE_FILE_PERMISSIONS: rustix::fs::Mode =
    rustix::fs::Mode::RUSR.union(rustix::fs::Mode::WUSR);

#[cfg(unix)]
const PRIVATE_DIRECTORY_PERMISSIONS: rustix::fs::Mode =
    PRIVATE_FILE_PERMISSIONS.union(rustix::fs::Mode::XUSR);

#[cfg(unix)]
fn open_private(path: &Path) -> Result<()> {
    use rustix::fs::OFlags;

    let file = rustix::fs::open(
        path,
        OFlags::CREATE | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        PRIVATE_FILE_PERMISSIONS,
    )
    .map_err(secure_fs_err(CREATE_FILE_OPERATION))?;
    rustix::fs::fchmod(&file, PRIVATE_FILE_PERMISSIONS)
        .map_err(secure_fs_err(CREATE_FILE_OPERATION))
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> Result<bool> {
    use rustix::fs::OFlags;

    let file = match rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    ) {
        Ok(file) => file,
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(false),
        Err(error) => return Err(secure_fs_err(RESTRICT_OPERATION)(error)),
    };
    rustix::fs::fchmod(&file, PRIVATE_FILE_PERMISSIONS)
        .map(|()| true)
        .map_err(secure_fs_err(RESTRICT_OPERATION))
}

#[cfg(unix)]
pub(crate) fn open_private_directory(path: &Path) -> Result<File> {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::OFlags;

    let directory = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(secure_fs_err(RESTRICT_OPERATION))?,
    );
    let metadata = directory.metadata().map_err(secure_fs_err(RESTRICT_OPERATION))?;
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Store {
            operation: RESTRICT_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: FOREIGN_DIRECTORY_DETAIL.to_string(),
        });
    }
    rustix::fs::fchmod(&directory, PRIVATE_DIRECTORY_PERMISSIONS)
        .map_err(secure_fs_err(RESTRICT_OPERATION))?;
    let restricted = directory.metadata().map_err(secure_fs_err(RESTRICT_OPERATION))?;
    if restricted.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Store {
            operation: RESTRICT_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: FOREIGN_DIRECTORY_DETAIL.to_string(),
        });
    }
    if restricted.mode() & 0o7777 == PRIVATE_DIRECTORY_MODE {
        return Ok(directory);
    }
    Err(Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PRIVATE_DIRECTORY_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map(drop)
        .map_err(secure_fs_err(CREATE_FILE_OPERATION))
}

#[cfg(not(unix))]
fn restrict_file(path: &Path) -> Result<bool> {
    Ok(path.is_file())
}

#[cfg(not(unix))]
pub(crate) fn open_private_directory(path: &Path) -> Result<File> {
    File::open(path).map_err(secure_fs_err(RESTRICT_OPERATION))
}

fn secure_fs_err<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: error.to_string(),
    }
}

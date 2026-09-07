use std::path::Path;

use shared_errors::{Error, Result};

pub const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
pub const PRIVATE_FILE_MODE: u32 = 0o600;

const CREATE_DIRECTORY_OPERATION: &str = "create_private_directory";
const CREATE_FILE_OPERATION: &str = "create_private_file";
const RESTRICT_OPERATION: &str = "restrict_permissions";
const SECURE_FS_SUBJECT: &str = "app_data_files";
const MISSING_FILE_DETAIL: &str = "cannot restrict permissions on a file that does not exist";

pub(crate) fn create_private_directory(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(secure_fs_err(CREATE_DIRECTORY_OPERATION))?;
    restrict_directory(path)
}

pub(crate) fn create_private_file(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        create_private_directory(parent)?;
    }
    open_private(path)?;
    restrict_file(path)
}

pub(crate) fn restrict_existing_file(path: &Path) -> Result<()> {
    if !path.exists() {
        return Err(Error::Store {
            operation: RESTRICT_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: MISSING_FILE_DETAIL.to_string(),
        });
    }
    restrict_file(path)
}

pub(crate) fn restrict_optional_file(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    restrict_file(path)
}

#[cfg(unix)]
fn open_private(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(PRIVATE_FILE_MODE)
        .open(path)
        .map(drop)
        .map_err(secure_fs_err(CREATE_FILE_OPERATION))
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

#[cfg(unix)]
fn restrict_directory(path: &Path) -> Result<()> {
    set_mode(path, PRIVATE_DIRECTORY_MODE)
}

#[cfg(not(unix))]
fn restrict_directory(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> Result<()> {
    set_mode(path, PRIVATE_FILE_MODE)
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(secure_fs_err(RESTRICT_OPERATION))
}

fn secure_fs_err(operation: &'static str) -> impl FnOnce(std::io::Error) -> Error {
    move |error| Error::Store {
        operation,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: error.to_string(),
    }
}

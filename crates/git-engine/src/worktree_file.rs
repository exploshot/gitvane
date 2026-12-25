use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::SystemTime;

use git2::FileMode;
use tempfile::{Builder, PathPersistError, TempPath};

use crate::atomic_write::{
    NEW_FILE_MODE, copy_metadata, ensure_writable, holds, open_original, sync_file,
};
use crate::discard::LINK_MODE;

const EXECUTE_BITS: u32 = 0o111;
const READ_BITS: u32 = 0o444;
const EXCLUSIVE_RENAME_UNSUPPORTED: [i32; 3] = [libc::ENOTSUP, libc::EOPNOTSUPP, libc::EPERM];

pub(crate) enum Standing<'a> {
    Nothing,
    Anything,
    Holding(&'a [u8]),
}

#[derive(Clone, Copy)]
pub(crate) enum Durability {
    Synced,
    Cached,
}

pub(crate) fn replace(
    path: &Path,
    content: &[u8],
    mode: u32,
    standing: Standing<'_>,
    durability: Durability,
) -> io::Result<bool> {
    let parent = path.parent().ok_or_else(|| io::Error::other("destination has no parent"))?;
    fs::create_dir_all(parent)?;
    let original = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => {
            fs::remove_dir(path)?;
            None
        }
        Ok(found) if found.is_file() && matches!(standing, Standing::Holding(_)) => {
            ensure_writable(path, &found)?;
            Some(open_original(path)?)
        }
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let temporary = match mode == LINK_MODE {
        true => Builder::new()
            .make_in(parent, |name| symlink(OsStr::from_bytes(content), name))?
            .into_temp_path(),
        false => written(parent, content, mode, original.as_ref(), durability)?,
    };
    if let Standing::Holding(expected) = standing
        && !holds(path, expected)?
    {
        return Ok(false);
    }
    match standing {
        Standing::Nothing => persist_new(temporary, path),
        Standing::Anything | Standing::Holding(_) => temporary.persist(path),
    }
    .map_err(|error| error.error)?;
    if matches!(durability, Durability::Synced) {
        sync_file(&fs::File::open(parent)?)?;
    }
    Ok(true)
}

fn persist_new(temporary: TempPath, path: &Path) -> Result<(), PathPersistError> {
    match temporary.persist_noclobber(path) {
        Err(refused) if renames_without_exclusivity(&refused.error, path) => {
            refused.path.persist(path)
        }
        persisted => persisted,
    }
}

fn renames_without_exclusivity(error: &io::Error, path: &Path) -> bool {
    error.raw_os_error().is_some_and(|code| EXCLUSIVE_RENAME_UNSUPPORTED.contains(&code))
        && matches!(
            fs::symlink_metadata(path),
            Err(missing) if missing.kind() == io::ErrorKind::NotFound
        )
}

fn written(
    parent: &Path,
    content: &[u8],
    mode: u32,
    original: Option<&fs::File>,
    durability: Durability,
) -> io::Result<TempPath> {
    let mut temporary =
        Builder::new().permissions(Permissions::from_mode(NEW_FILE_MODE)).tempfile_in(parent)?;
    temporary.write_all(content)?;
    if let Some(original) = original {
        copy_metadata(original, temporary.as_file())?;
        temporary.as_file().set_modified(SystemTime::now())?;
    }
    let bits = temporary.as_file().metadata()?.permissions().mode();
    let wanted = match mode == u32::from(FileMode::BlobExecutable) {
        true => bits | ((bits & READ_BITS) >> 2),
        false => bits & !EXECUTE_BITS,
    };
    temporary.as_file().set_permissions(Permissions::from_mode(wanted))?;
    if matches!(durability, Durability::Synced) {
        sync_file(temporary.as_file())?;
    }
    Ok(temporary.into_temp_path())
}

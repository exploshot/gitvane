use std::path::Path;

use shared_errors::{Error, Result};

use crate::repository_scope::repository_identity_from_directory;

const CLONE_IDENTITY_OPERATION: &str = "clone_identity";
const CLONE_ROOT_NOT_UTF8: &str = "repository path is not UTF-8";
const IDENTITY_SEPARATOR: char = '|';

pub fn clone_identity(root: &Path) -> Result<Option<String>> {
    let path = root
        .to_str()
        .ok_or_else(|| Error::Validation { reason: CLONE_ROOT_NOT_UTF8.to_owned() })?;
    let metadata = git_engine::repository_metadata(path)?;
    let Some(created) = created_at(metadata.gitdir())? else { return Ok(None) };
    let root = repository_identity_from_directory(root)?;
    let gitdir = repository_identity_from_directory(metadata.gitdir())?;
    Ok(Some(format!(
        "{}{IDENTITY_SEPARATOR}{}{IDENTITY_SEPARATOR}{created}",
        root.as_str(),
        gitdir.as_str()
    )))
}

fn unreadable(path: &Path, detail: String) -> Error {
    Error::Repo { operation: CLONE_IDENTITY_OPERATION, path: Some(path.to_path_buf()), detail }
}

#[cfg(target_os = "linux")]
fn created_at(directory: &Path) -> Result<Option<String>> {
    use rustix::fs::{AtFlags, CWD, StatxFlags, statx};

    let stat = match statx(CWD, directory, AtFlags::empty(), StatxFlags::BTIME) {
        Err(rustix::io::Errno::NOSYS) => return Ok(None),
        stat => stat.map_err(|error| unreadable(directory, error.to_string()))?,
    };
    let recorded = stat.stx_mask & StatxFlags::BTIME.bits() != 0 && stat.stx_btime.tv_sec > 0;
    Ok(recorded.then(|| format!("{}.{}", stat.stx_btime.tv_sec, stat.stx_btime.tv_nsec)))
}

#[cfg(not(target_os = "linux"))]
fn created_at(directory: &Path) -> Result<Option<String>> {
    let created = match directory.metadata().and_then(|metadata| metadata.created()) {
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => return Ok(None),
        created => created.map_err(|error| unreadable(directory, error.to_string()))?,
    };
    Ok(created
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .filter(|since_epoch| since_epoch.as_secs() > 0)
        .map(|since_epoch| since_epoch.as_nanos().to_string()))
}

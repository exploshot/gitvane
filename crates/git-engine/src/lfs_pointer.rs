use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Odb, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::Error;

use crate::repository::git_err;

pub(crate) const LFS_POINTER_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1\n";
pub(crate) const LFS_POINTER_MAX_BYTES: usize = 1024;
const LFS_OID_HEX_LEN: usize = 64;
const LFS_OID_PREFIX: &str = "sha256:";
const LFS_DEFAULT_DIR_NAME: &str = "lfs";
const LFS_OBJECTS_DIR_NAME: &str = "objects";
const LFS_STORAGE_CONFIG_KEY: &str = "lfs.storage";
const LFS_CONFIG_OPERATION: &str = "lfs_storage_config";
const LFS_OBJECT_READ_OPERATION: &str = "lfs_object_read";
const LFS_COMMITTED_POINTER_HEADER_OPERATION: &str = "lfs_committed_pointer_header";
const LFS_COMMITTED_POINTER_READ_OPERATION: &str = "lfs_committed_pointer_read";

pub(crate) fn is_lfs_pointer(bytes: &[u8]) -> bool {
    bytes.starts_with(LFS_POINTER_PREFIX)
}

pub(crate) struct LfsPointer {
    pub(crate) oid: String,
    pub(crate) size: u64,
}

pub(crate) fn parse_lfs_pointer(bytes: &[u8]) -> Option<LfsPointer> {
    if bytes.len() > LFS_POINTER_MAX_BYTES || !is_lfs_pointer(bytes) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let mut oid = None;
    let mut size = None;
    for line in text.lines() {
        let (key, value) = line.split_once(' ')?;
        match key {
            "oid" => {
                oid = value
                    .strip_prefix(LFS_OID_PREFIX)
                    .filter(|hex| is_lower_hex_oid(hex))
                    .map(str::to_owned);
            }
            "size" => size = value.parse::<u64>().ok(),
            _ => {}
        }
    }
    Some(LfsPointer { oid: oid?, size: size? })
}

fn is_lower_hex_oid(value: &str) -> bool {
    value.len() == LFS_OID_HEX_LEN
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn committed_pointer(odb: &Odb<'_>, oid: Oid) -> Result<Option<LfsPointer>, Error> {
    if oid.is_zero() {
        return Ok(None);
    }
    let header = match odb.read_header(oid) {
        Ok(header) => header,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(LFS_COMMITTED_POINTER_HEADER_OPERATION, error)),
    };
    if header.1 != ObjectType::Blob || header.0 > LFS_POINTER_MAX_BYTES {
        return Ok(None);
    }
    let object =
        odb.read(oid).map_err(|error| git_err(LFS_COMMITTED_POINTER_READ_OPERATION, error))?;
    Ok(parse_lfs_pointer(object.data()))
}

pub(crate) enum PointerContent {
    NotAPointer,
    Found { bytes: Vec<u8> },
    NotOnComputer { size: u64 },
    Damaged { size: u64 },
    TooLarge { size: u64 },
}

pub(crate) fn resolve_pointer_content(
    repo: &Repository,
    blob_bytes: &[u8],
    limit: usize,
) -> Result<PointerContent, Error> {
    let Some(pointer) = parse_lfs_pointer(blob_bytes) else {
        return Ok(PointerContent::NotAPointer);
    };
    if pointer.size > limit as u64 {
        return Ok(PointerContent::TooLarge { size: pointer.size });
    }
    let path = lfs_object_path(repo, &pointer.oid)?;
    let mut file = match locate_lfs_object(&path)? {
        LocatedObject::Missing => return Ok(PointerContent::NotOnComputer { size: pointer.size }),
        LocatedObject::NotRegular => return Ok(PointerContent::Damaged { size: pointer.size }),
        LocatedObject::Found(file) => file,
    };
    let metadata = file.metadata().map_err(|error| lfs_object_error(&path, error))?;
    if metadata.len() != pointer.size {
        return Ok(PointerContent::Damaged { size: pointer.size });
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(pointer.size)
        .read_to_end(&mut bytes)
        .map_err(|error| lfs_object_error(&path, error))?;
    if bytes.len() as u64 != pointer.size || format!("{:x}", Sha256::digest(&bytes)) != pointer.oid
    {
        return Ok(PointerContent::Damaged { size: pointer.size });
    }
    Ok(PointerContent::Found { bytes })
}

pub(crate) fn probe_lfs_object(
    repo: &Repository,
    pointer: &LfsPointer,
) -> Result<shared_types::LfsBlobStatus, Error> {
    let path = lfs_object_path(repo, &pointer.oid)?;
    let size = pointer.size;
    match locate_lfs_object(&path)? {
        LocatedObject::Missing => Ok(shared_types::LfsBlobStatus::NotDownloaded { size }),
        LocatedObject::NotRegular => Ok(shared_types::LfsBlobStatus::Damaged { size }),
        LocatedObject::Found(file) => {
            let metadata = file.metadata().map_err(|error| lfs_object_error(&path, error))?;
            if metadata.len() == size {
                Ok(shared_types::LfsBlobStatus::Found { size })
            } else {
                Ok(shared_types::LfsBlobStatus::Damaged { size })
            }
        }
    }
}

enum LocatedObject {
    Missing,
    NotRegular,
    Found(File),
}

fn locate_lfs_object(path: &Path) -> Result<LocatedObject, Error> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocatedObject::Missing);
        }
        Err(error) => return Err(lfs_object_error(path, error)),
    };
    if !metadata.is_file() {
        return Ok(LocatedObject::NotRegular);
    }
    let file = open_lfs_object(path).map_err(|error| lfs_object_error(path, error))?;
    let opened_metadata = file.metadata().map_err(|error| lfs_object_error(path, error))?;
    if !opened_metadata.is_file() {
        return Ok(LocatedObject::NotRegular);
    }
    Ok(LocatedObject::Found(file))
}

fn lfs_object_path(repo: &Repository, oid_hex: &str) -> Result<PathBuf, Error> {
    let common = repo.commondir();
    let storage_root = match lfs_storage_override(repo)? {
        Some(configured) if configured.is_absolute() => configured,
        Some(configured) => common.join(configured),
        None => common.join(LFS_DEFAULT_DIR_NAME),
    };
    Ok(storage_root
        .join(LFS_OBJECTS_DIR_NAME)
        .join(&oid_hex[0..2])
        .join(&oid_hex[2..4])
        .join(oid_hex))
}

fn lfs_storage_override(repo: &Repository) -> Result<Option<PathBuf>, Error> {
    let config = repo.config().map_err(|error| git_err(LFS_CONFIG_OPERATION, error))?;
    match config.get_path(LFS_STORAGE_CONFIG_KEY) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(LFS_CONFIG_OPERATION, error)),
    }
}

fn lfs_object_error(path: &Path, error: std::io::Error) -> Error {
    Error::Repo {
        operation: LFS_OBJECT_READ_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}

#[cfg(unix)]
fn open_lfs_object(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_lfs_object(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

#[cfg(test)]
#[path = "../tests/unit/lfs_pointer.rs"]
mod lfs_pointer_tests;

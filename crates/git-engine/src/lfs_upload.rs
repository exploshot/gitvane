use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use git2::Repository;
use sha2::{Digest, Sha256};
use shared_errors::{Error, LfsDownloadRefusal};

use crate::atomic_write::{NEW_FILE_MODE, sync_file};
use crate::lfs_fetch::free_bytes;
use crate::lfs_pointer::{
    LfsObject, create_real_directory, ensure_safe_object_directories, lfs_object_path,
    lfs_object_to_download, lfs_storage_root, lfs_temporary_directory, object_matches,
    retire_stale_write_attempts, store_write_error,
};
use crate::repository::open_repository;

const UPLOAD_PREFIX: &str = "gitvane-lfs-upload-";

fn refused(reason: LfsDownloadRefusal) -> Error {
    Error::LfsDownload { host: None, reason }
}

fn upload_path(repo: &Repository, object: &LfsObject) -> Result<PathBuf, Error> {
    Ok(lfs_temporary_directory(repo)?.join(format!("{UPLOAD_PREFIX}{}", object.oid())))
}

fn removed(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(store_write_error(path, error)),
        _ => Ok(()),
    }
}

pub fn receive_lfs_part(
    repo_path: &str,
    blob_oid: &str,
    offset: u64,
    bytes: &[u8],
) -> Result<bool, Error> {
    let object = lfs_object_to_download(repo_path, blob_oid, None)?;
    let repo = open_repository(repo_path)?;
    let upload = upload_path(&repo, &object)?;
    let received = if object_matches(&lfs_object_path(&repo, object.oid())?, &object)? {
        Ok(true)
    } else {
        append(&repo, &upload, &object, offset, bytes)
    };
    if !matches!(received, Ok(false)) {
        removed(&upload)?;
    }
    received
}

fn append(
    repo: &Repository,
    upload: &Path,
    object: &LfsObject,
    offset: u64,
    bytes: &[u8],
) -> Result<bool, Error> {
    let mismatch = || refused(LfsDownloadRefusal::ContentMismatch);
    let end = offset
        .checked_add(bytes.len() as u64)
        .filter(|end| *end <= object.size())
        .ok_or_else(mismatch)?;
    let starts = offset == 0;
    if starts {
        let storage = lfs_storage_root(repo)?;
        fs::create_dir_all(&storage).map_err(|error| store_write_error(&storage, error))?;
        let folder = lfs_temporary_directory(repo)?;
        create_real_directory(&folder)?;
        retire_stale_write_attempts(&folder)?;
        removed(upload)?;
        if free_bytes(&folder)? < object.size() {
            return Err(refused(LfsDownloadRefusal::StoreFull));
        }
    }
    let failed = |error| store_write_error(upload, error);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(starts)
        .mode(NEW_FILE_MODE)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(upload)
        .map_err(
            |error| if error.kind() == ErrorKind::NotFound { mismatch() } else { failed(error) },
        )?;
    let metadata = file.metadata().map_err(failed)?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() != offset {
        return Err(mismatch());
    }
    file.seek(SeekFrom::End(0)).and_then(|_| file.write_all(bytes)).map_err(failed)?;
    if end < object.size() {
        return Ok(false);
    }
    if hash_of(&mut file, object.size()).map_err(failed)? != object.oid() {
        return Err(mismatch());
    }
    publish(repo, upload, &file, object).map(|()| true)
}

fn hash_of(file: &mut File, size: u64) -> io::Result<String> {
    file.rewind()?;
    let mut hasher = Sha256::new();
    io::copy(&mut file.take(size), &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn publish(repo: &Repository, upload: &Path, file: &File, object: &LfsObject) -> Result<(), Error> {
    let folder = ensure_safe_object_directories(&lfs_storage_root(repo)?, object.oid())?;
    let path = lfs_object_path(repo, object.oid())?;
    let failed = |error| store_write_error(&path, error);
    match fs::symlink_metadata(&path) {
        Ok(existing) if !existing.is_file() => {
            return Err(refused(LfsDownloadRefusal::StoreUnsafe));
        }
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(failed(error)),
        _ => {}
    }
    sync_file(file).map_err(failed)?;
    fs::rename(upload, &path).map_err(failed)?;
    File::open(folder).and_then(|folder| sync_file(&folder)).map_err(failed)
}

pub fn abandon_lfs_upload(repo_path: &str, blob_oid: &str) -> Result<(), Error> {
    let object = lfs_object_to_download(repo_path, blob_oid, None)?;
    removed(&upload_path(&open_repository(repo_path)?, &object)?)
}

pub fn remove_lfs_uploads(repo_path: &str) -> Result<(), Error> {
    let folder = lfs_temporary_directory(&open_repository(repo_path)?)?;
    let failed = |error| store_write_error(&folder, error);
    let entries = match fs::read_dir(&folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        entries => entries.map_err(failed)?,
    };
    for entry in entries {
        let entry = entry.map_err(failed)?;
        if entry.file_name().as_encoded_bytes().starts_with(UPLOAD_PREFIX.as_bytes()) {
            removed(&entry.path())?;
        }
    }
    Ok(())
}

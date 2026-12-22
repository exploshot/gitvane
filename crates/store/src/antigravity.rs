use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{FlockOperation, OFlags, flock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use shared_errors::{AntigravityDownloadFailure, Error, MicroVmRefusal, MicroVmStage, Result};
use tempfile::NamedTempFile;

use crate::guest_layer_cache::GUEST_DISK_FILE_MODE;
use crate::secure_fs::{create_private_directory, create_private_file};
use crate::sidecar_lock::open_private_file;

const DIRECTORY: &str = "antigravity";
const PROGRAM_FILE: &str = "program";
const TEMPORARY_PREFIX: &str = ".download-";
const ABANDONED_DOWNLOAD_IDLE: Duration = Duration::from_secs(60 * 60);
const RECORD_FILE: &str = "program.json";
const ACCOUNT_DISK_FILE: &str = "antigravity-account.ext4";
const ACCOUNT_LOCK_FILE: &str = "antigravity-account.lock";
const ACCOUNT_SIGNED_IN_FILE: &str = "antigravity-signed-in";
const OPEN_OPERATION: &str = "open_antigravity_account";
const RECORD_BYTE_LIMIT: u64 = 4096;
const PROGRAM_BYTE_LIMIT: u64 = 512 * 1024 * 1024;
const SECTOR_BYTES: u64 = 512;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct AntigravityPin {
    pub version: &'static str,
    pub url: &'static str,
    pub sha512: &'static str,
    pub archive_bytes: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgramRecord {
    version: String,
    sha256: [u8; 32],
    bytes: u64,
}

pub struct AntigravityProgram {
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub bytes: u64,
}

pub struct AntigravityDownload {
    directory: PathBuf,
    archive: NamedTempFile,
    digest: Sha512,
    received: u64,
    pin: AntigravityPin,
}

pub fn antigravity_program(data_dir: &Path, version: &str) -> Result<Option<AntigravityProgram>> {
    let directory = data_dir.join(DIRECTORY);
    let mut bytes = Vec::new();
    match File::open(directory.join(RECORD_FILE)) {
        Ok(file) => file.take(RECORD_BYTE_LIMIT).read_to_end(&mut bytes).map_err(storage)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(storage(error)),
    };
    let record: ProgramRecord = serde_json::from_slice(&bytes)
        .map_err(|_| download_failed(AntigravityDownloadFailure::Storage))?;
    if record.version != version {
        return Ok(None);
    }
    let path = directory.join(PROGRAM_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == record.bytes => {
            Ok(Some(AntigravityProgram { path, sha256: record.sha256, bytes: record.bytes }))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(storage(error)),
    }
}

impl AntigravityDownload {
    pub fn begin(data_dir: &Path, pin: AntigravityPin) -> Result<Self> {
        let directory = data_dir.join(DIRECTORY);
        create_private_directory(&directory)?;
        remove_abandoned_downloads(&directory)?;
        let archive = temporary_file(&directory)?;
        Ok(Self { directory, archive, digest: Sha512::new(), received: 0, pin })
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.received = self
            .received
            .checked_add(chunk.len() as u64)
            .filter(|received| *received <= self.pin.archive_bytes)
            .ok_or_else(|| download_failed(AntigravityDownloadFailure::ChecksumMismatch))?;
        self.digest.update(chunk);
        self.archive.write_all(chunk).map_err(storage)
    }

    pub fn install(self) -> Result<()> {
        let Self { directory, mut archive, digest, received, pin } = self;
        if received != pin.archive_bytes {
            return Err(download_failed(AntigravityDownloadFailure::Interrupted));
        }
        if format!("{:x}", digest.finalize()) != pin.sha512 {
            return Err(download_failed(AntigravityDownloadFailure::ChecksumMismatch));
        }
        archive.seek(SeekFrom::Start(0)).map_err(storage)?;
        let mut program = temporary_file(&directory)?;
        let (sha256, bytes) = unpack_program(archive.as_file_mut(), program.as_file_mut())?;
        program
            .as_file()
            .set_permissions(fs::Permissions::from_mode(GUEST_DISK_FILE_MODE))
            .map_err(storage)?;
        program.as_file().sync_all().map_err(storage)?;
        let mut record = temporary_file(&directory)?;
        serde_json::to_writer(
            record.as_file_mut(),
            &ProgramRecord { version: pin.version.to_owned(), sha256, bytes },
        )
        .map_err(|_| download_failed(AntigravityDownloadFailure::Storage))?;
        record.as_file().sync_all().map_err(storage)?;
        program.persist(directory.join(PROGRAM_FILE)).map_err(|error| storage(error.error))?;
        record.persist(directory.join(RECORD_FILE)).map_err(|error| storage(error.error))?;
        File::open(&directory).and_then(|directory| directory.sync_all()).map_err(storage)
    }
}

fn temporary_file(directory: &Path) -> Result<NamedTempFile> {
    tempfile::Builder::new().prefix(TEMPORARY_PREFIX).tempfile_in(directory).map_err(storage)
}

fn remove_abandoned_downloads(directory: &Path) -> Result<()> {
    for entry in fs::read_dir(directory).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        if !entry.file_name().as_encoded_bytes().starts_with(TEMPORARY_PREFIX.as_bytes()) {
            continue;
        }
        let modified = match entry.metadata() {
            Ok(metadata) => metadata.modified().map_err(storage)?,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(storage(error)),
        };
        if modified.elapsed().is_ok_and(|idle| idle > ABANDONED_DOWNLOAD_IDLE) {
            remove_file(&entry.path())
                .map_err(|_| download_failed(AntigravityDownloadFailure::Storage))?;
        }
    }
    Ok(())
}

fn unpack_program(archive: &mut File, program: &mut File) -> Result<([u8; 32], u64)> {
    let invalid = || download_failed(AntigravityDownloadFailure::InvalidArchive);
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut entries = archive.entries().map_err(|_| invalid())?;
    let mut entry = entries.next().ok_or_else(invalid)?.map_err(|_| invalid())?;
    let size = entry.size();
    if !entry.header().entry_type().is_file()
        || entry.path().map_err(|_| invalid())? != Path::new(DIRECTORY)
        || size == 0
        || size > PROGRAM_BYTE_LIMIT
    {
        return Err(invalid());
    }
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    let mut written = 0_u64;
    loop {
        let count = entry.read(&mut buffer).map_err(|_| invalid())?;
        if count == 0 {
            break;
        }
        written += count as u64;
        if written > size {
            return Err(invalid());
        }
        digest.update(&buffer[..count]);
        program.write_all(&buffer[..count]).map_err(storage)?;
    }
    if written != size {
        return Err(invalid());
    }
    drop(entry);
    if entries.next().is_some() {
        return Err(invalid());
    }
    let bytes = size.next_multiple_of(SECTOR_BYTES);
    for _ in size..bytes {
        digest.update([0]);
        program.write_all(&[0]).map_err(storage)?;
    }
    Ok((digest.finalize().into(), bytes))
}

pub struct AntigravityAccountDisk {
    profile: PathBuf,
    path: PathBuf,
    _lock: OwnedFd,
}

impl AntigravityAccountDisk {
    pub fn lease(profile: &Path, bytes: u64) -> Result<Self> {
        let lock = open_private_file(
            &profile.join(ACCOUNT_LOCK_FILE),
            OFlags::NONBLOCK,
            OPEN_OPERATION,
            ACCOUNT_LOCK_FILE,
        )?;
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(rustix::io::Errno::WOULDBLOCK) => {
                return Err(account_refused(MicroVmRefusal::AccountDiskInUse));
            }
            Err(_) => return Err(account_refused(MicroVmRefusal::AccountDiskUnavailable)),
        }
        let path = profile.join(ACCOUNT_DISK_FILE);
        let disk = File::from(open_private_file(
            &path,
            OFlags::NONBLOCK,
            OPEN_OPERATION,
            ACCOUNT_DISK_FILE,
        )?);
        let length = disk.metadata().map_err(account_unavailable)?.size();
        if length == 0 {
            disk.set_len(bytes).map_err(account_unavailable)?;
        } else if length != bytes {
            return Err(account_refused(MicroVmRefusal::AccountDiskUnavailable));
        }
        Ok(Self { profile: profile.to_path_buf(), path, _lock: lock })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record_sign_in(&self) -> Result<()> {
        create_private_file(&self.profile.join(ACCOUNT_SIGNED_IN_FILE))
    }

    pub fn clear_sign_in(&self) -> Result<()> {
        remove_file(&self.profile.join(ACCOUNT_SIGNED_IN_FILE))
    }

    pub fn delete(self) -> Result<()> {
        self.clear_sign_in()?;
        remove_file(&self.path)
    }
}

pub fn antigravity_signed_in(profile: &Path) -> Result<bool> {
    match fs::symlink_metadata(profile.join(ACCOUNT_SIGNED_IN_FILE)) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(account_unavailable(error)),
    }
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(account_unavailable(error)),
    }
}

fn account_unavailable(_error: std::io::Error) -> Error {
    account_refused(MicroVmRefusal::AccountDiskUnavailable)
}

fn account_refused(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Mount, reason }
}

fn storage(_error: std::io::Error) -> Error {
    download_failed(AntigravityDownloadFailure::Storage)
}

fn download_failed(failure: AntigravityDownloadFailure) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::AntigravityDownloadFailed(failure),
    }
}

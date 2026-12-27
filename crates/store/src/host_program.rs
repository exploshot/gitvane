use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use shared_errors::{
    Error, HostProgramKind, MicroVmRefusal, MicroVmStage, ProgramDownloadFailure, Result,
};
use shared_types::host_program::{HostProgramPin, ProgramChecksum};
use tempfile::NamedTempFile;

use crate::guest_layer_cache::GUEST_DISK_FILE_MODE;
use crate::secure_fs::create_private_directory;

const PROGRAM_FILE: &str = "program";
const TEMPORARY_PREFIX: &str = ".download-";
const ABANDONED_DOWNLOAD_IDLE: Duration = Duration::from_secs(60 * 60);
const RECORD_FILE: &str = "program.json";
const RECORD_BYTE_LIMIT: u64 = 4096;
const PROGRAM_BYTE_LIMIT: u64 = 512 * 1024 * 1024;
const SECTOR_BYTES: u64 = 512;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgramRecord {
    version: String,
    sha256: [u8; 32],
    bytes: u64,
}

pub struct HostProgram {
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub bytes: u64,
}

pub struct ProgramDownload {
    directory: PathBuf,
    archive: NamedTempFile,
    received: u64,
    pin: HostProgramPin,
}

type Step<T> = std::result::Result<T, ProgramDownloadFailure>;

pub fn host_program(data_dir: &Path, pin: &HostProgramPin) -> Result<Option<HostProgram>> {
    installed(&data_dir.join(directory_name(pin.kind)), pin.version)
        .map_err(|failure| download_failed(pin.kind, failure))
}

pub fn verified_host_program(data_dir: &Path, pin: &HostProgramPin) -> Result<Option<HostProgram>> {
    let Some(program) = host_program(data_dir, pin)? else {
        return Ok(None);
    };
    let actual = File::open(&program.path)
        .map_err(storage)
        .and_then(|mut file| hex_digest::<Sha256>(&mut file))
        .map_err(|failure| download_failed(pin.kind, failure))?;
    if actual == hex(&program.sha256) {
        return Ok(Some(program));
    }
    remove_host_program(data_dir, pin.kind)?;
    Ok(None)
}

fn installed(directory: &Path, version: &str) -> Step<Option<HostProgram>> {
    let mut bytes = Vec::new();
    match File::open(directory.join(RECORD_FILE)) {
        Ok(file) => file.take(RECORD_BYTE_LIMIT).read_to_end(&mut bytes).map_err(storage)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(storage(error)),
    };
    let record: ProgramRecord =
        serde_json::from_slice(&bytes).map_err(|_| ProgramDownloadFailure::Storage)?;
    if record.version != version {
        return Ok(None);
    }
    let path = directory.join(PROGRAM_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == record.bytes => {
            Ok(Some(HostProgram { path, sha256: record.sha256, bytes: record.bytes }))
        }
        Ok(_) => Ok(None),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(storage(error)),
    }
}

pub fn remove_host_program(data_dir: &Path, kind: HostProgramKind) -> Result<()> {
    match fs::remove_dir_all(data_dir.join(directory_name(kind))) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(download_failed(kind, storage(error))),
    }
}

impl ProgramDownload {
    pub fn begin(data_dir: &Path, pin: HostProgramPin) -> Result<Self> {
        let directory = data_dir.join(directory_name(pin.kind));
        create_private_directory(&directory)?;
        let archive = remove_abandoned_downloads(&directory)
            .and_then(|()| temporary_file(&directory))
            .map_err(|failure| download_failed(pin.kind, failure))?;
        Ok(Self { directory, archive, received: 0, pin })
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<()> {
        let kind = self.pin.kind;
        self.received = self
            .received
            .checked_add(chunk.len() as u64)
            .filter(|received| *received <= self.pin.download_bytes)
            .ok_or_else(|| download_failed(kind, ProgramDownloadFailure::ChecksumMismatch))?;
        self.archive.write_all(chunk).map_err(|error| download_failed(kind, storage(error)))
    }

    pub fn install(self) -> Result<()> {
        let kind = self.pin.kind;
        self.store().map_err(|failure| download_failed(kind, failure))
    }

    fn store(self) -> Step<()> {
        let Self { directory, mut archive, received, pin } = self;
        if received != pin.download_bytes {
            return Err(ProgramDownloadFailure::Interrupted);
        }
        archive.seek(SeekFrom::Start(0)).map_err(storage)?;
        if !matches_checksum(archive.as_file_mut(), pin.checksum)? {
            return Err(ProgramDownloadFailure::ChecksumMismatch);
        }
        archive.seek(SeekFrom::Start(0)).map_err(storage)?;
        let mut program = temporary_file(&directory)?;
        let (sha256, bytes) = match pin.archive_entry {
            Some(name) => unpack_program(archive.as_file_mut(), program.as_file_mut(), name)?,
            None => copy_program(archive.as_file_mut(), program.as_file_mut(), received)?,
        };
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
        .map_err(|_| ProgramDownloadFailure::Storage)?;
        record.as_file().sync_all().map_err(storage)?;
        program.persist(directory.join(PROGRAM_FILE)).map_err(|error| storage(error.error))?;
        record.persist(directory.join(RECORD_FILE)).map_err(|error| storage(error.error))?;
        File::open(&directory).and_then(|directory| directory.sync_all()).map_err(storage)
    }
}

fn temporary_file(directory: &Path) -> Step<NamedTempFile> {
    tempfile::Builder::new().prefix(TEMPORARY_PREFIX).tempfile_in(directory).map_err(storage)
}

fn remove_abandoned_downloads(directory: &Path) -> Step<()> {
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
            match fs::remove_file(entry.path()) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
        }
    }
    Ok(())
}

fn matches_checksum(file: &mut File, checksum: ProgramChecksum) -> Step<bool> {
    let (actual, expected) = match checksum {
        ProgramChecksum::Sha256(expected) => (hex_digest::<Sha256>(file)?, expected),
        ProgramChecksum::Sha512(expected) => (hex_digest::<Sha512>(file)?, expected),
    };
    Ok(actual == expected)
}

fn hex_digest<D: Digest + std::io::Write>(file: &mut File) -> Step<String> {
    let mut digest = D::new();
    std::io::copy(file, &mut digest).map_err(storage)?;
    Ok(hex(&digest.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unpack_program(archive: &mut File, program: &mut File, name: &str) -> Step<([u8; 32], u64)> {
    let invalid = |_| ProgramDownloadFailure::InvalidArchive;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut entries = archive.entries().map_err(invalid)?;
    let mut entry =
        entries.next().ok_or(ProgramDownloadFailure::InvalidArchive)?.map_err(invalid)?;
    let size = entry.size();
    if !entry.header().entry_type().is_file() || entry.path().map_err(invalid)? != Path::new(name) {
        return Err(ProgramDownloadFailure::InvalidArchive);
    }
    let written = copy_program(&mut entry, program, size)?;
    drop(entry);
    if entries.next().is_some() {
        return Err(ProgramDownloadFailure::InvalidArchive);
    }
    Ok(written)
}

fn copy_program(source: &mut impl Read, program: &mut File, size: u64) -> Step<([u8; 32], u64)> {
    if size == 0 || size > PROGRAM_BYTE_LIMIT {
        return Err(ProgramDownloadFailure::InvalidArchive);
    }
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    let mut written = 0_u64;
    loop {
        let count = source.read(&mut buffer).map_err(|_| ProgramDownloadFailure::InvalidArchive)?;
        if count == 0 {
            break;
        }
        written += count as u64;
        if written > size {
            return Err(ProgramDownloadFailure::InvalidArchive);
        }
        digest.update(&buffer[..count]);
        program.write_all(&buffer[..count]).map_err(|_| ProgramDownloadFailure::Storage)?;
    }
    if written != size {
        return Err(ProgramDownloadFailure::InvalidArchive);
    }
    let bytes = size.next_multiple_of(SECTOR_BYTES);
    for _ in size..bytes {
        digest.update([0]);
        program.write_all(&[0]).map_err(|_| ProgramDownloadFailure::Storage)?;
    }
    Ok((digest.finalize().into(), bytes))
}

fn directory_name(kind: HostProgramKind) -> &'static str {
    match kind {
        HostProgramKind::Antigravity => "antigravity",
        HostProgramKind::ClaudeCode => "claude-code-program",
    }
}

fn storage(_error: std::io::Error) -> ProgramDownloadFailure {
    ProgramDownloadFailure::Storage
}

fn download_failed(kind: HostProgramKind, failure: ProgramDownloadFailure) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::ProgramDownloadFailed { program: kind, failure },
    }
}

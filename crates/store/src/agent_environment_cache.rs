use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use tempfile::NamedTempFile;

use crate::error::store_err;

pub const AGENT_ENVIRONMENT_CACHE_BUDGET_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const CACHE_DIRECTORY: &str = "agent-environment-cache";
const LOCK_NAME: &str = ".lock";
const IMAGE_SUFFIX: &str = ".img";
const RECORD_SUFFIX: &str = ".json";
const SETUP_SUFFIX: &str = ".setup";
const SETUP_DECISION_SUFFIX: &str = ".decision";
const SETUP_RAN_BYTES: &[u8] = b"ran";
const SETUP_SKIPPED_BYTES: &[u8] = b"skipped";
const CACHE_SUBJECT: &str = "agent_environment_cache";
const KEY_HEX_BYTES: usize = 64;
const DIGEST_HEX_BYTES: usize = 64;
const DIRECTORY_MODE: u32 = 0o700;
const MODE_BITS: u32 = 0o777;
const PRIVATE_FILE_MODE: Mode = Mode::RUSR.union(Mode::WUSR);
const MAX_RECORD_BYTES: u64 = 1024;
const MAX_RECORD_READ_BYTES: u64 = MAX_RECORD_BYTES + 1;
const COPY_BUFFER_BYTES: usize = 64 * 1024;
const MAX_SETUP_RECORDS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentEnvironmentCacheStatus {
    pub entries: usize,
    pub bytes: u64,
    pub budget_bytes: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotRecord {
    bytes: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedAgentEnvironmentSnapshot {
    key: String,
    sha256: String,
}

impl SelectedAgentEnvironmentSnapshot {
    pub fn key(&self) -> &str {
        &self.key
    }
}

pub struct AgentEnvironmentCache {
    directory: PathBuf,
    budget_bytes: u64,
}

fn failure(operation: &'static str, detail: impl std::fmt::Display) -> Error {
    store_err(operation, CACHE_SUBJECT)(detail)
}

fn valid_key(key: &str) -> bool {
    key.len() == KEY_HEX_BYTES
        && key.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn image_name(key: &str) -> String {
    format!("{key}{IMAGE_SUFFIX}")
}

fn record_name(key: &str) -> String {
    format!("{key}{RECORD_SUFFIX}")
}

fn setup_name(key: &str) -> String {
    format!("{key}{SETUP_SUFFIX}")
}

fn setup_decision_name(key: &str) -> String {
    format!("{key}{SETUP_DECISION_SUFFIX}")
}

fn private_file(path: &Path) -> Result<File> {
    let file = File::from(
        open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|error| failure("open", error))?,
    );
    let metadata = file.metadata().map_err(|error| failure("metadata", error))?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(failure("identity", "snapshot file is not private"));
    }
    Ok(file)
}

impl AgentEnvironmentCache {
    pub fn budget_bytes(&self) -> u64 {
        self.budget_bytes
    }

    pub fn open(app_data_dir: &Path) -> Result<Self> {
        Self::with_budget(app_data_dir, AGENT_ENVIRONMENT_CACHE_BUDGET_BYTES)
    }

    pub fn with_budget(app_data_dir: &Path, budget_bytes: u64) -> Result<Self> {
        if budget_bytes == 0 {
            return Err(failure("budget", "snapshot budget must be positive"));
        }
        let directory = app_data_dir.join(CACHE_DIRECTORY);
        fs::create_dir_all(app_data_dir).map_err(|error| failure("app_data_directory", error))?;
        match fs::create_dir(&directory) {
            Ok(()) => fs::set_permissions(&directory, fs::Permissions::from_mode(DIRECTORY_MODE))
                .map_err(|error| failure("permissions", error))?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(failure("create_directory", error)),
        }
        let metadata =
            fs::symlink_metadata(&directory).map_err(|error| failure("directory", error))?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.permissions().mode() & MODE_BITS != DIRECTORY_MODE
        {
            return Err(failure("directory", "snapshot directory is not private"));
        }
        Ok(Self { directory, budget_bytes })
    }

    pub fn stage_image(&self) -> Result<NamedTempFile> {
        NamedTempFile::new_in(&self.directory).map_err(|error| failure("temp_image", error))
    }

    fn lock(&self) -> Result<File> {
        let lock = File::from(
            open(
                self.directory.join(LOCK_NAME),
                OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                PRIVATE_FILE_MODE,
            )
            .map_err(|error| failure("open_lock", error))?,
        );
        let metadata = lock.metadata().map_err(|error| failure("lock_metadata", error))?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(failure("lock_identity", "snapshot lock is not private"));
        }
        flock(&lock, FlockOperation::LockExclusive).map_err(|error| failure("lock", error))?;
        Ok(lock)
    }

    fn read_record(&self, key: &str) -> Result<Option<SnapshotRecord>> {
        let path = self.directory.join(record_name(key));
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failure("record_metadata", error)),
        }
        let file = private_file(&path)?;
        let mut bytes = Vec::new();
        file.take(MAX_RECORD_READ_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|error| failure("read_record", error))?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(failure("decode_record", "snapshot record exceeds the size limit"));
        }
        let record: SnapshotRecord =
            serde_json::from_slice(&bytes).map_err(|error| failure("decode_record", error))?;
        if record.bytes > self.budget_bytes
            || record.sha256.len() != DIGEST_HEX_BYTES
            || !record
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(failure("decode_record", "invalid snapshot record"));
        }
        Ok(Some(record))
    }

    fn entries(&self) -> Result<Vec<(String, u64, SystemTime)>> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.directory).map_err(|error| failure("list", error))? {
            let item = item.map_err(|error| failure("list_entry", error))?;
            let name = item.file_name();
            let name =
                name.to_str().ok_or_else(|| failure("entry_name", "non UTF-8 cache entry"))?;
            let Some(key) = name.strip_suffix(IMAGE_SUFFIX) else {
                continue;
            };
            if !valid_key(key) {
                return Err(failure("entry_name", "invalid snapshot cache entry"));
            }
            let file = private_file(&item.path())?;
            let metadata = file.metadata().map_err(|error| failure("entry_metadata", error))?;
            let modified = metadata.modified().map_err(|error| failure("entry_modified", error))?;
            entries.push((key.to_owned(), metadata.len(), modified));
        }
        Ok(entries)
    }

    pub fn status(&self) -> Result<AgentEnvironmentCacheStatus> {
        let _lock = self.lock()?;
        let entries = self.entries()?;
        let bytes = entries.iter().try_fold(0_u64, |total, (_, size, _)| {
            total.checked_add(*size).ok_or_else(|| failure("status", "snapshot total overflows"))
        })?;
        Ok(AgentEnvironmentCacheStatus {
            entries: entries.len(),
            bytes,
            budget_bytes: self.budget_bytes,
        })
    }

    pub fn contains(&self, key: &str) -> Result<bool> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let Some(record) = self.read_record(key)? else {
            return Ok(false);
        };
        self.image_matches_record(key, &record)
    }

    fn image_matches_record(&self, key: &str, record: &SnapshotRecord) -> Result<bool> {
        let image = self.directory.join(image_name(key));
        match fs::symlink_metadata(&image) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(failure("image_metadata", error)),
        }
        let mut file = private_file(&image)?;
        let metadata = file.metadata().map_err(|error| failure("metadata", error))?;
        if metadata.len() != record.bytes {
            return Ok(false);
        }
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; COPY_BUFFER_BYTES];
        loop {
            let count = file.read(&mut buffer).map_err(|error| failure("read", error))?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        Ok(format!("{:x}", hasher.finalize()) == record.sha256)
    }

    pub fn select_setup_snapshot(
        &self,
        key: &str,
    ) -> Result<Option<SelectedAgentEnvironmentSnapshot>> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let Some(record) = self.read_record(key)? else {
            return Ok(None);
        };
        if !self.image_matches_record(key, &record)? || !self.setup_recorded_unlocked(key)? {
            return Ok(None);
        }
        Ok(Some(SelectedAgentEnvironmentSnapshot { key: key.to_owned(), sha256: record.sha256 }))
    }

    pub fn selected_snapshot_available(
        &self,
        selected: &SelectedAgentEnvironmentSnapshot,
    ) -> Result<bool> {
        let _lock = self.lock()?;
        let Some(record) = self.read_record(selected.key())? else {
            return Ok(false);
        };
        Ok(record.sha256 == selected.sha256
            && self.image_matches_record(selected.key(), &record)?
            && self.setup_recorded_unlocked(selected.key())?)
    }

    pub fn setup_recorded(&self, key: &str) -> Result<bool> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        self.setup_recorded_unlocked(key)
    }

    fn setup_recorded_unlocked(&self, key: &str) -> Result<bool> {
        let path = self.directory.join(setup_name(key));
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let file = private_file(&path)?;
                let mut contents = Vec::new();
                file.take(MAX_RECORD_READ_BYTES)
                    .read_to_end(&mut contents)
                    .map_err(|error| failure("read_setup", error))?;
                Ok(contents == key.as_bytes())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(failure("setup_metadata", error)),
        }
    }

    pub fn record_setup(&self, key: &str) -> Result<()> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let mut record =
            NamedTempFile::new_in(&self.directory).map_err(|error| failure("temp_setup", error))?;
        record.write_all(key.as_bytes()).map_err(|error| failure("write_setup", error))?;
        record.as_file().sync_all().map_err(|error| failure("sync_setup", error))?;
        record
            .persist(self.directory.join(setup_name(key)))
            .map_err(|error| failure("publish_setup", error))?;
        self.evict_setup_records(key)
    }

    fn evict_setup_records(&self, keep: &str) -> Result<()> {
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.directory).map_err(|error| failure("list_setup", error))? {
            let item = item.map_err(|error| failure("list_setup_entry", error))?;
            let name = item.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| failure("setup_entry_name", "non UTF-8 setup entry"))?;
            let Some(key) = name.strip_suffix(SETUP_SUFFIX) else {
                continue;
            };
            if !valid_key(key) {
                return Err(failure("setup_entry_name", "invalid setup entry"));
            }
            let modified = private_file(&item.path())?
                .metadata()
                .map_err(|error| failure("setup_metadata", error))?
                .modified()
                .map_err(|error| failure("setup_modified", error))?;
            entries.push((key.to_owned(), modified));
        }
        entries.sort_by_key(|(_, modified)| *modified);
        let mut excess = entries.len().saturating_sub(MAX_SETUP_RECORDS);
        for (key, _) in entries {
            if excess == 0 {
                break;
            }
            if key == keep {
                continue;
            }
            for name in [setup_name(&key), setup_decision_name(&key)] {
                let path = self.directory.join(name);
                match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(failure("evict_setup", error)),
                }
            }
            excess -= 1;
        }
        Ok(())
    }

    pub fn record_setup_decision(&self, key: &str, skipped: bool) -> Result<()> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let mut record = NamedTempFile::new_in(&self.directory)
            .map_err(|error| failure("temp_decision", error))?;
        let value = if skipped { SETUP_SKIPPED_BYTES } else { SETUP_RAN_BYTES };
        record.write_all(value).map_err(|error| failure("write_decision", error))?;
        record.as_file().sync_all().map_err(|error| failure("sync_decision", error))?;
        record
            .persist(self.directory.join(setup_decision_name(key)))
            .map_err(|error| failure("publish_decision", error))?;
        Ok(())
    }

    pub fn last_setup_skipped(&self, key: &str) -> Result<Option<bool>> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let path = self.directory.join(setup_decision_name(key));
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                let file = private_file(&path)?;
                let mut contents = Vec::new();
                file.take(MAX_RECORD_READ_BYTES)
                    .read_to_end(&mut contents)
                    .map_err(|error| failure("read_decision", error))?;
                if contents == SETUP_RAN_BYTES {
                    Ok(Some(false))
                } else if contents == SETUP_SKIPPED_BYTES {
                    Ok(Some(true))
                } else {
                    Err(failure("read_decision", "invalid setup decision"))
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failure("decision_metadata", error)),
        }
    }

    pub fn restore_into(&self, key: &str, destination: &mut File) -> Result<bool> {
        Ok(self.restore_into_with_source(key, destination)?.is_some())
    }

    pub fn restore_into_with_source(
        &self,
        key: &str,
        destination: &mut File,
    ) -> Result<Option<File>> {
        self.restore_into_with_source_checked(key, None, destination)
    }

    pub fn restore_selected_into_with_source(
        &self,
        selected: &SelectedAgentEnvironmentSnapshot,
        destination: &mut File,
    ) -> Result<Option<File>> {
        self.restore_into_with_source_checked(
            selected.key(),
            Some(selected.sha256.as_str()),
            destination,
        )
    }

    fn restore_into_with_source_checked(
        &self,
        key: &str,
        expected_sha256: Option<&str>,
        destination: &mut File,
    ) -> Result<Option<File>> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let Some(record) = self.read_record(key)? else {
            return Ok(None);
        };
        if expected_sha256.is_some_and(|expected| expected != record.sha256.as_str()) {
            return Ok(None);
        }
        let path = self.directory.join(image_name(key));
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failure("image_metadata", error)),
        }
        let mut image = private_file(&path)?;
        if image.metadata().map_err(|error| failure("metadata", error))?.len() != record.bytes {
            return Ok(None);
        }
        if destination.metadata().map_err(|error| failure("destination", error))?.len()
            != record.bytes
        {
            return Err(failure("restore", "snapshot destination has a different size"));
        }
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; COPY_BUFFER_BYTES];
        loop {
            let count = image.read(&mut buffer).map_err(|error| failure("read", error))?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        if format!("{:x}", hasher.finalize()) != record.sha256 {
            return Ok(None);
        }
        image.seek(SeekFrom::Start(0)).map_err(|error| failure("seek", error))?;
        destination.seek(SeekFrom::Start(0)).map_err(|error| failure("seek", error))?;
        let mut copied = 0_u64;
        let mut copied_hasher = Sha256::new();
        while copied < record.bytes {
            let remaining = (record.bytes - copied).min(buffer.len() as u64) as usize;
            let count =
                image.read(&mut buffer[..remaining]).map_err(|error| failure("read", error))?;
            if count == 0 {
                reset_destination(destination, record.bytes)?;
                return Ok(None);
            }
            copied_hasher.update(&buffer[..count]);
            destination.write_all(&buffer[..count]).map_err(|error| failure("write", error))?;
            copied += count as u64;
        }
        if format!("{:x}", copied_hasher.finalize()) != record.sha256 {
            reset_destination(destination, record.bytes)?;
            return Ok(None);
        }
        destination.sync_all().map_err(|error| failure("sync", error))?;
        image.set_modified(SystemTime::now()).map_err(|error| failure("touch", error))?;
        Ok(Some(image))
    }

    pub fn publish(&self, key: &str, source: &Path) -> Result<()> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        let mut source = private_file(source)?;
        let bytes = source.metadata().map_err(|error| failure("metadata", error))?.len();
        if bytes > self.budget_bytes {
            return Err(failure("budget", "snapshot exceeds cache budget"));
        }
        let mut image =
            NamedTempFile::new_in(&self.directory).map_err(|error| failure("temp_image", error))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; COPY_BUFFER_BYTES];
        let mut copied = 0_u64;
        loop {
            let count = source.read(&mut buffer).map_err(|error| failure("read", error))?;
            if count == 0 {
                break;
            }
            copied = copied
                .checked_add(count as u64)
                .ok_or_else(|| failure("copy", "snapshot length overflows"))?;
            hasher.update(&buffer[..count]);
            image.write_all(&buffer[..count]).map_err(|error| failure("write", error))?;
        }
        if copied != bytes {
            return Err(failure("copy", "snapshot changed during publication"));
        }
        image.as_file().sync_all().map_err(|error| failure("sync", error))?;
        let record = SnapshotRecord { bytes, sha256: format!("{:x}", hasher.finalize()) };
        let mut metadata = NamedTempFile::new_in(&self.directory)
            .map_err(|error| failure("temp_record", error))?;
        serde_json::to_writer(&mut metadata, &record)
            .map_err(|error| failure("encode_record", error))?;
        metadata.as_file().sync_all().map_err(|error| failure("sync", error))?;
        image
            .persist(self.directory.join(image_name(key)))
            .map_err(|error| failure("publish_image", error))?;
        metadata
            .persist(self.directory.join(record_name(key)))
            .map_err(|error| failure("publish_record", error))?;
        self.evict_to_budget(Some(key))
    }

    fn evict_to_budget(&self, keep: Option<&str>) -> Result<()> {
        let mut entries = self.entries()?;
        let mut bytes = entries.iter().try_fold(0_u64, |total, (_, size, _)| {
            total.checked_add(*size).ok_or_else(|| failure("budget", "snapshot total overflows"))
        })?;
        entries.sort_by_key(|(_, _, modified)| *modified);
        for (key, size, _) in entries {
            if bytes <= self.budget_bytes {
                break;
            }
            if Some(key.as_str()) == keep {
                continue;
            }
            self.remove_entry(&key)?;
            bytes = bytes
                .checked_sub(size)
                .ok_or_else(|| failure("budget", "snapshot total underflows"))?;
        }
        if bytes > self.budget_bytes {
            return Err(failure("budget", "snapshot cache cannot satisfy budget"));
        }
        Ok(())
    }

    fn remove_entry(&self, key: &str) -> Result<()> {
        for name in [image_name(key), record_name(key), setup_name(key), setup_decision_name(key)] {
            let path = self.directory.join(name);
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(failure("remove", error)),
            }
        }
        Ok(())
    }

    pub fn rebuild(&self, key: &str) -> Result<()> {
        if !valid_key(key) {
            return Err(failure("key", "invalid snapshot key"));
        }
        let _lock = self.lock()?;
        self.remove_entry(key)
    }

    pub fn prune(&self) -> Result<usize> {
        let _lock = self.lock()?;
        let entries = self.entries()?;
        let count = entries.len();
        for (key, _, _) in entries {
            self.remove_entry(&key)?;
        }
        for item in fs::read_dir(&self.directory).map_err(|error| failure("list", error))? {
            let item = item.map_err(|error| failure("list_entry", error))?;
            let name = item.file_name();
            let name =
                name.to_str().ok_or_else(|| failure("entry_name", "non UTF-8 cache entry"))?;
            let key = name
                .strip_suffix(SETUP_SUFFIX)
                .or_else(|| name.strip_suffix(SETUP_DECISION_SUFFIX));
            if let Some(key) = key {
                if !valid_key(key) {
                    return Err(failure("entry_name", "invalid setup cache entry"));
                }
                fs::remove_file(item.path()).map_err(|error| failure("remove_setup", error))?;
            }
        }
        Ok(count)
    }
}

fn reset_destination(destination: &mut File, bytes: u64) -> Result<()> {
    destination.seek(SeekFrom::Start(0)).map_err(|error| failure("seek", error))?;
    let zeros = [0_u8; COPY_BUFFER_BYTES];
    let mut cleared = 0_u64;
    while cleared < bytes {
        let remaining = (bytes - cleared).min(zeros.len() as u64) as usize;
        destination.write_all(&zeros[..remaining]).map_err(|error| failure("write", error))?;
        cleared += remaining as u64;
    }
    destination.sync_all().map_err(|error| failure("sync", error))
}

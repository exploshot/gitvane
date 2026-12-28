use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, OFlags, flock};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};

use crate::secure_fs::create_private_file;
use crate::sidecar_lock::open_private_file;

const ACCOUNT_DISK_FILE: &str = "antigravity-account.ext4";
const STAGED_DISK_FILE: &str = "antigravity-account.new.ext4";
const ACCOUNT_LOCK_FILE: &str = "antigravity-account.lock";
const ACCOUNT_SIGNED_IN_FILE: &str = "antigravity-signed-in";
const OPEN_OPERATION: &str = "open_antigravity_account";

pub struct AntigravityAccountDisk {
    profile: PathBuf,
    path: PathBuf,
    _lock: OwnedFd,
}

impl AntigravityAccountDisk {
    pub fn lease(profile: &Path, bytes: u64) -> Result<Self> {
        let lock = lock_account(profile)?;
        Self::open(profile, ACCOUNT_DISK_FILE, bytes, lock)
    }

    pub fn lease_sign_in(profile: &Path, bytes: u64) -> Result<Self> {
        let lock = lock_account(profile)?;
        remove_file(&profile.join(STAGED_DISK_FILE))?;
        Self::open(profile, STAGED_DISK_FILE, bytes, lock)
    }

    fn open(profile: &Path, name: &'static str, bytes: u64, lock: OwnedFd) -> Result<Self> {
        let path = profile.join(name);
        let disk = File::from(open_private_file(&path, OFlags::NONBLOCK, OPEN_OPERATION, name)?);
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

    pub fn record_sign_in(&self, subject: &str) -> Result<()> {
        let account = self.profile.join(ACCOUNT_DISK_FILE);
        if self.path != account {
            File::open(&self.path).and_then(|disk| disk.sync_all()).map_err(account_unavailable)?;
            fs::rename(&self.path, &account).map_err(account_unavailable)?;
        }
        let marker = self.profile.join(ACCOUNT_SIGNED_IN_FILE);
        create_private_file(&marker)?;
        fs::write(&marker, subject).map_err(account_unavailable)
    }

    pub fn discard_attempt(&self) -> Result<()> {
        remove_file(&self.profile.join(STAGED_DISK_FILE))
    }

    pub fn delete(self) -> Result<()> {
        remove_file(&self.profile.join(ACCOUNT_SIGNED_IN_FILE))?;
        self.discard_attempt()?;
        remove_file(&self.profile.join(ACCOUNT_DISK_FILE))
    }
}

fn lock_account(profile: &Path) -> Result<OwnedFd> {
    let lock = open_private_file(
        &profile.join(ACCOUNT_LOCK_FILE),
        OFlags::NONBLOCK,
        OPEN_OPERATION,
        ACCOUNT_LOCK_FILE,
    )?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(lock),
        Err(rustix::io::Errno::WOULDBLOCK) => {
            Err(account_refused(MicroVmRefusal::AccountDiskInUse))
        }
        Err(_) => Err(account_refused(MicroVmRefusal::AccountDiskUnavailable)),
    }
}

pub fn antigravity_signed_in(profile: &Path) -> Result<bool> {
    match fs::symlink_metadata(profile.join(ACCOUNT_SIGNED_IN_FILE)) {
        Ok(metadata) => Ok(metadata.is_file() && antigravity_sign_in_subject(profile)?.is_some()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(account_unavailable(error)),
    }
}

pub fn antigravity_sign_in_subject(profile: &Path) -> Result<Option<String>> {
    match fs::read_to_string(profile.join(ACCOUNT_SIGNED_IN_FILE)) {
        Ok(subject) => Ok(Some(subject).filter(|subject| !subject.is_empty())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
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

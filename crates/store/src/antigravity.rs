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

    pub fn discard_sign_in(&self) -> Result<()> {
        self.clear_sign_in()?;
        remove_file(&self.path)
    }

    pub fn delete(self) -> Result<()> {
        self.discard_sign_in()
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

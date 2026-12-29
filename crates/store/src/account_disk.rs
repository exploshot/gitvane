use std::fs::{self, File};
use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, OFlags, flock};
use shared_errors::{AgentRunError, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{AccountId, AccountToolKind};
use shared_types::durable::MAX_CONCURRENT_AGENTS;

use crate::secure_fs::create_private_file;
use crate::sidecar_lock::open_private_file;

pub const FIRST_SIGN_IN: NonZeroU32 = NonZeroU32::MIN;
const OPEN_OPERATION: &str = "open_account_disk";
const DISK_SUBJECT: &str = "account disk";
const LOCK_SUBJECT: &str = "account disk lock";

struct SignInFiles {
    account: PathBuf,
    staged: PathBuf,
    lock: PathBuf,
    marker: PathBuf,
}

impl SignInFiles {
    fn new(profile: &Path, tool: AccountToolKind, number: NonZeroU32) -> Self {
        let prefix = match tool {
            AccountToolKind::ClaudeCode => "claude",
            AccountToolKind::Codex => "codex",
            AccountToolKind::Antigravity => "antigravity",
        };
        let suffix = if number == FIRST_SIGN_IN { String::new() } else { format!("-{number}") };
        let stem = format!("{prefix}-account{suffix}");
        Self {
            account: profile.join(format!("{stem}.ext4")),
            staged: profile.join(format!("{stem}.new.ext4")),
            lock: profile.join(format!("{stem}.lock")),
            marker: profile.join(format!("{prefix}-signed-in{suffix}")),
        }
    }
}

pub struct AccountDisk {
    number: NonZeroU32,
    files: SignInFiles,
    path: PathBuf,
    _lock: OwnedFd,
}

impl AccountDisk {
    pub fn lease(
        profile: &Path,
        tool: AccountToolKind,
        number: NonZeroU32,
        bytes: u64,
    ) -> Result<Self> {
        let files = SignInFiles::new(profile, tool, number);
        let lock = lock_disk(&files.lock)?;
        let path = files.account.clone();
        Self::open(number, files, path, bytes, lock)
    }

    pub fn lease_sign_in(
        profile: &Path,
        tool: AccountToolKind,
        number: NonZeroU32,
        bytes: u64,
    ) -> Result<Self> {
        let files = SignInFiles::new(profile, tool, number);
        let lock = lock_disk(&files.lock)?;
        remove_file(&files.staged)?;
        let path = files.staged.clone();
        Self::open(number, files, path, bytes, lock)
    }

    pub fn lease_signed_in(
        profile: &Path,
        tool: AccountToolKind,
        number: NonZeroU32,
        bytes: u64,
    ) -> Result<Option<Self>> {
        if !signed_in(profile, tool, number)? {
            return Ok(None);
        }
        let disk = Self::lease(profile, tool, number, bytes)?;
        Ok(signed_in(profile, tool, number)?.then_some(disk))
    }

    pub fn lease_free(
        profile: &Path,
        account: &AccountId,
        tool: AccountToolKind,
        bytes: u64,
    ) -> Result<Self> {
        let mut in_use = false;
        for number in signed_in_numbers(profile, tool)? {
            match Self::lease_signed_in(profile, tool, number, bytes) {
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::AccountDiskInUse, .. }) => {
                    in_use = true;
                }
                Err(error) => return Err(error),
                Ok(Some(disk)) => return Ok(disk),
                Ok(None) => {}
            }
        }
        let account = account.to_string();
        Err(Error::AgentRun {
            reason: if in_use {
                AgentRunError::VmSignInsInUse { account, tool }
            } else {
                AgentRunError::VmSignInRequired { account, tool }
            },
        })
    }

    fn open(
        number: NonZeroU32,
        files: SignInFiles,
        path: PathBuf,
        bytes: u64,
        lock: OwnedFd,
    ) -> Result<Self> {
        let disk =
            File::from(open_private_file(&path, OFlags::NONBLOCK, OPEN_OPERATION, DISK_SUBJECT)?);
        let length = disk.metadata().map_err(account_unavailable)?.size();
        if length == 0 {
            disk.set_len(bytes).map_err(account_unavailable)?;
        } else if length != bytes {
            return Err(account_refused(MicroVmRefusal::AccountDiskUnavailable));
        }
        Ok(Self { number, files, path, _lock: lock })
    }

    pub fn number(&self) -> NonZeroU32 {
        self.number
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record_sign_in(&self) -> Result<()> {
        if self.path != self.files.account {
            File::open(&self.path).and_then(|disk| disk.sync_all()).map_err(account_unavailable)?;
            fs::rename(&self.path, &self.files.account).map_err(account_unavailable)?;
        }
        create_private_file(&self.files.marker)?;
        fs::write(&self.files.marker, []).map_err(account_unavailable)
    }

    pub fn forget_sign_in(&self) -> Result<()> {
        remove_file(&self.files.marker)
    }

    pub fn discard_attempt(&self) -> Result<()> {
        remove_file(&self.files.staged)
    }

    pub fn delete(self) -> Result<()> {
        self.forget_sign_in()?;
        self.discard_attempt()?;
        remove_file(&self.files.account)
    }
}

pub fn signed_in(profile: &Path, tool: AccountToolKind, number: NonZeroU32) -> Result<bool> {
    match fs::symlink_metadata(SignInFiles::new(profile, tool, number).marker) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(account_unavailable(error)),
    }
}

pub fn signed_in_numbers(profile: &Path, tool: AccountToolKind) -> Result<Vec<NonZeroU32>> {
    let mut numbers = Vec::new();
    for number in sign_in_numbers() {
        if signed_in(profile, tool, number)? {
            numbers.push(number);
        }
    }
    Ok(numbers)
}

pub fn stored_numbers(profile: &Path, tool: AccountToolKind) -> Result<Vec<NonZeroU32>> {
    let mut numbers = Vec::new();
    for number in sign_in_numbers() {
        let files = SignInFiles::new(profile, tool, number);
        for file in [files.account, files.staged, files.marker] {
            if file.try_exists().map_err(account_unavailable)? {
                numbers.push(number);
                break;
            }
        }
    }
    Ok(numbers)
}

pub fn renewal_number(profile: &Path, tool: AccountToolKind) -> Result<NonZeroU32> {
    for number in stored_numbers(profile, tool)? {
        if !signed_in(profile, tool, number)? {
            return Ok(number);
        }
    }
    Ok(FIRST_SIGN_IN)
}

pub fn unused_number(profile: &Path, tool: AccountToolKind) -> Result<Option<NonZeroU32>> {
    for number in sign_in_numbers() {
        if !signed_in(profile, tool, number)? {
            return Ok(Some(number));
        }
    }
    Ok(None)
}

fn sign_in_numbers() -> impl Iterator<Item = NonZeroU32> {
    (FIRST_SIGN_IN.get()..=MAX_CONCURRENT_AGENTS).filter_map(NonZeroU32::new)
}

fn lock_disk(path: &Path) -> Result<OwnedFd> {
    let lock = open_private_file(path, OFlags::NONBLOCK, OPEN_OPERATION, LOCK_SUBJECT)?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(lock),
        Err(rustix::io::Errno::WOULDBLOCK) => {
            Err(account_refused(MicroVmRefusal::AccountDiskInUse))
        }
        Err(_) => Err(account_refused(MicroVmRefusal::AccountDiskUnavailable)),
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

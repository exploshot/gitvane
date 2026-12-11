use std::ffi::{CStr, CString};
use std::fs::File;
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, Stat, flock, fstat, mkdirat, open,
    openat, statat, unlinkat,
};
use rustix::io::Errno;
use shared_errors::{Error, Result};

use crate::error::{store_err, store_failure};

pub const OWNED_REMOTE_DATA_DIRECTORY: &str = "gitvane-data";
pub const OWNED_REMOTE_DATA_LOCK_FILE: &str = ".data-lock";
const LAUNCH_PENDING_FILE: &str = ".launch-pending";
const STAGED_GUEST_DIRECTORY: &str = "guest-image";
const STAGED_RESOURCE_PREFIX: &str = ".resource-";
const CURRENT_DIRECTORY: &[u8] = b".";
const PARENT_DIRECTORY: &[u8] = b"..";
const PRIVATE_DIRECTORY: Mode = Mode::RWXU;
const PRIVATE_FILE: Mode = Mode::from_raw_mode(0o600);
const CLAIM_ATTEMPTS: usize = 2;
const OPERATION: &str = "owned_remote_data";
const SUBJECT: &str = "owned_remote_data_directory";
const NOT_PRIVATE: &str = "owned remote data directory is not private to this user";
const REPLACED: &str = "owned remote data directory was replaced while claimed";
const LOCK_NOT_REGULAR: &str = "owned remote data lock is not a regular file";

struct Locked {
    directory: File,
    lock: File,
    created: bool,
}

pub struct OwnedRemoteData {
    base: File,
    directory: File,
    lock: File,
    created: bool,
    exclusive: bool,
}

impl OwnedRemoteData {
    pub fn claim(runtime_base: &Path) -> Result<Self> {
        Self::claim_with_race_window(runtime_base, || {})
    }

    pub fn claim_with_race_window(
        runtime_base: &Path,
        mut between_create_and_open: impl FnMut(),
    ) -> Result<Self> {
        let base = File::from(
            open(runtime_base, directory_flags(), Mode::empty())
                .map_err(store_err(OPERATION, SUBJECT))?,
        );
        let mut locked = None;
        for _ in 0..CLAIM_ATTEMPTS {
            locked = lock(&base, &mut between_create_and_open)?;
            if locked.is_some() {
                break;
            }
        }
        let Locked { directory, lock, created } = locked.ok_or(Error::OwnedRemoteDataBusy)?;
        if present(&directory, LAUNCH_PENDING_FILE)? {
            remove_daemon_entries(&directory)?;
        }
        let exclusive = daemon_entries(&directory)?.is_empty();
        if exclusive {
            drop(
                openat(
                    &directory,
                    LAUNCH_PENDING_FILE,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    PRIVATE_FILE,
                )
                .map_err(store_err(OPERATION, SUBJECT))?,
            );
            sync(&directory)?;
        }
        Ok(Self { base, directory, lock, created, exclusive })
    }

    pub fn runtime_child_lock(&self) -> Result<OwnedFd> {
        rustix::io::fcntl_dupfd_cloexec(&self.lock, 0).map_err(store_err(OPERATION, SUBJECT))
    }

    pub fn publish(&mut self) -> Result<()> {
        if self.exclusive {
            self.verify_bound()?;
            unlinkat(&self.directory, LAUNCH_PENDING_FILE, AtFlags::empty())
                .map_err(store_err(OPERATION, SUBJECT))?;
            sync(&self.directory)?;
            self.exclusive = false;
        }
        Ok(())
    }

    pub fn release(self) -> Result<()> {
        if !self.exclusive {
            return Ok(());
        }
        self.verify_bound()?;
        remove_daemon_entries(&self.directory)?;
        sync(&self.directory)?;
        if self.created && directory_entries(&self.directory)?.is_empty() {
            unlinkat(&self.directory, OWNED_REMOTE_DATA_LOCK_FILE, AtFlags::empty())
                .map_err(store_err(OPERATION, SUBJECT))?;
            match unlinkat(&self.base, OWNED_REMOTE_DATA_DIRECTORY, AtFlags::REMOVEDIR) {
                Ok(()) => sync(&self.base)?,
                Err(Errno::NOTEMPTY | Errno::EXIST) => {}
                Err(error) => return Err(store_err(OPERATION, SUBJECT)(error)),
            }
        }
        Ok(())
    }

    fn verify_bound(&self) -> Result<()> {
        if bound(&self.base, &identity(&self.directory)?)? {
            Ok(())
        } else {
            Err(store_failure(OPERATION, SUBJECT, REPLACED))
        }
    }
}

fn lock(base: &File, between_create_and_open: &mut impl FnMut()) -> Result<Option<Locked>> {
    let created = match mkdirat(base, OWNED_REMOTE_DATA_DIRECTORY, PRIVATE_DIRECTORY) {
        Ok(()) => true,
        Err(Errno::EXIST) => false,
        Err(error) => return Err(store_err(OPERATION, SUBJECT)(error)),
    };
    between_create_and_open();
    let directory =
        match openat(base, OWNED_REMOTE_DATA_DIRECTORY, directory_flags(), Mode::empty()) {
            Ok(directory) => File::from(directory),
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(store_err(OPERATION, SUBJECT)(error)),
        };
    let identity = private_identity(&directory)?;
    let Some(lock) = open_lock_file(&directory)? else {
        return Ok(None);
    };
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(Errno::WOULDBLOCK) => return Err(Error::OwnedRemoteDataBusy),
        Err(error) => return Err(store_err(OPERATION, SUBJECT)(error)),
    }
    if bound(base, &identity)? && lock_bound(&directory, &lock)? {
        Ok(Some(Locked { directory, lock, created }))
    } else {
        Ok(None)
    }
}

fn open_lock_file(directory: &File) -> Result<Option<File>> {
    let lock = match openat(
        directory,
        OWNED_REMOTE_DATA_LOCK_FILE,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        PRIVATE_FILE,
    ) {
        Ok(lock) => File::from(lock),
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(store_err(OPERATION, SUBJECT)(error)),
    };
    if FileType::from_raw_mode(identity(&lock)?.st_mode) != FileType::RegularFile {
        return Err(store_failure(OPERATION, SUBJECT, LOCK_NOT_REGULAR));
    }
    Ok(Some(lock))
}

fn lock_bound(directory: &File, lock: &File) -> Result<bool> {
    let expected = identity(lock)?;
    match statat(directory, OWNED_REMOTE_DATA_LOCK_FILE, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(current) => Ok(current.st_dev == expected.st_dev && current.st_ino == expected.st_ino),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(store_err(OPERATION, SUBJECT)(error)),
    }
}

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn identity(directory: &File) -> Result<Stat> {
    fstat(directory).map_err(store_err(OPERATION, SUBJECT))
}

fn private_identity(directory: &File) -> Result<Stat> {
    let stat = identity(directory)?;
    if stat.st_uid != rustix::process::geteuid().as_raw()
        || Mode::from_raw_mode(stat.st_mode) != PRIVATE_DIRECTORY
    {
        return Err(store_failure(OPERATION, SUBJECT, NOT_PRIVATE));
    }
    Ok(stat)
}

fn bound(base: &File, expected: &Stat) -> Result<bool> {
    match statat(base, OWNED_REMOTE_DATA_DIRECTORY, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(current) => Ok(current.st_dev == expected.st_dev && current.st_ino == expected.st_ino),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(store_err(OPERATION, SUBJECT)(error)),
    }
}

fn present(directory: &File, name: &str) -> Result<bool> {
    match statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(store_err(OPERATION, SUBJECT)(error)),
    }
}

fn entries(directory: &File) -> Result<Vec<CString>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(directory).map_err(store_err(OPERATION, SUBJECT))? {
        let entry = entry.map_err(store_err(OPERATION, SUBJECT))?;
        let name = entry.file_name();
        if name.to_bytes() != CURRENT_DIRECTORY && name.to_bytes() != PARENT_DIRECTORY {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn directory_entries(directory: &File) -> Result<Vec<CString>> {
    Ok(entries(directory)?
        .into_iter()
        .filter(|name| name.to_bytes() != OWNED_REMOTE_DATA_LOCK_FILE.as_bytes())
        .collect())
}

fn daemon_entries(directory: &File) -> Result<Vec<CString>> {
    Ok(directory_entries(directory)?.into_iter().filter(|name| !staged(name)).collect())
}

fn staged(name: &CStr) -> bool {
    let name = name.to_bytes();
    name == STAGED_GUEST_DIRECTORY.as_bytes() || name.starts_with(STAGED_RESOURCE_PREFIX.as_bytes())
}

fn remove_daemon_entries(directory: &File) -> Result<()> {
    for name in daemon_entries(directory)? {
        remove_entry(directory, &name)?;
    }
    Ok(())
}

fn remove_entry(parent: &File, name: &CStr) -> Result<()> {
    let stat =
        statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(store_err(OPERATION, SUBJECT))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return unlinkat(parent, name, AtFlags::empty()).map_err(store_err(OPERATION, SUBJECT));
    }
    let child = File::from(
        openat(parent, name, directory_flags(), Mode::empty())
            .map_err(store_err(OPERATION, SUBJECT))?,
    );
    for entry in entries(&child)? {
        remove_entry(&child, &entry)?;
    }
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(store_err(OPERATION, SUBJECT))
}

fn sync(directory: &File) -> Result<()> {
    directory.sync_all().map_err(store_err(OPERATION, SUBJECT))
}

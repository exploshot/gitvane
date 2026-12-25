use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};
use shared_errors::Result;
use tempfile::NamedTempFile;

use crate::error::{store_err, store_failure};
use crate::sidecar_lock;
use crate::user_data_dir::user_data_dir;

pub const MAX_SIGN_IN_FILE_BYTES: usize = 4 * 1024 * 1024;

const SIGN_IN_FILE_NAME: &str = "sign-ins.sealed";
const LOCK_NAMESPACE: &str = ".lock-";
const LOCK_OWNER: &str = "sign-ins";
const ASIDE_SUFFIX: &str = ".aside-";
const MAX_ASIDE_FILES: u32 = 1000;
const READ_OPERATION: &str = "read_sign_ins";
const LOCK_OPERATION: &str = "lock_sign_ins";
const REPLACE_OPERATION: &str = "replace_sign_ins";
const ASIDE_OPERATION: &str = "move_sign_ins_aside";
const SUBJECT: &str = "sign_in_file";
const FOREIGN_FILE: &str = "the sign-in file is not a regular file of the current user";
const MISSING_PARENT: &str = "the sign-in file path has no parent directory";
const NO_ASIDE_NAME: &str = "no free name to move the sign-in file to";

#[derive(Debug, Clone)]
pub struct SignInFile {
    path: PathBuf,
}

pub struct SignInFileLock<'a> {
    file: &'a SignInFile,
    _held: OwnedFd,
}

impl SignInFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn in_user_data_dir() -> Result<Self> {
        Ok(Self::new(user_data_dir()?.join(SIGN_IN_FILE_NAME)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let file = match rustix::fs::open(&self.path, flags, Mode::empty()) {
            Ok(file) => File::from(file),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(store_err(READ_OPERATION, SUBJECT)(error)),
        };
        let metadata = file.metadata().map_err(store_err(READ_OPERATION, SUBJECT))?;
        if !metadata.is_file() || metadata.uid() != rustix::process::geteuid().as_raw() {
            return Err(store_failure(READ_OPERATION, SUBJECT, FOREIGN_FILE));
        }
        let limit =
            u64::try_from(MAX_SIGN_IN_FILE_BYTES).map_err(store_err(READ_OPERATION, SUBJECT))?;
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes).map_err(store_err(READ_OPERATION, SUBJECT))?;
        Ok(Some(bytes))
    }

    pub fn lock(&self) -> Result<SignInFileLock<'_>> {
        let held =
            sidecar_lock::acquire(&self.path, LOCK_NAMESPACE, LOCK_OWNER, LOCK_OPERATION, SUBJECT)?;
        Ok(SignInFileLock { file: self, _held: held })
    }

    fn parent(&self, operation: &'static str) -> Result<&Path> {
        self.path.parent().ok_or_else(|| store_failure(operation, SUBJECT, MISSING_PARENT))
    }
}

impl SignInFileLock<'_> {
    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        self.file.read()
    }

    pub fn replace(&self, bytes: &[u8]) -> Result<()> {
        let parent = self.file.parent(REPLACE_OPERATION)?;
        let mut staged =
            NamedTempFile::new_in(parent).map_err(store_err(REPLACE_OPERATION, SUBJECT))?;
        staged.write_all(bytes).map_err(store_err(REPLACE_OPERATION, SUBJECT))?;
        staged.as_file().sync_all().map_err(store_err(REPLACE_OPERATION, SUBJECT))?;
        staged
            .persist(&self.file.path)
            .map_err(|failed| store_err(REPLACE_OPERATION, SUBJECT)(failed.error))?;
        sync_directory(parent, REPLACE_OPERATION)
    }

    pub fn move_aside(&self) -> Result<PathBuf> {
        let parent = self.file.parent(ASIDE_OPERATION)?;
        for number in 1..=MAX_ASIDE_FILES {
            let mut name = self.file.path.clone().into_os_string();
            name.push(format!("{ASIDE_SUFFIX}{number}"));
            let aside = PathBuf::from(name);
            match std::fs::hard_link(&self.file.path, &aside) {
                Ok(()) => {
                    std::fs::remove_file(&self.file.path)
                        .map_err(store_err(ASIDE_OPERATION, SUBJECT))?;
                    sync_directory(parent, ASIDE_OPERATION)?;
                    return Ok(aside);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(store_err(ASIDE_OPERATION, SUBJECT)(error)),
            }
        }
        Err(store_failure(ASIDE_OPERATION, SUBJECT, NO_ASIDE_NAME))
    }
}

fn sync_directory(path: &Path, operation: &'static str) -> Result<()> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(store_err(operation, SUBJECT))
}

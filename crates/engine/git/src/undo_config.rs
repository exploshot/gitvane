use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use git2::{Config, Repository};
use shared_errors::{Error, UndoRejection};

use super::super::{BranchConfig, branch_configs, branch_configs_from, git_error};
use super::{rejected, unsupported};

const CONFIG: &str = "config";
const CONFIG_LOCK: &str = "config.lock";
const ALL_VALUES: &str = ".*";
const NO_VALUES: &str = "a^";
const CONFIG_EFFECT: &str =
    "branch configuration is inherited from another file and cannot be restored exactly";

pub(super) struct ConfigChange {
    path: PathBuf,
    lock: ConfigLock,
    after: tempfile::NamedTempFile,
    original: Vec<u8>,
    permissions: fs::Permissions,
    published: bool,
}

struct ConfigLock {
    path: PathBuf,
    file: fs::File,
    published: bool,
}

impl ConfigLock {
    fn acquire(path: PathBuf) -> Result<Self, Error> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| io_error(&path, error))?;
        Ok(Self { path, file, published: false })
    }

    fn publish(
        &mut self,
        path: &Path,
        bytes: &[u8],
        permissions: fs::Permissions,
    ) -> Result<(), Error> {
        self.file.write_all(bytes).map_err(|error| io_error(&self.path, error))?;
        self.file.set_permissions(permissions).map_err(|error| io_error(&self.path, error))?;
        crate::atomic_write::sync_file(&self.file).map_err(|error| io_error(&self.path, error))?;
        fs::rename(&self.path, path).map_err(|error| io_error(path, error))?;
        self.published = true;
        Ok(())
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_file(&self.path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(%error, "undo branch configuration lock cleanup failed");
        }
    }
}

fn io_error(path: &Path, error: std::io::Error) -> Error {
    crate::ref_ledger::io_error(super::OPERATION, path, error)
}

impl ConfigChange {
    pub(super) fn prepare(
        repo: &Repository,
        expected: &[BranchConfig],
        target: &[BranchConfig],
    ) -> Result<Option<Self>, Error> {
        if expected.iter().chain(target).any(|branch| branch.inherited) {
            return Err(unsupported(CONFIG_EFFECT));
        }
        let current =
            branch_configs(repo, expected.iter().map(|config| config.reference.as_str()))?;
        if current != expected {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        if expected == target {
            return Ok(None);
        }
        let parent = repo.commondir();
        let path = parent.join(CONFIG);
        let lock_path = parent.join(CONFIG_LOCK);
        if fs::symlink_metadata(&path).map_err(|error| io_error(&path, error))?.is_symlink() {
            return Err(unsupported(CONFIG_EFFECT));
        }
        let after =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| io_error(parent, error))?;
        let lock = ConfigLock::acquire(lock_path)?;
        let metadata = fs::symlink_metadata(&path).map_err(|error| io_error(&path, error))?;
        if !metadata.is_file() {
            return Err(unsupported(CONFIG_EFFECT));
        }
        let permissions = metadata.permissions();
        let mut result =
            Self { path, lock, after, original: Vec::new(), permissions, published: false };
        let current =
            branch_configs(repo, expected.iter().map(|config| config.reference.as_str()))?;
        if current != expected {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        result.original = fs::read(&result.path).map_err(|error| io_error(&result.path, error))?;
        fs::write(result.after.path(), &result.original)
            .map_err(|error| io_error(result.after.path(), error))?;
        let mut config = Config::open(result.after.path()).map_err(git_error)?;
        for branch in expected {
            let keys: std::collections::BTreeSet<&str> =
                branch.values.iter().map(|(key, _)| key.as_str()).collect();
            for key in keys {
                config.remove_multivar(key, ALL_VALUES).map_err(git_error)?;
            }
        }
        for branch in target {
            for (key, value) in &branch.values {
                config.set_multivar(key, NO_VALUES, value).map_err(git_error)?;
            }
        }
        if branch_configs_from(&config, target.iter().map(|config| config.reference.as_str()))?
            != target
        {
            return Err(unsupported(CONFIG_EFFECT));
        }
        drop(config);
        Ok(Some(result))
    }

    pub(super) fn apply(&mut self) -> Result<(), Error> {
        if fs::read(&self.path).map_err(|error| io_error(&self.path, error))? != self.original {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        let bytes =
            fs::read(self.after.path()).map_err(|error| io_error(self.after.path(), error))?;
        self.lock.publish(&self.path, &bytes, self.permissions.clone())?;
        self.published = true;
        Ok(())
    }

    pub(super) fn restore(&self) -> Result<(), Error> {
        if self.published {
            let mut lock = ConfigLock::acquire(self.lock.path.clone())?;
            let expected =
                fs::read(self.after.path()).map_err(|error| io_error(self.after.path(), error))?;
            if fs::read(&self.path).map_err(|error| io_error(&self.path, error))? != expected {
                return Err(rejected(UndoRejection::EntryChanged));
            }
            lock.publish(&self.path, &self.original, self.permissions.clone())?;
        }
        Ok(())
    }
}

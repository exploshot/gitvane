use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use git2::{ObjectType, Repository, Tree};
use shared_errors::Error;
use tempfile::{Builder, TempDir};

use crate::repository::{git_err, open_repository};

pub const PREVIEW_SNAPSHOT_ROOT: &str = "gitvane-preview-snapshots-v1";
const SNAPSHOT_PREFIX: &str = "revision-";
const MAX_SNAPSHOT_NAME_BYTES: usize = 64;
const MATERIALIZE_OPERATION: &str = "materialize_preview_revision";
const INVALID_REVISION: &str = "preview revision cannot be materialized";
const UNSUPPORTED_CONTENT: &str = "preview revision contains unsupported content";
const SNAPSHOT_LIMIT: &str = "preview revision exceeds materialization limits";
const MAX_FILE_COUNT: usize = 20_000;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TREE_DEPTH: usize = 64;
const TREE_MODE: i32 = 0o040000;
const FILE_MODE: i32 = 0o100644;
const EXECUTABLE_MODE: i32 = 0o100755;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;
const PRIVATE_EXECUTABLE_MODE: u32 = 0o700;
const LFS_POINTER_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1\n";
const VUE_SOURCE_EXTENSION: &str = "vue";

#[must_use]
pub struct PreviewSnapshot {
    directory: TempDir,
    vue_sources: Vec<String>,
}

impl PreviewSnapshot {
    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    pub fn vue_sources(&self) -> &[String] {
        &self.vue_sources
    }

    pub fn remove(self) -> Result<(), Error> {
        let path = self.directory.path().to_path_buf();
        self.directory.close().map_err(|_| Error::Repo {
            operation: MATERIALIZE_OPERATION,
            path: Some(path),
            detail: INVALID_REVISION.to_owned(),
        })
    }

    pub fn preserve(self) {
        let _ = self.directory.keep();
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn io_error() -> Error {
    invalid(INVALID_REVISION)
}

fn snapshot_root() -> Result<PathBuf, Error> {
    Ok(std::env::temp_dir().canonicalize().map_err(|_| io_error())?.join(PREVIEW_SNAPSHOT_ROOT))
}

pub fn materialize_preview_revision(
    repo_path: &str,
    revision: &str,
) -> Result<PreviewSnapshot, Error> {
    materialize_preview_revision_with_record(repo_path, revision, |_| Ok(()))
}

pub fn materialize_preview_revision_with_record(
    repo_path: &str,
    revision: &str,
    record: impl FnOnce(&Path) -> Result<(), Error>,
) -> Result<PreviewSnapshot, Error> {
    let repository = open_repository(repo_path)?;
    let oid = crate::validation::parse_repository_oid(&repository, revision)
        .map_err(|_| invalid(INVALID_REVISION))?;
    let commit =
        repository.find_commit(oid).map_err(|error| git_err(MATERIALIZE_OPERATION, error))?;
    let tree = commit.tree().map_err(|error| git_err(MATERIALIZE_OPERATION, error))?;
    let root = snapshot_root()?;
    match fs::create_dir(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(io_error()),
    }
    match fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(io_error());
        }
        Ok(metadata) if metadata.uid() != rustix::process::geteuid().as_raw() => {
            return Err(io_error());
        }
        Ok(_) => {}
        Err(_) => return Err(io_error()),
    }
    fs::set_permissions(&root, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
        .map_err(|_| io_error())?;
    let directory =
        Builder::new().prefix(SNAPSHOT_PREFIX).tempdir_in(&root).map_err(|_| io_error())?;
    if let Err(error) = record(directory.path()) {
        return Err(cleanup_failed_materialization(directory, error));
    }
    let mut budget = MaterializationBudget { files: 0, bytes: 0 };
    let mut vue_sources = Vec::new();
    if let Err(error) = write_tree(
        &repository,
        &tree,
        directory.path(),
        directory.path(),
        0,
        &mut budget,
        &mut vue_sources,
    ) {
        return Err(cleanup_failed_materialization(directory, error));
    }
    if budget.files == 0 {
        return Err(cleanup_failed_materialization(directory, invalid(UNSUPPORTED_CONTENT)));
    }
    Ok(PreviewSnapshot { directory, vue_sources })
}

fn cleanup_failed_materialization(directory: TempDir, error: Error) -> Error {
    let path = directory.path().to_path_buf();
    match directory.close() {
        Ok(()) => error,
        Err(_) => Error::LocalCheckCleanupFailed {
            check: Box::new(error),
            cleanup: Box::new(Error::Repo {
                operation: MATERIALIZE_OPERATION,
                path: Some(path),
                detail: INVALID_REVISION.to_owned(),
            }),
        },
    }
}

struct MaterializationBudget {
    files: usize,
    bytes: u64,
}

fn write_tree(
    repository: &Repository,
    tree: &Tree<'_>,
    root: &Path,
    destination: &Path,
    depth: usize,
    budget: &mut MaterializationBudget,
    vue_sources: &mut Vec<String>,
) -> Result<(), Error> {
    if depth > MAX_TREE_DEPTH {
        return Err(invalid(SNAPSHOT_LIMIT));
    }
    for entry in tree {
        let name = entry.name_bytes();
        if name.is_empty()
            || name == b"."
            || name == b".."
            || name.eq_ignore_ascii_case(b".git")
            || name.contains(&b'/')
            || name.contains(&0)
        {
            return Err(invalid(UNSUPPORTED_CONTENT));
        }
        let target = destination.join(std::ffi::OsStr::from_bytes(name));
        match (entry.kind(), entry.filemode()) {
            (Some(ObjectType::Tree), TREE_MODE) => {
                fs::create_dir(&target).map_err(|_| io_error())?;
                let child = repository
                    .find_tree(entry.id())
                    .map_err(|error| git_err(MATERIALIZE_OPERATION, error))?;
                write_tree(repository, &child, root, &target, depth + 1, budget, vue_sources)?;
            }
            (Some(ObjectType::Blob), FILE_MODE | EXECUTABLE_MODE) => {
                let blob = repository
                    .find_blob(entry.id())
                    .map_err(|error| git_err(MATERIALIZE_OPERATION, error))?;
                if blob.content().starts_with(LFS_POINTER_PREFIX) {
                    return Err(invalid(UNSUPPORTED_CONTENT));
                }
                budget.files =
                    budget.files.checked_add(1).ok_or_else(|| invalid(SNAPSHOT_LIMIT))?;
                budget.bytes = budget
                    .bytes
                    .checked_add(u64::try_from(blob.size()).map_err(|_| invalid(SNAPSHOT_LIMIT))?)
                    .ok_or_else(|| invalid(SNAPSHOT_LIMIT))?;
                if budget.files > MAX_FILE_COUNT || budget.bytes > MAX_TOTAL_BYTES {
                    return Err(invalid(SNAPSHOT_LIMIT));
                }
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .map_err(|_| io_error())?;
                file.write_all(blob.content()).map_err(|_| io_error())?;
                let mode = if entry.filemode() == EXECUTABLE_MODE {
                    PRIVATE_EXECUTABLE_MODE
                } else {
                    PRIVATE_FILE_MODE
                };
                file.set_permissions(fs::Permissions::from_mode(mode)).map_err(|_| io_error())?;
                if target.extension().and_then(|extension| extension.to_str())
                    == Some(VUE_SOURCE_EXTENSION)
                {
                    let relative = target.strip_prefix(root).map_err(|_| io_error())?;
                    if let Some(source) = relative.to_str() {
                        vue_sources.push(source.to_owned());
                    }
                }
            }
            _ => return Err(invalid(UNSUPPORTED_CONTENT)),
        }
    }
    Ok(())
}

pub fn recover_preview_snapshot(path: &Path) -> Result<(), Error> {
    let root = snapshot_root()?;
    if path.parent() != Some(root.as_path())
        || !path.file_name().is_some_and(|name| {
            let bytes = name.as_bytes();
            bytes.starts_with(SNAPSHOT_PREFIX.as_bytes())
                && bytes.len() > SNAPSHOT_PREFIX.len()
                && bytes.len() <= MAX_SNAPSHOT_NAME_BYTES
                && bytes[SNAPSHOT_PREFIX.len()..].iter().all(u8::is_ascii_alphanumeric)
        })
    {
        return Err(io_error());
    }
    let root_metadata = match fs::symlink_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(io_error()),
    };
    if !root_metadata.is_dir()
        || root_metadata.file_type().is_symlink()
        || root_metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(io_error());
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(io_error()),
    };
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return Err(io_error());
    }
    fs::remove_dir_all(path).map_err(|_| io_error())
}

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use git2::{Oid, Repository, WorktreeAddOptions, WorktreePruneOptions};
use shared_errors::Error;
use tempfile::{Builder, TempDir};

use crate::repository::{git_err, open_repository};

pub const LOCAL_CHECK_WORKTREE_ROOT_PREFIX: &str = "gitvane-local-checks-v1";
const WORKTREE_PREFIX: &str = "check-";
const TEMP_REF_PREFIX: &str = "refs/heads/gitvane/local-checks/";
const REFLOG_MESSAGE: &str = "GitVane local check worktree";
const RANDOM_BYTES: usize = 16;
const CREATE_OPERATION: &str = "create_local_check_worktree";
const REMOVE_OPERATION: &str = "remove_local_check_worktree";
const NON_BARE_REQUIRED: &str = "local checks require a non-bare repository";
const PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const MANAGED_ROOT_MODE: u32 = 0o700;
const UNSAFE_MANAGED_ROOT: &str = "local check managed root is unsafe";

#[must_use]
pub struct LocalCheckWorktree {
    repository_path: PathBuf,
    common_repository_path: PathBuf,
    path: PathBuf,
    name: String,
    directory: TempDir,
}

impl LocalCheckWorktree {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn common_repository_path(&self) -> &Path {
        &self.common_repository_path
    }

    pub fn remove(self) -> Result<(), Error> {
        let repository = open_repository(path_text(&self.repository_path, REMOVE_OPERATION)?)?;
        let worktree = repository
            .find_worktree(&self.name)
            .map_err(|error| git_err(REMOVE_OPERATION, error))?;
        let mut options = WorktreePruneOptions::new();
        options.valid(true).working_tree(false);
        worktree.prune(Some(&mut options)).map_err(|error| git_err(REMOVE_OPERATION, error))?;
        self.directory.close().map_err(|error| Error::Repo {
            operation: REMOVE_OPERATION,
            path: Some(self.path),
            detail: error.to_string(),
        })
    }
}

pub fn create_local_check_worktree(
    repo_path: &str,
    head_oid: &str,
) -> Result<LocalCheckWorktree, Error> {
    let source_repository = open_repository(repo_path)?;
    if source_repository.is_bare() {
        return Err(Error::Validation { reason: NON_BARE_REQUIRED.to_owned() });
    }
    let common_repository_path = crate::repository::repository_identity(repo_path)?;
    let repository = Repository::open(&common_repository_path)
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
    let repository_path = common_repository_path.clone();
    let oid = Oid::from_str(head_oid).map_err(|error| git_err(CREATE_OPERATION, error))?;
    repository.find_commit(oid).map_err(|error| git_err(CREATE_OPERATION, error))?;
    let mut random = [0_u8; RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!("{WORKTREE_PREFIX}{suffix}");
    let reference_name = format!("{TEMP_REF_PREFIX}{suffix}");
    let root = std::env::temp_dir().join(LOCAL_CHECK_WORKTREE_ROOT_PREFIX);
    std::fs::create_dir_all(&root).map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(root.clone()),
        detail: error.to_string(),
    })?;
    let root_metadata = std::fs::symlink_metadata(&root).map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(root.clone()),
        detail: error.to_string(),
    })?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(Error::Validation { reason: UNSAFE_MANAGED_ROOT.to_owned() });
    }
    let mut permissions = root_metadata.permissions();
    permissions.set_mode(MANAGED_ROOT_MODE);
    std::fs::set_permissions(&root, permissions).map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(root.clone()),
        detail: error.to_string(),
    })?;
    let temporary_root = std::env::temp_dir().canonicalize().map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(std::env::temp_dir()),
        detail: error.to_string(),
    })?;
    let managed_root = root.canonicalize().map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(root.clone()),
        detail: error.to_string(),
    })?;
    if !managed_root.starts_with(&temporary_root) {
        return Err(Error::Validation { reason: UNSAFE_MANAGED_ROOT.to_owned() });
    }
    let directory = Builder::new().prefix(WORKTREE_PREFIX).tempdir_in(&root).map_err(|error| {
        Error::Repo { operation: CREATE_OPERATION, path: Some(root), detail: error.to_string() }
    })?;
    let path = directory.path().to_path_buf();
    std::fs::remove_dir(&path).map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    let reference = repository
        .reference(&reference_name, oid, true, REFLOG_MESSAGE)
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&reference));
    let worktree = repository
        .worktree(&name, &path, Some(&options))
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
    let isolated = Repository::open_from_worktree(&worktree)
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
    isolated.set_head_detached(oid).map_err(|error| git_err(CREATE_OPERATION, error))?;
    repository
        .find_reference(&reference_name)
        .and_then(|mut reference| reference.delete())
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
    Ok(LocalCheckWorktree { repository_path, common_repository_path, path, name, directory })
}

fn path_text<'a>(path: &'a Path, operation: &'static str) -> Result<&'a str, Error> {
    path.to_str().ok_or_else(|| Error::Repo {
        operation,
        path: Some(path.to_path_buf()),
        detail: PATH_NOT_UTF8.to_owned(),
    })
}

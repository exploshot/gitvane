use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, WorktreeAddOptions, WorktreePruneOptions};
use shared_errors::Error;
use tempfile::{Builder, TempDir};

use crate::checkout_reservations::lock_common;
use crate::repository::{git_err, open_repository, open_repository_directory};

pub const LOCAL_CHECK_WORKTREE_ROOT_PREFIX: &str = "gitvane-local-checks-v1";
const WORKTREE_PREFIX: &str = "check-";
const TEMP_REF_PREFIX: &str = "refs/heads/gitvane/local-checks/";
const REFLOG_MESSAGE: &str = "GitVane local check worktree";
const RANDOM_BYTES: usize = 16;
const HEX_DIGITS_PER_BYTE: usize = 2;
const CREATE_OPERATION: &str = "create_local_check_worktree";
const REMOVE_OPERATION: &str = "remove_local_check_worktree";
const NON_BARE_REQUIRED: &str = "local checks require a non-bare repository";
const MANAGED_ROOT_MODE: u32 = 0o700;
const UNSAFE_MANAGED_ROOT: &str = "local check managed root is unsafe";
const RECOVER_OPERATION: &str = "recover_local_check_worktree";

#[must_use]
pub struct LocalCheckWorktree {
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

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn remove(self) -> Result<(), Error> {
        let repository = open_repository_directory(&self.common_repository_path, REMOVE_OPERATION)?;
        let reservation = lock_common(&self.common_repository_path)?;
        let worktree = repository
            .find_worktree(&self.name)
            .map_err(|error| git_err(REMOVE_OPERATION, error))?;
        let mut options = WorktreePruneOptions::new();
        options.valid(true).working_tree(false);
        worktree.prune(Some(&mut options)).map_err(|error| git_err(REMOVE_OPERATION, error))?;
        drop(reservation);
        self.directory.close().map_err(|error| Error::Repo {
            operation: REMOVE_OPERATION,
            path: Some(self.path),
            detail: error.to_string(),
        })
    }
}

pub fn recover_local_check_worktree(
    common_repository_path: &Path,
    name: &str,
    path: &Path,
) -> Result<(), Error> {
    let root = std::env::temp_dir().join(LOCAL_CHECK_WORKTREE_ROOT_PREFIX);
    let managed_path = path
        .file_name()
        .and_then(|part| part.to_str())
        .and_then(|part| part.strip_prefix(WORKTREE_PREFIX))
        .is_some_and(|suffix| !suffix.is_empty());
    if !name.starts_with(WORKTREE_PREFIX)
        || name.len() != WORKTREE_PREFIX.len() + RANDOM_BYTES * HEX_DIGITS_PER_BYTE
        || !name[WORKTREE_PREFIX.len()..].bytes().all(|byte| byte.is_ascii_hexdigit())
        || !managed_path
        || path.parent() != Some(root.as_path())
    {
        return Err(Error::Validation { reason: UNSAFE_MANAGED_ROOT.to_owned() });
    }
    match std::fs::symlink_metadata(&root) {
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err(Error::Validation { reason: UNSAFE_MANAGED_ROOT.to_owned() });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Repo {
                operation: RECOVER_OPERATION,
                path: Some(root),
                detail: error.to_string(),
            });
        }
    }
    let repository = open_repository_directory(common_repository_path, RECOVER_OPERATION)?;
    let _reservation = lock_common(common_repository_path)?;
    match repository.find_worktree(name) {
        Ok(worktree) => {
            if worktree.path() != path {
                return Err(Error::Validation { reason: UNSAFE_MANAGED_ROOT.to_owned() });
            }
            let mut options = WorktreePruneOptions::new();
            options.valid(true).working_tree(false);
            worktree
                .prune(Some(&mut options))
                .map_err(|error| git_err(RECOVER_OPERATION, error))?;
        }
        Err(error)
            if error.code() == ErrorCode::NotFound
                && std::fs::symlink_metadata(path)
                    .is_err_and(|cause| cause.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(());
        }
        Err(error) => return Err(git_err(RECOVER_OPERATION, error)),
    }
    if path.exists() {
        std::fs::remove_dir_all(path).map_err(|error| Error::Repo {
            operation: RECOVER_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })?;
    }
    Ok(())
}

pub fn preview_source_context(repo_path: &str) -> Result<(PathBuf, Option<String>), Error> {
    let repository = open_repository(repo_path)?;
    let root = repository
        .workdir()
        .ok_or_else(|| Error::Validation { reason: NON_BARE_REQUIRED.to_owned() })?;
    let canonical = root.canonicalize().map_err(|error| Error::Repo {
        operation: CREATE_OPERATION,
        path: Some(root.to_path_buf()),
        detail: error.to_string(),
    })?;
    let head = repository.head().map_err(|error| git_err(CREATE_OPERATION, error))?;
    let branch = if head.is_branch() {
        Some(head.shorthand().map_err(|error| git_err(CREATE_OPERATION, error))?.to_owned())
    } else {
        None
    };
    Ok((canonical, branch))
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
    let repository = open_repository_directory(&common_repository_path, CREATE_OPERATION)?;
    let oid = crate::validation::parse_repository_oid(&repository, head_oid)
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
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
    let _reservation = lock_common(&common_repository_path)?;
    let reference = repository
        .reference(&reference_name, oid, false, REFLOG_MESSAGE)
        .map_err(|error| git_err(CREATE_OPERATION, error))?;
    let result = (|| {
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(&reference));
        let worktree = repository
            .worktree(&name, &path, Some(&options))
            .map_err(|error| git_err(CREATE_OPERATION, error))?;
        let isolated =
            crate::repository::open_repository_from_worktree(&worktree, CREATE_OPERATION)?;
        isolated.set_head_detached(oid).map_err(|error| git_err(CREATE_OPERATION, error))?;
        crate::ref_transaction::delete_reference(
            &repository,
            &reference,
            crate::GitEnvironmentPolicy::ScrubInherited,
        )
    })();
    if let Err(original) = result {
        let registration = match repository.find_worktree(&name) {
            Ok(worktree) => {
                let mut options = WorktreePruneOptions::new();
                options.valid(true).working_tree(false);
                worktree.prune(Some(&mut options)).map_err(|error| git_err(REMOVE_OPERATION, error))
            }
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            Err(error) => Err(git_err(REMOVE_OPERATION, error)),
        };
        let original = crate::worktrees::with_rollback(original, registration);
        let cleanup = match repository.find_reference(&reference_name) {
            Ok(reference) => crate::ref_transaction::delete_reference(
                &repository,
                &reference,
                crate::GitEnvironmentPolicy::ScrubInherited,
            ),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            Err(error) => Err(git_err(REMOVE_OPERATION, error)),
        };
        let cleanup = cleanup.map_err(|error| Error::Repo {
            operation: REMOVE_OPERATION,
            path: Some(repository.path().join(&reference_name)),
            detail: error.to_string(),
        });
        let original = crate::worktrees::with_rollback(original, cleanup);
        let cleanup = directory.close().map_err(|error| Error::Repo {
            operation: REMOVE_OPERATION,
            path: Some(path),
            detail: error.to_string(),
        });
        return Err(crate::worktrees::with_rollback(original, cleanup));
    }
    Ok(LocalCheckWorktree { common_repository_path, path, name, directory })
}

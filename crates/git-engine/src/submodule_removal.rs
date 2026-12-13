use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git2::{Oid, ReferenceType, Repository, StatusOptions};
use shared_errors::Error;

use crate::{
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    repository::git_err,
    staged_admin_removal::{
        MODULES_DIRECTORY, NESTED_REPOSITORY_BLOCKER, admin_modules_present,
        refuse_staged_admin_modules, restore_staged_admin,
    },
    worktrees::{GITLINK_FILE, nested_repository_at, removal_file_type},
};

const REMOVE_OPERATION: &str = "remove";
const STASH_REFERENCE: &str = "refs/stash";
const TAG_REFERENCE_PREFIX: &str = "refs/tags/";

pub(crate) fn refuse_staged_modules_unless_verified(
    admin: &Path,
    staged_admin: &Path,
    verified: bool,
) -> Result<(), Error> {
    if !verified || !admin_modules_present(staged_admin)? {
        return refuse_staged_admin_modules(admin, staged_admin);
    }
    match staged_modules_loss_free(staged_admin) {
        Ok(true) => Ok(()),
        Ok(false) => refuse_staged_admin_modules(admin, staged_admin),
        Err(error) => restore_staged_admin(admin, staged_admin, error),
    }
}

fn io_error(error: impl std::fmt::Display) -> Error {
    Error::Worktree { operation: REMOVE_OPERATION, detail: error.to_string() }
}

pub(crate) fn module_gitdirs(admin: &Path) -> Result<Option<BTreeSet<PathBuf>>, Error> {
    let modules = admin.join(MODULES_DIRECTORY);
    let mut gitdirs = BTreeSet::new();
    match std::fs::symlink_metadata(&modules) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(gitdirs));
        }
        Err(error) => return Err(io_error(error)),
    }
    let mut directories = vec![modules.canonicalize().map_err(io_error)?];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let file_type = entry.file_type().map_err(io_error)?;
            if !file_type.is_dir() {
                return Ok(None);
            }
            let path = entry.path();
            if nested_repository_at(&path)? {
                gitdirs.insert(path);
            } else {
                directories.push(path);
            }
        }
    }
    Ok(Some(gitdirs))
}

fn staged_modules_loss_free(staged_admin: &Path) -> Result<bool, Error> {
    let Some(gitdirs) = module_gitdirs(staged_admin)? else {
        return Ok(false);
    };
    for gitdir in gitdirs {
        let repo = Repository::open(&gitdir).map_err(|error| git_err(REMOVE_OPERATION, error))?;
        if !references_loss_free(&repo)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn references_loss_free(repo: &Repository) -> Result<bool, Error> {
    let mut remote_tips = Vec::new();
    let mut local_tips = Vec::new();
    for reference in repo.references().map_err(|error| git_err(REMOVE_OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(REMOVE_OPERATION, error))?;
        let Some(name) = reference.name() else {
            return Ok(false);
        };
        if name == STASH_REFERENCE {
            return Ok(false);
        }
        if reference.kind() == Some(ReferenceType::Symbolic) {
            continue;
        }
        let is_remote = name.starts_with(REMOTE_BRANCH_REF_PREFIX);
        let is_local =
            name.starts_with(LOCAL_BRANCH_REF_PREFIX) || name.starts_with(TAG_REFERENCE_PREFIX);
        if !is_remote && !is_local {
            continue;
        }
        let tip =
            reference.peel_to_commit().map_err(|error| git_err(REMOVE_OPERATION, error))?.id();
        if is_remote {
            remote_tips.push(tip);
        } else {
            local_tips.push(tip);
        }
    }
    for local in local_tips {
        let mut pushed = false;
        for remote in &remote_tips {
            pushed = *remote == local
                || repo
                    .graph_descendant_of(*remote, local)
                    .map_err(|error| git_err(REMOVE_OPERATION, error))?;
            if pushed {
                break;
            }
        }
        if !pushed {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) enum SubmoduleCheckout {
    Uninitialised,
    Absorbed(PathBuf),
    Blocked,
}

pub(crate) fn classify_submodule(
    checkout: &Path,
    relative: &Path,
    recorded: Oid,
) -> Result<SubmoduleCheckout, Error> {
    let mut path = checkout.to_path_buf();
    for component in relative.components() {
        path.push(component);
        match removal_file_type(&path)? {
            None => return Ok(SubmoduleCheckout::Uninitialised),
            Some(file_type) if file_type.is_dir() => {}
            Some(_) => return Ok(SubmoduleCheckout::Blocked),
        }
    }
    if std::fs::read_dir(&path).map_err(io_error)?.next().transpose().map_err(io_error)?.is_none() {
        return Ok(SubmoduleCheckout::Uninitialised);
    }
    if !removal_file_type(&path.join(GITLINK_FILE))?.is_some_and(|kind| kind.is_file()) {
        return Ok(SubmoduleCheckout::Blocked);
    }
    let repo = Repository::open(&path).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let canonical_checkout = path.canonicalize().map_err(io_error)?;
    let workdir_matches = match repo.workdir() {
        Some(workdir) => workdir.canonicalize().map_err(io_error)? == canonical_checkout,
        None => false,
    };
    let head = repo
        .head()
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .id();
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let clean = repo
        .statuses(Some(&mut options))
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .is_empty();
    let qualifies = workdir_matches
        && head == recorded
        && clean
        && !admin_modules_present(repo.path())?
        && references_loss_free(&repo)?;
    if !qualifies {
        return Ok(SubmoduleCheckout::Blocked);
    }
    Ok(SubmoduleCheckout::Absorbed(repo.path().canonicalize().map_err(io_error)?))
}

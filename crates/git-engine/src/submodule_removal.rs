use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use git2::{Oid, Repository, StatusOptions};
use shared_errors::Error;

use crate::{
    repository::git_err,
    staged_admin_removal::{
        MODULES_DIRECTORY, admin_modules_present, refuse_staged_admin_modules, restore_staged_admin,
    },
    worktrees::{
        GITLINK_FILE, REMOVE_OPERATION, nested_repository_at, removal_file_type, remove_error,
        unignored_nested_repository,
    },
};

const ALL_REFERENCES_GLOB: &str = "refs/*";
const REMOTE_REFERENCES_GLOB: &str = "refs/remotes/*";

pub(crate) fn refuse_staged_modules_unless_verified(
    admin: &Path,
    staged_admin: &Path,
    verified: bool,
) -> Result<(), Error> {
    let modules_present = match admin_modules_present(staged_admin) {
        Ok(present) => present,
        Err(error) => return restore_staged_admin(admin, staged_admin, error),
    };
    if !verified || !modules_present {
        return refuse_staged_admin_modules(admin, staged_admin);
    }
    let gitdirs = match module_gitdirs(staged_admin) {
        Ok(Some(gitdirs)) => gitdirs,
        Ok(None) => return refuse_staged_admin_modules(admin, staged_admin),
        Err(error) => return restore_staged_admin(admin, staged_admin, error),
    };
    for gitdir in gitdirs {
        match Repository::open_bare(&gitdir)
            .map_err(|error| git_err(REMOVE_OPERATION, error))
            .and_then(|repo| unpushed_commits(&repo))
        {
            Ok(false) => {}
            Ok(true) => return refuse_staged_admin_modules(admin, staged_admin),
            Err(error) => return restore_staged_admin(admin, staged_admin, error),
        }
    }
    Ok(())
}

fn unpushed_commits(repo: &Repository) -> Result<bool, Error> {
    let walk_error = |error| git_err(REMOVE_OPERATION, error);
    let mut walk = repo.revwalk().map_err(walk_error)?;
    walk.push_glob(ALL_REFERENCES_GLOB).map_err(walk_error)?;
    walk.push_head().map_err(walk_error)?;
    walk.hide_glob(REMOTE_REFERENCES_GLOB).map_err(walk_error)?;
    Ok(walk.next().transpose().map_err(walk_error)?.is_some())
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
        Err(error) => return Err(remove_error(error)),
    }
    let mut directories = vec![modules.canonicalize().map_err(remove_error)?];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).map_err(remove_error)? {
            let entry = entry.map_err(remove_error)?;
            let file_type = entry.file_type().map_err(remove_error)?;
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
    if std::fs::read_dir(&path)
        .map_err(remove_error)?
        .next()
        .transpose()
        .map_err(remove_error)?
        .is_none()
    {
        return Ok(SubmoduleCheckout::Uninitialised);
    }
    if !removal_file_type(&path.join(GITLINK_FILE))?.is_some_and(|kind| kind.is_file()) {
        return Ok(SubmoduleCheckout::Blocked);
    }
    Ok(match absorbed_gitdir(&path, recorded) {
        Ok(Some(gitdir)) => SubmoduleCheckout::Absorbed(gitdir),
        Ok(None) | Err(_) => SubmoduleCheckout::Blocked,
    })
}

fn absorbed_gitdir(path: &Path, recorded: Oid) -> Result<Option<PathBuf>, Error> {
    let repo = Repository::open(path).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let canonical_checkout = path.canonicalize().map_err(remove_error)?;
    let workdir_matches = match repo.workdir() {
        Some(workdir) => workdir.canonicalize().map_err(remove_error)? == canonical_checkout,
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
        && !unignored_nested_repository(&repo, path, &HashSet::new())?
        && !unpushed_commits(&repo)?;
    if !qualifies {
        return Ok(None);
    }
    Ok(Some(repo.path().canonicalize().map_err(remove_error)?))
}

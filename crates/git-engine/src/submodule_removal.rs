use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Oid, Repository, StatusOptions, Statuses};
use shared_errors::{Error, NestedReason};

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
const LINKED_WORKTREES_DIRECTORY: &str = "worktrees";
const LINKED_HEAD_FILE: &str = "HEAD";
const SYMBOLIC_HEAD_PREFIX: &str = "ref:";
const STASH_REFERENCE: &str = "refs/stash";
const WORKTREE_CONFIG_KEY: &str = "core.worktree";

pub(crate) struct NestedBlock {
    pub(crate) path: PathBuf,
    pub(crate) reason: NestedReason,
}

impl fmt::Display for NestedBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.path.display(), self.reason)
    }
}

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
            .and_then(|repo| history_block(&repo))
        {
            Ok(None) => {}
            Ok(Some(_)) => return refuse_staged_admin_modules(admin, staged_admin),
            Err(error) => return restore_staged_admin(admin, staged_admin, error),
        }
    }
    Ok(())
}

pub(crate) fn unaccounted_modules(
    admin: &Path,
    checkout: &Path,
    absorbed: &BTreeSet<PathBuf>,
) -> Result<Option<NestedReason>, Error> {
    let Some(found) = module_gitdirs(admin)? else {
        return Ok(Some(NestedReason::UnaccountedModules));
    };
    if !absorbed.is_subset(&found) {
        return Ok(Some(NestedReason::UnaccountedModules));
    }
    for gitdir in found.difference(absorbed) {
        if let Err(reason) = unaccounted_gitdir_clean(gitdir, checkout) {
            return Ok(Some(reason));
        }
    }
    Ok(None)
}

fn unaccounted_gitdir_clean(gitdir: &Path, contained_in: &Path) -> Result<(), NestedReason> {
    let mut repo =
        Repository::open_bare(gitdir).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let modified = match recorded_checkout(&repo, gitdir, contained_in)? {
        Some(checkout) => {
            repo.set_workdir(&checkout, false).map_err(|error| git_err(REMOVE_OPERATION, error))?;
            if unignored_nested_repository(&repo, &checkout, &HashSet::new())?.is_some() {
                return Err(NestedReason::NestedRepository);
            }
            !checkout_statuses(&repo)?.is_empty()
        }
        None => index_differs_from_head(&repo)?,
    };
    if modified {
        return Err(NestedReason::Modified);
    }
    match history_block(&repo)? {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

fn recorded_checkout(
    repo: &Repository,
    gitdir: &Path,
    contained_in: &Path,
) -> Result<Option<PathBuf>, NestedReason> {
    let config = repo.config().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let recorded = match config.get_path(WORKTREE_CONFIG_KEY) {
        Ok(path) => gitdir.join(path),
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(REMOVE_OPERATION, error).into()),
    };
    match removal_file_type(&recorded)? {
        None => return Ok(None),
        Some(kind) if kind.is_symlink() => return Err(NestedReason::WorkdirMismatch),
        Some(kind) if !kind.is_dir() => return Ok(None),
        Some(_) => {}
    }
    let recorded = recorded.canonicalize().map_err(remove_error)?;
    let root = contained_in.canonicalize().map_err(remove_error)?;
    if recorded == root || !recorded.starts_with(&root) {
        return Err(NestedReason::WorkdirMismatch);
    }
    let populated = std::fs::read_dir(&recorded)
        .map_err(remove_error)?
        .next()
        .transpose()
        .map_err(remove_error)?
        .is_some();
    Ok(populated.then_some(recorded))
}

fn index_differs_from_head(repo: &Repository) -> Result<bool, Error> {
    let git_error = |error| git_err(REMOVE_OPERATION, error);
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(git_error)?),
        Err(error) if error.code() == ErrorCode::UnbornBranch => None,
        Err(error) => return Err(git_error(error)),
    };
    let index = repo.index().map_err(git_error)?;
    let diff = repo.diff_tree_to_index(head.as_ref(), Some(&index), None).map_err(git_error)?;
    Ok(diff.deltas().next().is_some())
}

fn checkout_statuses(repo: &Repository) -> Result<Statuses<'_>, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true).update_index(false);
    repo.statuses(Some(&mut options)).map_err(|error| git_err(REMOVE_OPERATION, error))
}

fn history_block(repo: &Repository) -> Result<Option<NestedReason>, Error> {
    if admin_modules_present(repo.path())? {
        return Ok(Some(NestedReason::AdminModules));
    }
    match repo.find_reference(STASH_REFERENCE) {
        Ok(_) => return Ok(Some(NestedReason::Stash)),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(git_err(REMOVE_OPERATION, error)),
    }
    if unpushed_commits(repo)? {
        return Ok(Some(NestedReason::UnpushedCommits));
    }
    Ok(None)
}

fn unpushed_commits(repo: &Repository) -> Result<bool, Error> {
    let walk_error = |error| git_err(REMOVE_OPERATION, error);
    let mut walk = repo.revwalk().map_err(walk_error)?;
    for reference in repo.references_glob(ALL_REFERENCES_GLOB).map_err(walk_error)? {
        let reference = reference.map_err(walk_error)?;
        if reference.is_remote() {
            continue;
        }
        match reference.peel(ObjectType::Commit) {
            Ok(commit) => walk.push(commit.id()).map_err(walk_error)?,
            Err(error) if error.code() == ErrorCode::Peel => return Ok(true),
            Err(error) => return Err(walk_error(error)),
        }
    }
    match repo.head() {
        Ok(_) => walk.push_head().map_err(walk_error)?,
        Err(error) if error.code() == ErrorCode::UnbornBranch => {}
        Err(error) => return Err(walk_error(error)),
    }
    for detached in linked_worktree_heads(repo)? {
        walk.push(detached).map_err(walk_error)?;
    }
    walk.hide_glob(REMOTE_REFERENCES_GLOB).map_err(walk_error)?;
    Ok(walk.next().transpose().map_err(walk_error)?.is_some())
}

fn linked_worktree_heads(repo: &Repository) -> Result<Vec<Oid>, Error> {
    let directory = repo.commondir().join(LINKED_WORKTREES_DIRECTORY);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(remove_error(error)),
    };
    let mut heads = Vec::new();
    for entry in entries {
        let head = entry.map_err(remove_error)?.path().join(LINKED_HEAD_FILE);
        let content = std::fs::read_to_string(head).map_err(remove_error)?;
        let content = content.trim();
        if !content.starts_with(SYMBOLIC_HEAD_PREFIX) {
            heads.push(
                crate::validation::parse_repository_oid(repo, content)
                    .map_err(|error| git_err(REMOVE_OPERATION, error))?,
            );
        }
    }
    Ok(heads)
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
    Blocked(NestedReason),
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
            Some(_) => return Ok(SubmoduleCheckout::Blocked(NestedReason::NotDirectory)),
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
        return Ok(SubmoduleCheckout::Blocked(NestedReason::MissingGitlinkFile));
    }
    Ok(match absorbed_gitdir(&path, recorded) {
        Ok(gitdir) => SubmoduleCheckout::Absorbed(gitdir),
        Err(reason) => SubmoduleCheckout::Blocked(reason),
    })
}

fn absorbed_gitdir(path: &Path, recorded: Oid) -> Result<PathBuf, NestedReason> {
    let repo = Repository::open(path).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let canonical_checkout = path.canonicalize().map_err(remove_error)?;
    let workdir_matches = match repo.workdir() {
        Some(workdir) => workdir.canonicalize().map_err(remove_error)? == canonical_checkout,
        None => false,
    };
    if !workdir_matches {
        return Err(NestedReason::WorkdirMismatch);
    }
    let head = repo
        .head()
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .id();
    if head != recorded {
        return Err(NestedReason::HeadNotRecorded);
    }
    if !checkout_statuses(&repo)?.is_empty() {
        return Err(NestedReason::Modified);
    }
    if unignored_nested_repository(&repo, path, &HashSet::new())?.is_some() {
        return Err(NestedReason::NestedRepository);
    }
    if let Some(reason) = history_block(&repo)? {
        return Err(reason);
    }
    Ok(repo.path().canonicalize().map_err(remove_error)?)
}

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Oid, Repository, StatusOptions};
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
const REMOTE_REFERENCES_PREFIX: &[u8] = b"refs/remotes/";
const LINKED_WORKTREES_DIRECTORY: &str = "worktrees";
const LINKED_HEAD_FILE: &str = "HEAD";
const SYMBOLIC_HEAD_PREFIX: &str = "ref:";

pub(crate) enum NestedReason {
    UntrackedRepository,
    UnignoredRepository,
    NotDirectory,
    MissingGitlinkFile,
    WorkdirMismatch,
    HeadNotRecorded,
    Modified,
    AdminModules,
    NestedRepository,
    UnpushedCommits,
    DuplicateGitdir,
    UnaccountedModules,
    Unreadable(Error),
}

impl From<Error> for NestedReason {
    fn from(error: Error) -> Self {
        Self::Unreadable(error)
    }
}

impl fmt::Display for NestedReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UntrackedRepository => formatter.write_str("untracked nested repository"),
            Self::UnignoredRepository => formatter.write_str("unignored nested repository"),
            Self::NotDirectory => formatter.write_str("submodule path is not a directory"),
            Self::MissingGitlinkFile => formatter.write_str("submodule checkout has no gitfile"),
            Self::WorkdirMismatch => formatter.write_str("submodule gitdir points elsewhere"),
            Self::HeadNotRecorded => {
                formatter.write_str("submodule HEAD differs from the recorded commit")
            }
            Self::Modified => formatter.write_str("submodule has uncommitted changes"),
            Self::AdminModules => formatter.write_str("submodule has nested submodule data"),
            Self::NestedRepository => formatter.write_str("submodule contains a nested repository"),
            Self::UnpushedCommits => formatter.write_str("submodule has unpushed commits"),
            Self::DuplicateGitdir => formatter.write_str("submodules share one gitdir"),
            Self::UnaccountedModules => {
                formatter.write_str("module data not belonging to a clean submodule")
            }
            Self::Unreadable(error) => {
                write!(formatter, "submodule could not be verified: {error}")
            }
        }
    }
}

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
    for reference in repo.references_glob(ALL_REFERENCES_GLOB).map_err(walk_error)? {
        let reference = reference.map_err(walk_error)?;
        if reference.name_bytes().starts_with(REMOTE_REFERENCES_PREFIX) {
            continue;
        }
        match reference.peel(ObjectType::Commit) {
            Ok(commit) => walk.push(commit.id()).map_err(walk_error)?,
            Err(error) if error.code() == ErrorCode::Peel => return Ok(true),
            Err(error) => return Err(walk_error(error)),
        }
    }
    walk.push_head().map_err(walk_error)?;
    for detached in linked_worktree_heads(repo)? {
        walk.push(detached).map_err(walk_error)?;
    }
    walk.hide_glob(REMOTE_REFERENCES_GLOB).map_err(walk_error)?;
    Ok(walk.next().transpose().map_err(walk_error)?.is_some())
}

fn linked_worktree_heads(repo: &Repository) -> Result<Vec<Oid>, Error> {
    let directory = repo.path().join(LINKED_WORKTREES_DIRECTORY);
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
            heads.push(Oid::from_str(content).map_err(|error| git_err(REMOVE_OPERATION, error))?);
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
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let clean = repo
        .statuses(Some(&mut options))
        .map_err(|error| git_err(REMOVE_OPERATION, error))?
        .is_empty();
    if !clean {
        return Err(NestedReason::Modified);
    }
    if admin_modules_present(repo.path())? {
        return Err(NestedReason::AdminModules);
    }
    if unignored_nested_repository(&repo, path, &HashSet::new())?.is_some() {
        return Err(NestedReason::NestedRepository);
    }
    if unpushed_commits(&repo)? {
        return Err(NestedReason::UnpushedCommits);
    }
    Ok(repo.path().canonicalize().map_err(remove_error)?)
}

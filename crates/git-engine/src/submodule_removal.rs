use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Oid, Repository, Revwalk, StatusOptions};
use shared_errors::{Error, NestedReason};

use crate::{
    repository::git_err,
    staged_admin_removal::{
        MODULES_DIRECTORY, admin_modules_present, refuse_staged_admin_modules, restore_staged_admin,
    },
    worktrees::{
        GITLINK_FILE, GITLINK_MODE, REMOVE_OPERATION, nested_repository_at, removal_file_type,
        remove_error, unignored_nested_repository,
    },
};

const ALL_REFERENCES_GLOB: &str = "refs/*";
const LOCAL_BRANCHES_GLOB: &str = "refs/heads/*";
const REMOTE_REFERENCES_GLOB: &str = "refs/remotes/*";
const LINKED_WORKTREES_DIRECTORY: &str = "worktrees";
const LINKED_HEAD_FILE: &str = "HEAD";
const SYMBOLIC_HEAD_PREFIX: &str = "ref:";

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
    pinned: &HashSet<Oid>,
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
            .and_then(|repo| unpushed_commits(&repo, pinned))
        {
            Ok(false) => {}
            Ok(true) => return refuse_staged_admin_modules(admin, staged_admin),
            Err(error) => return restore_staged_admin(admin, staged_admin, error),
        }
    }
    Ok(())
}

pub(crate) fn pinned_gitlinks(repo: &Repository) -> Result<HashSet<Oid>, Error> {
    let git_failure = |error| git_err(REMOVE_OPERATION, error);
    let own_branch = repo.head().map_err(git_failure)?.name().map(str::to_owned);
    let mut other_trees = Vec::new();
    for reference in repo.references_glob(LOCAL_BRANCHES_GLOB).map_err(git_failure)? {
        let reference = reference.map_err(git_failure)?;
        if reference.name().map(str::to_owned) != own_branch {
            other_trees.push(reference.peel_to_tree().map_err(git_failure)?);
        }
    }
    let index = repo.index().map_err(git_failure)?;
    let mut pinned = HashSet::new();
    for entry in index.iter().filter(|entry| entry.mode == GITLINK_MODE) {
        let path = std::str::from_utf8(&entry.path).map_err(remove_error)?;
        for tree in &other_trees {
            match tree.get_path(Path::new(path)) {
                Ok(other) if other.id() == entry.id => {
                    pinned.insert(entry.id);
                }
                Ok(_) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_failure(error)),
            }
        }
    }
    Ok(pinned)
}

pub(crate) fn modules_accounted(
    admin: &Path,
    absorbed: &BTreeSet<PathBuf>,
    pinned: &HashSet<Oid>,
) -> Result<bool, Error> {
    let Some(found) = module_gitdirs(admin)? else {
        return Ok(false);
    };
    if !absorbed.is_subset(&found) {
        return Ok(false);
    }
    for gitdir in found.difference(absorbed) {
        let repo =
            Repository::open_bare(gitdir).map_err(|error| git_err(REMOVE_OPERATION, error))?;
        if unpushed_commits(&repo, pinned)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn push_unpinned(walk: &mut Revwalk<'_>, id: Oid, pinned: &HashSet<Oid>) -> Result<bool, Error> {
    if pinned.contains(&id) {
        return Ok(false);
    }
    walk.push(id).map_err(|error| git_err(REMOVE_OPERATION, error))?;
    Ok(true)
}

fn unpushed_commits(repo: &Repository, pinned: &HashSet<Oid>) -> Result<bool, Error> {
    let walk_error = |error| git_err(REMOVE_OPERATION, error);
    let mut walk = repo.revwalk().map_err(walk_error)?;
    let mut pushed = false;
    for reference in repo.references_glob(ALL_REFERENCES_GLOB).map_err(walk_error)? {
        let reference = reference.map_err(walk_error)?;
        if reference.is_remote() {
            continue;
        }
        match reference.peel(ObjectType::Commit) {
            Ok(commit) => pushed |= push_unpinned(&mut walk, commit.id(), pinned)?,
            Err(error) if error.code() == ErrorCode::Peel => return Ok(true),
            Err(error) => return Err(walk_error(error)),
        }
    }
    let head = repo.head().map_err(walk_error)?.peel_to_commit().map_err(walk_error)?.id();
    pushed |= push_unpinned(&mut walk, head, pinned)?;
    for detached in linked_worktree_heads(repo)? {
        pushed |= push_unpinned(&mut walk, detached, pinned)?;
    }
    if !pushed {
        return Ok(false);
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
    if unpushed_commits(&repo, &HashSet::from([recorded]))? {
        return Err(NestedReason::UnpushedCommits);
    }
    Ok(repo.path().canonicalize().map_err(remove_error)?)
}

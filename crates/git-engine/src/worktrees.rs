use std::path::{Component, Path, PathBuf};

use git2::{
    BranchType, ErrorCode, Repository, Worktree as GitWorktree, WorktreeAddOptions,
    WorktreeLockStatus, WorktreePruneOptions,
};
use shared_errors::Error;
use shared_types::{Worktree, WorktreeState};

use crate::{
    repository::{git_err, open_repository},
    status::get_repository_status,
};

const ADD_OPERATION: &str = "add";
const BRANCH_OPERATION: &str = "branch";
const COMMONDIR_FILE: &str = "commondir";
const CURRENT_WORKTREE_OPERATION: &str = "current_worktree";
const FIND_OPERATION: &str = "find";
const LIST_OPERATION: &str = "list";
const PRUNE_OPERATION: &str = "prune";
const STATE_OPERATION: &str = "state";

pub fn list_worktrees(repo_path: &str) -> Result<Vec<Worktree>, Error> {
    let repo = open_repository(repo_path)?;
    worktree_records(&repo)
}

fn worktree_records(repo: &Repository) -> Result<Vec<Worktree>, Error> {
    let mut worktrees = Vec::new();

    if repo.workdir().is_some() {
        push_repository_worktree_record(&mut worktrees, repo)?;
    }

    if repo.is_worktree() {
        let main = main_repository(repo)?;
        push_repository_worktree_record(&mut worktrees, &main)?;
    }

    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    for name in names.iter() {
        let name =
            name.ok_or_else(|| invalid_worktree(LIST_OPERATION, "worktree name is not UTF-8"))?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        push_worktree_record(&mut worktrees, &worktree)?;
    }

    Ok(worktrees)
}

pub fn add_worktree(
    repo_path: &str,
    name: &str,
    worktree_path: &str,
    branch_name: &str,
) -> Result<WorktreeState, Error> {
    validate_worktree_name(name)?;
    validate_branch_name(branch_name)?;

    let repo = open_repository(repo_path)?;
    let target_path = resolve_worktree_path(&repo, worktree_path, ADD_OPERATION, false)?;
    let branch = find_or_create_branch(&repo, branch_name)?;
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let worktree = repo
        .worktree(name, &target_path, Some(&options))
        .map_err(|err| git_err(ADD_OPERATION, err))?;
    ensure_worktree_within_repository(&repo, &worktree, ADD_OPERATION)?;

    worktree_state(&repo, &worktree)
}

pub fn remove_worktree(repo_path: &str, worktree_path: &str) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let target_path = resolve_worktree_path(&repo, worktree_path, PRUNE_OPERATION, true)?;
    let worktree = find_worktree_at_path(&repo, &target_path)?;
    let state = worktree_state(&repo, &worktree)?;

    if state.is_current {
        return Err(invalid_worktree(
            PRUNE_OPERATION,
            "the repository's current worktree cannot be removed",
        ));
    }

    if state.worktree.locked {
        return Err(invalid_worktree(PRUNE_OPERATION, "locked worktrees cannot be removed"));
    }

    if !state.status.entries.is_empty() {
        return Err(invalid_worktree(PRUNE_OPERATION, "dirty worktrees cannot be removed"));
    }

    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    worktree.prune(Some(&mut options)).map_err(|err| git_err(PRUNE_OPERATION, err))?;
    Ok(state)
}

pub fn prune_worktrees(repo_path: &str) -> Result<Vec<Worktree>, Error> {
    let repo = open_repository(repo_path)?;
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut pruned = Vec::new();

    for name in names.iter() {
        let name =
            name.ok_or_else(|| invalid_worktree(LIST_OPERATION, "worktree name is not UTF-8"))?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        if worktree.is_prunable(None).map_err(|err| git_err(PRUNE_OPERATION, err))? {
            let record = worktree_record(&worktree)?;
            worktree.prune(None).map_err(|err| git_err(PRUNE_OPERATION, err))?;
            pruned.push(record);
        }
    }

    Ok(pruned)
}

pub fn get_worktree_state(repo_path: &str, worktree_path: &str) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    let target_path = resolve_worktree_path(&repo, worktree_path, STATE_OPERATION, true)?;

    if let Some(current_path) = repo.workdir() {
        if paths_match(current_path, &target_path)? {
            return repository_worktree_state(&repo, true);
        }
    }

    if repo.is_worktree() {
        let main = main_repository(&repo)?;
        if paths_match(&repository_workdir(&main)?, &target_path)? {
            return repository_worktree_state(&main, false);
        }
    }

    let worktree = find_worktree_at_path(&repo, &target_path)?;
    worktree_state(&repo, &worktree)
}

fn find_or_create_branch<'repo>(
    repo: &'repo Repository,
    branch_name: &str,
) -> Result<git2::Branch<'repo>, Error> {
    match repo.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => Ok(branch),
        Err(err) if err.code() == ErrorCode::NotFound => {
            let head = repo.head().map_err(|err| git_err(BRANCH_OPERATION, err))?;
            let commit = head.peel_to_commit().map_err(|err| git_err(BRANCH_OPERATION, err))?;
            repo.branch(branch_name, &commit, false).map_err(|err| git_err(BRANCH_OPERATION, err))
        }
        Err(err) => Err(git_err(BRANCH_OPERATION, err)),
    }
}

fn find_worktree_at_path(repo: &Repository, target_path: &Path) -> Result<GitWorktree, Error> {
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    for name in names.iter() {
        let name =
            name.ok_or_else(|| invalid_worktree(LIST_OPERATION, "worktree name is not UTF-8"))?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        if paths_match(worktree.path(), target_path)? {
            return Ok(worktree);
        }
    }

    Err(invalid_worktree(FIND_OPERATION, "no worktree matches the requested path"))
}

fn worktree_state(repo: &Repository, worktree: &GitWorktree) -> Result<WorktreeState, Error> {
    let worktree_path = worktree.path();
    let is_current = match repo.workdir() {
        Some(current_path) => paths_match(worktree_path, current_path)?,
        None => false,
    };
    let path = path_as_string(worktree_path, STATE_OPERATION)?;
    let status = get_repository_status(&path)?;

    Ok(WorktreeState { worktree: worktree_record(worktree)?, is_current, status })
}

fn worktree_record(worktree: &GitWorktree) -> Result<Worktree, Error> {
    let locked = match worktree.is_locked().map_err(|err| git_err(STATE_OPERATION, err))? {
        WorktreeLockStatus::Unlocked => false,
        WorktreeLockStatus::Locked(_) => true,
    };
    let prunable = worktree.is_prunable(None).map_err(|err| git_err(STATE_OPERATION, err))?;
    if prunable {
        return Ok(Worktree {
            path: path_as_string(worktree.path(), STATE_OPERATION)?,
            branch_name: None,
            head_oid: None,
            locked,
            prunable,
        });
    }

    let repo = Repository::open(worktree.path()).map_err(|err| git_err(STATE_OPERATION, err))?;
    let (branch_name, head_oid) = head_details(&repo)?;

    Ok(Worktree {
        path: path_as_string(
            &canonicalize_path(worktree.path(), STATE_OPERATION)?,
            STATE_OPERATION,
        )?,
        branch_name,
        head_oid,
        locked,
        prunable,
    })
}

fn repository_worktree_state(repo: &Repository, is_current: bool) -> Result<WorktreeState, Error> {
    let path = path_as_string(
        &canonicalize_path(&repository_workdir(repo)?, STATE_OPERATION)?,
        STATE_OPERATION,
    )?;
    let status = get_repository_status(&path)?;

    Ok(WorktreeState { worktree: repository_worktree_record(repo)?, is_current, status })
}

fn repository_worktree_record(repo: &Repository) -> Result<Worktree, Error> {
    let (branch_name, head_oid) = head_details(repo)?;

    Ok(Worktree {
        path: path_as_string(
            &canonicalize_path(&repository_workdir(repo)?, STATE_OPERATION)?,
            STATE_OPERATION,
        )?,
        branch_name,
        head_oid,
        locked: false,
        prunable: false,
    })
}

fn head_details(repo: &Repository) -> Result<(Option<String>, Option<String>), Error> {
    match repo.head() {
        Ok(head) => {
            Ok((head.shorthand().map(str::to_string), head.target().map(|oid| oid.to_string())))
        }
        Err(err) if err.code() == ErrorCode::UnbornBranch || err.code() == ErrorCode::NotFound => {
            Ok((None, None))
        }
        Err(err) => Err(git_err(STATE_OPERATION, err)),
    }
}

fn resolve_worktree_path(
    repo: &Repository,
    input: &str,
    operation: &'static str,
    accepts_record_path: bool,
) -> Result<PathBuf, Error> {
    let input_path = Path::new(input);
    if input_path.as_os_str().is_empty() || input.contains('\0') {
        return Err(invalid_worktree(operation, "worktree path cannot be empty"));
    }

    if input_path.is_absolute() {
        if !accepts_record_path {
            return Err(invalid_worktree(
                operation,
                "worktree path must be relative and cannot traverse outside the repository",
            ));
        }

        let canonical_input = canonicalize_path(input_path, operation)?;
        if path_as_string(&canonical_input, operation)? != input {
            return Err(invalid_worktree(operation, "worktree record path must be canonical"));
        }

        let canonical_input_string = path_as_string(&canonical_input, operation)?;
        let is_registered =
            worktree_records(repo)?.iter().any(|worktree| worktree.path == canonical_input_string);
        if !is_registered {
            return Err(invalid_worktree(operation, "no worktree matches the requested path"));
        }

        return Ok(canonical_input);
    }

    if has_parent_component(input_path) {
        return Err(invalid_worktree(
            operation,
            "worktree path must be relative and cannot traverse outside the repository",
        ));
    }

    let root = repository_workdir(repo)?;
    let root = canonicalize_path(&root, operation)?;
    let target = root.join(input_path);
    let existing_ancestor = nearest_existing_ancestor(&target, operation)?;
    let canonical_ancestor = canonicalize_path(&existing_ancestor, operation)?;

    if !canonical_ancestor.starts_with(&root) {
        return Err(invalid_worktree(operation, "worktree path resolves outside the repository"));
    }

    Ok(target)
}

fn ensure_worktree_within_repository(
    repo: &Repository,
    worktree: &GitWorktree,
    operation: &'static str,
) -> Result<(), Error> {
    let root = canonicalize_path(&repository_workdir(repo)?, operation)?;
    let target = canonicalize_path(worktree.path(), operation)?;

    if !target.starts_with(&root) {
        return Err(invalid_worktree(operation, "worktree path resolves outside the repository"));
    }

    Ok(())
}

fn main_repository(repo: &Repository) -> Result<Repository, Error> {
    let git_dir = canonicalize_path(repo.path(), LIST_OPERATION)?;
    let commondir_path = git_dir.join(COMMONDIR_FILE);
    let commondir = std::fs::read_to_string(&commondir_path)
        .map_err(|err| worktree_err(LIST_OPERATION, &err.to_string()))?;
    let commondir = Path::new(commondir.trim_end_matches(['\r', '\n']));
    if commondir.as_os_str().is_empty() {
        return Err(invalid_worktree(LIST_OPERATION, "worktree common directory is invalid"));
    }

    let common_dir = if commondir.is_absolute() {
        canonicalize_path(commondir, LIST_OPERATION)?
    } else {
        canonicalize_path(&git_dir.join(commondir), LIST_OPERATION)?
    };
    if !git_dir.starts_with(&common_dir) {
        return Err(invalid_worktree(
            LIST_OPERATION,
            "worktree common directory resolves outside the git directory",
        ));
    }

    Repository::open(&common_dir).map_err(|err| git_err(LIST_OPERATION, err))
}

fn push_worktree_record(records: &mut Vec<Worktree>, worktree: &GitWorktree) -> Result<(), Error> {
    let record = worktree_record(worktree)?;
    if !records.iter().any(|listed| listed.path == record.path) {
        records.push(record);
    }
    Ok(())
}

fn push_repository_worktree_record(
    records: &mut Vec<Worktree>,
    repo: &Repository,
) -> Result<(), Error> {
    let record = repository_worktree_record(repo)?;
    if !records.iter().any(|listed| listed.path == record.path) {
        records.push(record);
    }
    Ok(())
}

fn repository_workdir(repo: &Repository) -> Result<PathBuf, Error> {
    repo.workdir().map(Path::to_path_buf).ok_or_else(|| {
        worktree_err(CURRENT_WORKTREE_OPERATION, "bare repositories have no worktree")
    })
}

fn nearest_existing_ancestor(path: &Path, operation: &'static str) -> Result<PathBuf, Error> {
    let mut candidate = path.to_path_buf();
    loop {
        if candidate.exists() {
            return Ok(candidate);
        }
        let parent = candidate.parent().ok_or_else(|| {
            invalid_worktree(operation, "worktree path has no existing repository ancestor")
        })?;
        candidate = parent.to_path_buf();
    }
}

fn canonicalize_path(path: &Path, operation: &'static str) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|err| worktree_err(operation, &err.to_string()))
}

fn paths_match(first: &Path, second: &Path) -> Result<bool, Error> {
    Ok(canonicalize_path(first, FIND_OPERATION)? == canonicalize_path(second, FIND_OPERATION)?)
}

fn path_as_string(path: &Path, operation: &'static str) -> Result<String, Error> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| worktree_err(operation, "worktree path is not UTF-8"))
}

fn has_parent_component(path: &Path) -> bool {
    path.components().any(|component| matches!(component, Component::ParentDir))
}

fn validate_worktree_name(name: &str) -> Result<(), Error> {
    let name_path = Path::new(name);
    if name.is_empty()
        || name.chars().any(char::is_control)
        || name.contains("..")
        || name.contains(['/', '\\'])
        || name_path.is_absolute()
        || has_parent_component(name_path)
        || !name_path.components().all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(invalid_worktree(ADD_OPERATION, "worktree name is invalid"));
    }
    Ok(())
}

fn validate_branch_name(name: &str) -> Result<(), Error> {
    validate_name(name, "branch name")
}

fn validate_name(name: &str, kind: &str) -> Result<(), Error> {
    let name_path = Path::new(name);
    if name.is_empty()
        || name.contains('\0')
        || name_path.is_absolute()
        || has_parent_component(name_path)
    {
        return Err(invalid_worktree(ADD_OPERATION, &format!("{kind} is invalid")));
    }
    Ok(())
}

fn invalid_worktree(operation: &'static str, reason: &str) -> Error {
    Error::Worktree { operation, detail: reason.to_string() }
}

fn worktree_err(operation: &'static str, detail: &str) -> Error {
    Error::Worktree { operation, detail: detail.to_string() }
}

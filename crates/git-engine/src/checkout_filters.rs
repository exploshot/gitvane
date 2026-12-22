use std::os::unix::fs::OpenOptionsExt;
use std::{collections::BTreeSet, fs, io::Write, process::Command};

use git2::{
    AttrCheckFlags, CheckoutNotificationType, Index, Object, Repository, build::CheckoutBuilder,
};
use shared_errors::{CheckoutFilterRefusal, Error};

use crate::{
    GitEnvironmentPolicy,
    agent_worktrees::active_checkout_filter,
    git_environment::{capture_capped_output, select_repository_location},
    repository::git_err,
};

const OPERATION: &str = "checkout_filters";
const DIAGNOSTIC_BYTES: usize = 64 * 1024;
const WORKTREE_REQUIRED: &str = "filtered checkout requires a working directory";
const NON_UTF8_PATH: &str = "filtered checkout path is not UTF-8";
const UNSUPPORTED_RECOVERY: &str = "checkout failed after changing non-file paths";
const FILTERABLE_MODES: [git2::FileMode; 2] =
    [git2::FileMode::Blob, git2::FileMode::BlobExecutable];
const NO_HEAD_ERRORS: [git2::ErrorCode; 2] =
    [git2::ErrorCode::UnbornBranch, git2::ErrorCode::NotFound];
const ABSENT_PATH_KINDS: [std::io::ErrorKind; 2] =
    [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory];
const DISABLE_HOOKS: &str = "core.hooksPath=/dev/null";
const DISABLE_FSMONITOR: &str = "core.fsmonitor=false";

pub fn require_unfiltered_checkout<'repo>(
    repo: &'repo Repository,
    object: Option<&Object<'_>>,
    index: Option<&Index>,
    checkout: &CheckoutBuilder<'_>,
) -> Result<&'repo Repository, Error> {
    let Some(mut probe) = checkout.checkout_probe() else {
        return Ok(repo);
    };
    let mut paths = BTreeSet::new();
    probe.notify_on(CheckoutNotificationType::UPDATED).notify(|_, path, _, target, _| {
        if let (Some(path), Some(target)) = (path, target)
            && FILTERABLE_MODES.contains(&target.mode())
        {
            paths.insert(path.to_path_buf());
        }
        true
    });
    let mut attributes =
        Index::new_ext(repo.object_format()).map_err(|error| git_err(OPERATION, error))?;
    if let Some(index) = index {
        for entry in index.iter() {
            attributes.add(&entry).map_err(|error| git_err(OPERATION, error))?;
        }
    } else {
        let tree = match object {
            Some(object) => object.peel_to_tree(),
            None => repo.head().and_then(|head| head.peel_to_tree()),
        }
        .map_err(|error| git_err(OPERATION, error))?;
        attributes.read_tree(&tree).map_err(|error| git_err(OPERATION, error))?;
    }
    let result = if let Some(object) = object {
        repo.checkout_tree(object, Some(&mut probe))
    } else if index.is_some() {
        repo.checkout_index(Some(&mut attributes), Some(&mut probe))
    } else {
        repo.checkout_head(Some(&mut probe))
    };
    drop(probe);
    match result {
        Ok(()) => {}
        Err(error)
            if matches!(error.code(), git2::ErrorCode::Conflict | git2::ErrorCode::Uncommitted) =>
        {
            return Ok(repo);
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    if paths.is_empty() {
        return Ok(repo);
    }
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let target = Repository::open(repo.path()).map_err(|error| git_err(OPERATION, error))?;
    target.set_config(&config).map_err(|error| git_err(OPERATION, error))?;
    target.set_index(&mut attributes).map_err(|error| git_err(OPERATION, error))?;
    for path in paths {
        for (repo, flags) in
            [(repo, AttrCheckFlags::FILE_THEN_INDEX), (&target, AttrCheckFlags::INDEX_ONLY)]
        {
            if let Some(driver) = active_checkout_filter(repo, &config, &path, flags)? {
                return Err(Error::CheckoutFilterUnavailable {
                    driver,
                    reason: CheckoutFilterRefusal::Libgit2Checkout,
                });
            }
        }
    }
    Ok(repo)
}

pub(crate) fn materialize(
    repo: &Repository,
    object: &Object<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let tree = object.peel_to_tree().map_err(|error| git_err(OPERATION, error))?;
    let previous = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|error| git_err(OPERATION, error))?),
        Err(error) if NO_HEAD_ERRORS.contains(&error.code()) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let diff = repo
        .diff_tree_to_tree(previous.as_ref(), Some(&tree), None)
        .map_err(|error| git_err(OPERATION, error))?;
    if !diff.deltas().any(|delta| FILTERABLE_MODES.contains(&delta.new_file().mode())) {
        return Ok(false);
    }
    let mut probe = CheckoutBuilder::new();
    probe.force().overwrite_ignored(false).update_index(false).disable_pathspec_match(true);
    for delta in diff.deltas() {
        if let Some(path) = delta.new_file().path() {
            probe.path(path).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    match require_unfiltered_checkout(repo, Some(object), None, &probe) {
        Err(Error::CheckoutFilterUnavailable { driver, .. }) => {
            if crate::agent_worktrees::is_managed_filter_worktree(repo)? {
                return Err(Error::CheckoutFilterUnavailable {
                    driver,
                    reason: CheckoutFilterRefusal::IsolatedWorktree,
                });
            }
        }
        Err(error) => return Err(error),
        Ok(_) => return Ok(false),
    }
    let mut backup = std::collections::BTreeMap::new();
    let mut recoverable = true;
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path() {
                let relative = path
                    .to_str()
                    .ok_or_else(|| Error::Validation { reason: NON_UTF8_PATH.to_owned() })?;
                let path = crate::validation::validated_diff_index_entry_path(repo, relative)?;
                match fs::symlink_metadata(&path) {
                    Ok(metadata) if metadata.is_file() => {
                        let bytes = fs::read(&path).map_err(io_error)?;
                        backup.insert(relative.to_owned(), Some((bytes, metadata.permissions())));
                    }
                    Ok(_) => recoverable = false,
                    Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {
                        backup.insert(relative.to_owned(), None);
                    }
                    Err(error) => return Err(io_error(error)),
                }
            }
        }
    }
    let mut command = command(repo, environment)?;
    command.args(["read-tree", "-m", "-u"]);
    if let Some(previous) = previous {
        command.arg(previous.id().to_string());
    }
    command.arg(tree.id().to_string());
    let output = capture_capped_output(&mut command, OPERATION, None, DIAGNOSTIC_BYTES);
    if !matches!(&output, Ok(output) if output.status.success()) {
        for (relative, contents) in backup {
            let path = crate::validation::validated_diff_index_entry_path(repo, &relative)
                .map_err(|error| Error::CheckoutFilterPartial { detail: error.to_string() })?;
            match contents {
                Some((bytes, permissions)) => {
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
                        .open(path)
                        .map_err(partial_error)?;
                    file.write_all(&bytes).map_err(partial_error)?;
                    file.set_permissions(permissions).map_err(partial_error)?;
                }
                None => match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {}
                    Err(error) => return Err(partial_error(error)),
                },
            }
        }
        if !recoverable {
            return Err(Error::CheckoutFilterPartial { detail: UNSUPPORTED_RECOVERY.to_owned() });
        }
        let output =
            output.map_err(|error| Error::CheckoutFilterPartial { detail: error.to_string() })?;
        return Err(Error::CheckoutFilterFailed {
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(true)
}

pub(crate) fn tracked_changes(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    match repo.head() {
        Ok(_) => {}
        Err(error) if NO_HEAD_ERRORS.contains(&error.code()) => {
            return Ok(true);
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    for args in [
        ["diff-index", "--quiet", "HEAD", "--"].as_slice(),
        ["diff-files", "--quiet", "--"].as_slice(),
    ] {
        let output = capture_capped_output(
            command(repo, environment)?.args(args),
            OPERATION,
            None,
            DIAGNOSTIC_BYTES,
        )?;
        match output.status.code() {
            Some(0) => {}
            Some(1) => return Ok(true),
            _ => {
                return Err(Error::CheckoutFilterFailed {
                    detail: String::from_utf8_lossy(&output.stderr).into_owned(),
                });
            }
        }
    }
    Ok(false)
}

fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn partial_error(error: std::io::Error) -> Error {
    Error::CheckoutFilterPartial { detail: error.to_string() }
}

fn command(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<Command, Error> {
    let mut command = Command::new("git");
    select_repository_location(&mut command, repo, environment)?;
    let absent = |result: Result<std::path::PathBuf, git2::Error>| match result {
        Ok(_) => Ok(false),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(OPERATION, error)),
    };
    if absent(git2::Config::find_global())? && absent(git2::Config::find_xdg())? {
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    }
    if absent(git2::Config::find_system())? {
        command.env("GIT_CONFIG_NOSYSTEM", "1");
    }
    command.args(["--no-optional-locks", "-c", DISABLE_HOOKS, "-c", DISABLE_FSMONITOR]);
    command.current_dir(
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.to_owned() })?,
    );
    Ok(command)
}

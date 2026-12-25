use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use git2::{
    AttrCheckFlags, CheckoutNotificationType, Diff, Index, Object, ObjectType, Oid, Repository,
    Tree, build::CheckoutBuilder,
};
use shared_errors::{CheckoutFilterRefusal, Error};

use crate::{
    GitEnvironmentPolicy,
    agent_worktrees::active_checkout_filter,
    checkout::CHECKOUT_REFUSED,
    git_environment::{capture_capped_output, select_repository_location, worktree_git_command},
    repository::{git_err, open_repository_path},
};

const OPERATION: &str = "checkout_filters";
const DIAGNOSTIC_BYTES: usize = 64 * 1024;
const WORKTREE_REQUIRED: &str = "filtered checkout requires a working directory";
const NON_UTF8_PATH: &str = "filtered checkout path is not UTF-8";
const UNSUPPORTED_RECOVERY: &str = "filtered checkout path contains a symlink";
const FILTER_COMMAND_KEYS: &str = "^filter\\..*\\.(smudge|process)$";
const FILTERABLE_MODES: [git2::FileMode; 2] =
    [git2::FileMode::Blob, git2::FileMode::BlobExecutable];
const NO_HEAD_ERRORS: [git2::ErrorCode; 2] =
    [git2::ErrorCode::UnbornBranch, git2::ErrorCode::NotFound];
const ABSENT_PATH_KINDS: [std::io::ErrorKind; 2] =
    [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory];
const PATHSPEC_BATCH: usize = 256;
const REFRESH_INDEX: [&str; 3] = ["update-index", "-q", "--refresh"];
const SHELL: &str = "sh";
const SHELL_COMMAND: &str = "-c";
const NO_PROMPTS: [(&str, &str); 3] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS", "")];
const DISABLE_HOOKS: &str = "core.hooksPath=/dev/null";

pub fn require_unfiltered_checkout<'repo>(
    repo: &'repo Repository,
    object: Option<&Object<'_>>,
    index: Option<&Index>,
    checkout: &CheckoutBuilder<'_>,
) -> Result<&'repo Repository, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    if !has_filter_commands(repo)? {
        return Ok(repo);
    }
    let mut paths = BTreeSet::new();
    let Some(mut probe) = checkout.checkout_probe() else {
        return Ok(repo);
    };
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
    let target = open_repository_path(repo.path())?;
    target.set_config(&config).map_err(|error| git_err(OPERATION, error))?;
    target.set_index(&mut attributes).map_err(|error| git_err(OPERATION, error))?;
    for path in paths {
        for (repo, flags) in
            [(repo, AttrCheckFlags::FILE_THEN_INDEX), (&target, AttrCheckFlags::INDEX_ONLY)]
        {
            if let Some(driver) = active_checkout_filter(repo, &config, &path, flags)? {
                return Err(Error::CheckoutFilterUnavailable {
                    driver,
                    reason: if crate::agent_worktrees::is_managed_filter_worktree(repo)? {
                        CheckoutFilterRefusal::IsolatedWorktree
                    } else {
                        CheckoutFilterRefusal::Libgit2Checkout
                    },
                });
            }
        }
    }
    Ok(repo)
}

pub(crate) fn requires_filters(repo: &Repository, object: &Object<'_>) -> Result<bool, Error> {
    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    match require_unfiltered_checkout(repo, Some(object), None, &checkout) {
        Err(Error::CheckoutFilterUnavailable {
            reason: CheckoutFilterRefusal::Libgit2Checkout,
            ..
        }) => Ok(true),
        gated => {
            gated?;
            Ok(false)
        }
    }
}

pub(crate) fn switch_would_overwrite(
    repo: &Repository,
    from: Oid,
    to: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let tree = |oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(OPERATION, error))
    };
    let diff = repo
        .diff_tree_to_tree(Some(&tree(from)?), Some(&tree(to)?), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let paths: Vec<PathBuf> = diff
        .deltas()
        .flat_map(|delta| [delta.old_file().path(), delta.new_file().path()])
        .flatten()
        .map(Path::to_path_buf)
        .collect();
    run_plumbing(repo, environment, &REFRESH_INDEX)?;
    if tracked_changes(repo, &paths, environment)? {
        return Ok(true);
    }
    let added: Vec<&Path> = diff
        .deltas()
        .filter(|delta| delta.status() == git2::Delta::Added)
        .filter_map(|delta| delta.new_file().path())
        .collect();
    if added.is_empty() {
        return Ok(false);
    }
    let mut checkout = CheckoutBuilder::new();
    checkout.dry_run().update_index(false).overwrite_ignored(false).disable_pathspec_match(true);
    for path in added {
        checkout.path(path).map_err(|error| git_err(OPERATION, error))?;
    }
    match repo.checkout_tree(tree(to)?.as_object(), Some(&mut checkout)) {
        Ok(()) => Ok(false),
        Err(error) if error.code() == git2::ErrorCode::Conflict => Ok(true),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) fn materialize(
    repo: &Repository,
    object: &Object<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let tree = object.peel_to_tree().map_err(|error| git_err(OPERATION, error))?;
    let previous = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|error| git_err(OPERATION, error))?),
        Err(error) if NO_HEAD_ERRORS.contains(&error.code()) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    materialize_from(repo, previous.as_ref(), &tree, environment)
}

pub(crate) fn materialize_from(
    repo: &Repository,
    previous: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let diff = repo
        .diff_tree_to_tree(previous, Some(tree), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let previous = match previous {
        Some(tree) => tree.id(),
        None => Oid::hash_object_ext(ObjectType::Tree, &[], repo.object_format())
            .map_err(|error| git_err(OPERATION, error))?,
    };
    let (previous, target) = (previous.to_string(), tree.id().to_string());
    run_plumbing(repo, environment, &REFRESH_INDEX)?;
    run_plumbing(repo, environment, &["read-tree", "-m", "-u", "--dry-run", &previous, &target])
        .map_err(|error| match error {
            Error::CheckoutFilterFailed { detail } => {
                Error::Git { operation: CHECKOUT_REFUSED, detail }
            }
            error => error,
        })?;
    restoring_on_failure(repo, &diff, environment, || {
        run_plumbing(repo, environment, &["read-tree", "-m", "-u", &previous, &target])
    })
}

pub(crate) fn restoring_on_failure(
    repo: &Repository,
    diff: &Diff<'_>,
    environment: GitEnvironmentPolicy,
    write: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let directory = tempfile::tempdir_in(repo.path()).map_err(io_error)?;
    let mut backup = std::collections::BTreeMap::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if !file.exists() || file.mode() == git2::FileMode::Commit {
                continue;
            }
            if let Some(path) = file.path() {
                let relative = path
                    .to_str()
                    .ok_or_else(|| Error::Validation { reason: NON_UTF8_PATH.to_owned() })?;
                if backup.contains_key(relative) {
                    continue;
                }
                let path = crate::validation::validated_diff_index_entry_path(repo, relative)?;
                let saved = directory.path().join(backup.len().to_string());
                match fs::symlink_metadata(&path) {
                    Ok(metadata) if metadata.is_file() || metadata.is_symlink() => {
                        copy_entry(&path, &saved).map_err(io_error)?;
                        backup.insert(relative.to_owned(), Some(saved));
                    }
                    Ok(metadata) if metadata.is_dir() => {
                        backup.insert(relative.to_owned(), None);
                    }
                    Ok(_) => {}
                    Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {
                        backup.insert(relative.to_owned(), None);
                    }
                    Err(error) => return Err(io_error(error)),
                }
            }
        }
    }
    let staged = staged_ids(repo, diff)?;
    if let Err(error) = write() {
        if staged_ids(repo, diff)? != staged {
            return Err(error);
        }
        let mut failures = Vec::new();
        let mut restore = Vec::new();
        for (relative, saved) in backup.into_iter().rev() {
            match recovery_path(repo, &relative)
                .and_then(|path| remove_entry(&path).map_err(io_error))
            {
                Ok(()) => restore.push((relative, saved)),
                Err(error) => failures.push(format!("{relative}: {error}")),
            }
        }
        for (relative, saved) in restore.into_iter().rev() {
            let restored = (|| -> Result<(), Error> {
                let path = recovery_path(repo, &relative)?;
                if let Some(saved) = saved {
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent).map_err(io_error)?;
                    }
                    copy_entry(&saved, &path).map_err(io_error)?;
                    fs::remove_file(saved).map_err(io_error)?;
                }
                Ok(())
            })();
            if let Err(error) = restored {
                failures.push(format!("{relative}: {error}"));
            }
        }
        if !failures.is_empty() {
            return Err(Error::CheckoutFilterPartial {
                detail: format!(
                    "{error}; {}; backup: {}",
                    failures.join("; "),
                    directory.keep().display()
                ),
            });
        }
        return Err(match run_plumbing(repo, environment, &REFRESH_INDEX) {
            Ok(()) => error,
            Err(cleanup) => error.with_cleanup(cleanup),
        });
    }
    Ok(())
}

fn remove_entry(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    remove_entry(&entry.path())?;
                }
            }
            fs::remove_dir(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => Ok(()),
        Err(error) => Err(error),
    }
}

fn staged_ids(repo: &Repository, diff: &Diff<'_>) -> Result<Vec<Option<Oid>>, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    Ok(diff
        .deltas()
        .filter_map(|delta| delta.new_file().path().or_else(|| delta.old_file().path()))
        .map(|path| index.get_path(path, 0).map(|entry| entry.id))
        .collect())
}

pub(crate) fn recovery_path(repo: &Repository, relative: &str) -> Result<PathBuf, Error> {
    let path = crate::validation::validated_diff_index_entry_path(repo, relative)?;
    for ancestor in path.ancestors().skip(1) {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_symlink() => {
                return Err(Error::Validation {
                    reason: format!("{relative}: {UNSUPPORTED_RECOVERY}"),
                });
            }
            Ok(_) => {}
            Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(path)
}

pub(crate) fn conflicts_are_unmodified(
    repo: &Repository,
    paths: &[PathBuf],
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    if paths.is_empty()
        || !has_filter_commands(repo)?
        || crate::agent_worktrees::is_managed_filter_worktree(repo)?
    {
        return Ok(false);
    }
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    if paths.iter().any(|path| index.get_path(path, 0).is_none()) {
        return Ok(false);
    }
    run_plumbing(repo, environment, &REFRESH_INDEX)?;
    Ok(!tracked_changes(repo, paths, environment)?)
}

pub(crate) fn tracked_changes(
    repo: &Repository,
    paths: &[PathBuf],
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    match repo.head() {
        Ok(_) => {}
        Err(error) if NO_HEAD_ERRORS.contains(&error.code()) => return Ok(true),
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    for batch in paths.chunks(PATHSPEC_BATCH) {
        for args in [["diff-index", "--quiet", "HEAD"].as_slice(), &["diff-files", "--quiet"]] {
            let mut command = command(repo, environment)?;
            command.arg("--literal-pathspecs").args(args).arg("--").args(batch);
            let output = capture_capped_output(&mut command, OPERATION, None, DIAGNOSTIC_BYTES)?;
            match output.status.code() {
                Some(0) => {}
                Some(1) => return Ok(true),
                _ => return Err(filter_failure(&output.stderr)),
            }
        }
    }
    Ok(false)
}

fn run_plumbing(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    args: &[&str],
) -> Result<(), Error> {
    let output = capture_capped_output(
        command(repo, environment)?.args(args),
        OPERATION,
        None,
        DIAGNOSTIC_BYTES,
    )?;
    if !output.status.success() {
        return Err(filter_failure(&output.stderr));
    }
    Ok(())
}

fn filter_failure(stderr: &[u8]) -> Error {
    Error::CheckoutFilterFailed { detail: String::from_utf8_lossy(stderr).into_owned() }
}

pub(crate) fn has_filter_commands(repo: &Repository) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut entries =
        config.entries(Some(FILTER_COMMAND_KEYS)).map_err(|error| git_err(OPERATION, error))?;
    Ok(entries.next().transpose().map_err(|error| git_err(OPERATION, error))?.is_some())
}

fn copy_entry(source: &Path, target: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(source)?.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(source)?, target)
    } else {
        fs::copy(source, target).map(|_| ())
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

pub(crate) fn command(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = worktree_git_command();
    select_repository_location(&mut command, repo, environment)?;
    command.args(["--no-optional-locks", "-c", DISABLE_HOOKS]);
    command.current_dir(
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.to_owned() })?,
    );
    Ok(command)
}

pub(crate) fn spawn_filter(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    script: &OsStr,
) -> Result<Child, Error> {
    let mut command = Command::new(SHELL);
    select_repository_location(&mut command, repo, environment)?;
    command
        .arg(SHELL_COMMAND)
        .arg(script)
        .envs(NO_PROMPTS)
        .current_dir(
            repo.workdir()
                .ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.to_owned() })?,
        )
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(io_error)
}

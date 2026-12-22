use std::{collections::BTreeMap, fs, process::Command};

use git2::{ErrorCode, Object, Repository};
use shared_errors::{CheckoutFilterRefusal, Error};

use crate::{
    GitEnvironmentPolicy,
    git_environment::{capture_capped_output, select_repository_location},
    repository::git_err,
};

const OPERATION: &str = "checkout_filters";
const GIT: &str = "git";
const CONFIG_ARGS: [&str; 4] = ["config", "--null", "--name-only", "--get-regexp"];
const FILTER_KEYS: &str = "^filter\\..*\\.(smudge|process|clean|required)$";
const FILTER_PREFIX: &str = "filter.";
const CONFIG_FILE_ENV: &str = "GIT_CONFIG";
const CONFIG_VALUE_SEPARATOR: char = '=';
const SMUDGE: &str = "smudge";
const PROCESS: &str = "process";
const CONFIG_ABSENT: i32 = 1;
const CONFIG_BYTES: usize = 256 * 1024;
const DIAGNOSTIC_BYTES: usize = 64 * 1024;
const INVALID_FILTER_CONFIG: &str = "Git returned an invalid filter configuration key";
const WORKTREE_REQUIRED: &str = "filtered checkout requires a working directory";
const GIT_DIRECTORY: &str = ".git";
const DISABLE_HOOKS: &str = "core.hooksPath=/dev/null";
const DISABLE_FSMONITOR: &str = "core.fsmonitor=false";

pub fn require_unfiltered_checkout(repo: &Repository) -> Result<&Repository, Error> {
    let drivers = configured_drivers(repo, GitEnvironmentPolicy::ScrubInherited)?;
    if let Some((driver, _)) = drivers.into_iter().next() {
        return Err(Error::CheckoutFilterUnavailable {
            driver,
            reason: CheckoutFilterRefusal::Libgit2Checkout,
        });
    }
    Ok(repo)
}

pub(crate) fn materialize(
    repo: &Repository,
    object: &Object<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let drivers = configured_drivers(repo, environment)?;
    let Some((driver, _)) = drivers.first_key_value() else {
        return Ok(false);
    };
    let mut command = filtered_command(repo, environment, &drivers, driver)?;
    command.args(["read-tree", "-m", "-u"]);
    match repo.head() {
        Ok(head) => {
            let tree = head.peel_to_tree().map_err(|error| git_err(OPERATION, error))?;
            command.arg(tree.id().to_string());
        }
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {}
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    let tree = object.peel_to_tree().map_err(|error| git_err(OPERATION, error))?;
    command.arg(tree.id().to_string());
    let output = capture_capped_output(&mut command, OPERATION, None, DIAGNOSTIC_BYTES)?;
    if !output.status.success() {
        return Err(Error::CheckoutFilterFailed {
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(true)
}

pub(crate) fn tracked_changes(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Option<bool>, Error> {
    let drivers = configured_drivers(repo, environment)?;
    let Some((driver, _)) = drivers.first_key_value() else {
        return Ok(None);
    };
    let mut command = filtered_command(repo, environment, &drivers, driver)?;
    command.args(["status", "--porcelain=v1", "-z", "--untracked-files=no"]);
    let output =
        capture_capped_output(&mut command, OPERATION, Some(CONFIG_BYTES), DIAGNOSTIC_BYTES)?;
    if !output.status.success() {
        return Err(Error::CheckoutFilterFailed {
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(Some(!output.stdout.is_empty()))
}

fn filtered_command(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    drivers: &BTreeMap<String, bool>,
    driver: &str,
) -> Result<Command, Error> {
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.to_owned() })?;
    let metadata_path = workdir.join(GIT_DIRECTORY);
    let metadata = fs::symlink_metadata(&metadata_path).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(metadata_path.clone()),
        detail: error.to_string(),
    })?;
    let canonical = |path: &std::path::Path| {
        path.canonicalize().map_err(|error| Error::Repo {
            operation: OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })
    };
    if repo.is_bare()
        || repo.is_worktree()
        || !metadata.is_dir()
        || canonical(&metadata_path)? != canonical(repo.path())?
        || canonical(repo.commondir())? != canonical(repo.path())?
    {
        return Err(Error::CheckoutFilterUnavailable {
            driver: driver.to_owned(),
            reason: CheckoutFilterRefusal::IsolatedWorktree,
        });
    }
    let mut command = command(repo, environment)?;
    command.args(["-c", DISABLE_HOOKS, "-c", DISABLE_FSMONITOR]);
    for (driver, output) in drivers {
        if *output {
            if driver.contains(CONFIG_VALUE_SEPARATOR) {
                return Err(Error::CheckoutFilterUnavailable {
                    driver: driver.clone(),
                    reason: CheckoutFilterRefusal::UnsupportedDriverName,
                });
            }
            command.arg("-c").arg(format!("filter.{driver}.required=true"));
        }
    }
    Ok(command)
}

fn configured_drivers(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<BTreeMap<String, bool>, Error> {
    let mut command = command(repo, environment)?;
    command.env_remove(CONFIG_FILE_ENV).args(CONFIG_ARGS).arg(FILTER_KEYS);
    let output =
        capture_capped_output(&mut command, OPERATION, Some(CONFIG_BYTES), DIAGNOSTIC_BYTES)?;
    if output.status.code() == Some(CONFIG_ABSENT)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(BTreeMap::new());
    }
    if !output.status.success() {
        return Err(Error::CheckoutFilterFailed {
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let keys = String::from_utf8(output.stdout)
        .map_err(|_| Error::Validation { reason: INVALID_FILTER_CONFIG.to_owned() })?;
    let keys = keys
        .strip_suffix('\0')
        .ok_or_else(|| Error::Validation { reason: INVALID_FILTER_CONFIG.to_owned() })?;
    let mut drivers = BTreeMap::new();
    for key in keys.split('\0') {
        let (driver, kind) =
            key.strip_prefix(FILTER_PREFIX)
                .and_then(|key| key.rsplit_once('.'))
                .ok_or_else(|| Error::Validation { reason: INVALID_FILTER_CONFIG.to_owned() })?;
        let output = drivers.entry(driver.to_owned()).or_insert(false);
        *output |= matches!(kind, SMUDGE | PROCESS);
    }
    Ok(drivers)
}

fn command(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<Command, Error> {
    let mut command = Command::new(GIT);
    select_repository_location(&mut command, repo, environment)?;
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.to_owned() })?;
    command.current_dir(workdir);
    Ok(command)
}

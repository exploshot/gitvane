use git2::{ErrorCode, Repository};
use shared_errors::Error;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;

use crate::capped_output::read_capped_output;

const REPOSITORY_LOCATION_VARIABLES: [&str; 11] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GRAFT_FILE",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_SHALLOW_FILE",
];
const GIT_DIR_ENV: &str = "GIT_DIR";
const GIT_WORK_TREE_ENV: &str = "GIT_WORK_TREE";
const GIT_PROGRAM: &str = "git";
const GIT_CONFIG: &str = "config";
const GIT_CONFIG_PATH: &str = "--path";
const GIT_CONFIG_GET: &str = "--get";
const HOOKS_PATH_CONFIG: &str = "core.hooksPath";
const MISSING_CONFIG_EXIT: i32 = 1;
const INVALID_CONFIG_VALUE: &str = "Git returned an invalid hooks path";
const GIT_EXECUTABLE_MISSING: &str = "git executable not found on PATH";
const INVALID_PULL_CONFIG_VALUE: &str = "Git returned an invalid pull configuration value";
const HOOKS_PATH_OPERATION: &str = "resolve_hooks_path";
const PULL_CONFIG_OPERATION: &str = "read_pull_config";
const FETCH_CONFIG_OPERATION: &str = "read_fetch_config";
const GIT_CONFIG_TYPE_BOOL: &str = "--type=bool";
const GIT_CONFIG_GET_ALL: &str = "--get-all";
const INVALID_FETCH_CONFIG_VALUE: &str = "Git returned an invalid fetch configuration value";
const MAX_HOOKS_CONFIG_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_HOOKS_CONFIG_ERROR_BYTES: usize = 16 * 1024;
const MAX_FETCH_CONFIG_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_FETCH_CONFIG_ERROR_BYTES: usize = 16 * 1024;
const MAX_PULL_CONFIG_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_PULL_CONFIG_ERROR_BYTES: usize = 16 * 1024;
const PROCESS_STDOUT_UNAVAILABLE: &str = "Git subprocess stdout pipe is unavailable";
const PROCESS_STDERR_UNAVAILABLE: &str = "Git subprocess stderr pipe is unavailable";
const PROCESS_STDERR_READER_FAILED: &str = "Git subprocess stderr reader failed";
const COMMIT_IDENTITY_VARIABLES: [&str; 7] = [
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
    "EMAIL",
];
const COMMAND_CONFIG_VARIABLES: [&str; 5] = [
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitEnvironmentPolicy {
    ScrubInherited,
    HonourCaller,
}

pub(crate) fn select_repository_location(
    command: &mut Command,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    let workdir = repository.workdir().ok_or_else(|| Error::Validation {
        reason: "Git subprocess requires a repository worktree".to_owned(),
    })?;
    let git_dir = crate::repository::subprocess_git_directory(repository)?;
    command.env(GIT_DIR_ENV, git_dir).env(GIT_WORK_TREE_ENV, workdir);
    crate::repository::apply_subprocess_repository_selection(command);
    Ok(())
}

pub(crate) fn select_repository_location_with_optional_worktree(
    command: &mut Command,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
    let git_dir = crate::repository::subprocess_git_directory(repository)?;
    command.env(GIT_DIR_ENV, git_dir);
    if let Some(workdir) = repository.workdir() {
        command.env(GIT_WORK_TREE_ENV, workdir);
    }
    crate::repository::apply_subprocess_repository_selection(command);
    Ok(())
}

pub(crate) fn select_repository_location_without_selection(
    command: &mut Command,
    environment: GitEnvironmentPolicy,
) {
    remove_repository_location(command);
    apply_environment_policy(command, environment);
}

pub(crate) fn configured_hooks_path(
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Option<PathBuf>, Error> {
    if environment == GitEnvironmentPolicy::ScrubInherited {
        let config = repository
            .config()
            .map_err(|error| crate::repository::git_err(HOOKS_PATH_OPERATION, error))?;
        return match config.get_path(HOOKS_PATH_CONFIG) {
            Ok(path) => Ok(Some(path)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(crate::repository::git_err(HOOKS_PATH_OPERATION, error)),
        };
    }
    let mut command = Command::new(GIT_PROGRAM);
    command.args([GIT_CONFIG, GIT_CONFIG_PATH, GIT_CONFIG_GET, HOOKS_PATH_CONFIG]);
    select_repository_location_with_optional_worktree(&mut command, repository, environment)?;
    let output = capture_capped_output(
        &mut command,
        HOOKS_PATH_OPERATION,
        Some(MAX_HOOKS_CONFIG_OUTPUT_BYTES),
        MAX_HOOKS_CONFIG_ERROR_BYTES,
    )?;
    if output.status.code() == Some(MISSING_CONFIG_EXIT)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(Error::Git {
            operation: HOOKS_PATH_OPERATION,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| Error::Validation { reason: INVALID_CONFIG_VALUE.to_owned() })?;
    let value = value
        .strip_suffix('\n')
        .ok_or_else(|| Error::Validation { reason: INVALID_CONFIG_VALUE.to_owned() })?;
    Ok(Some(PathBuf::from(value)))
}

pub(crate) fn configured_pull_value(
    repository: &Repository,
    key: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    if environment == GitEnvironmentPolicy::ScrubInherited {
        let config = repository
            .config()
            .map_err(|error| crate::repository::git_err(PULL_CONFIG_OPERATION, error))?;
        return match config.get_string(key) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(crate::repository::git_err(PULL_CONFIG_OPERATION, error)),
        };
    }
    let mut command = Command::new(GIT_PROGRAM);
    command.args([GIT_CONFIG, GIT_CONFIG_GET, key]);
    select_repository_location_with_optional_worktree(&mut command, repository, environment)?;
    let output = capture_capped_output(
        &mut command,
        PULL_CONFIG_OPERATION,
        Some(MAX_PULL_CONFIG_OUTPUT_BYTES),
        MAX_PULL_CONFIG_ERROR_BYTES,
    )?;
    if output.status.code() == Some(MISSING_CONFIG_EXIT)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(Error::Git {
            operation: PULL_CONFIG_OPERATION,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| Error::Validation { reason: INVALID_PULL_CONFIG_VALUE.to_owned() })?;
    let value = value
        .strip_suffix('\n')
        .ok_or_else(|| Error::Validation { reason: INVALID_PULL_CONFIG_VALUE.to_owned() })?;
    Ok(Some(value.to_owned()))
}

pub(crate) fn configured_bool_value(
    repository: &Repository,
    key: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<bool>, Error> {
    if environment == GitEnvironmentPolicy::ScrubInherited {
        let config = repository
            .config()
            .map_err(|error| crate::repository::git_err(PULL_CONFIG_OPERATION, error))?;
        return match config.get_bool(key) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(crate::repository::git_err(PULL_CONFIG_OPERATION, error)),
        };
    }
    let mut command = Command::new(GIT_PROGRAM);
    command.args([GIT_CONFIG, GIT_CONFIG_TYPE_BOOL, GIT_CONFIG_GET, key]);
    select_repository_location_with_optional_worktree(&mut command, repository, environment)?;
    let output = capture_capped_output(
        &mut command,
        PULL_CONFIG_OPERATION,
        Some(MAX_PULL_CONFIG_OUTPUT_BYTES),
        MAX_PULL_CONFIG_ERROR_BYTES,
    )?;
    if output.status.code() == Some(MISSING_CONFIG_EXIT)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(Error::Git {
            operation: PULL_CONFIG_OPERATION,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    match output.stdout.as_slice() {
        b"true\n" => Ok(Some(true)),
        b"false\n" => Ok(Some(false)),
        _ => Err(Error::Validation { reason: INVALID_PULL_CONFIG_VALUE.to_owned() }),
    }
}

pub(crate) fn caller_fetch_values(
    repository: &Repository,
    key: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    command.args([GIT_CONFIG, GIT_CONFIG_GET_ALL, key]);
    select_repository_location_with_optional_worktree(&mut command, repository, environment)?;
    let output = capture_capped_output(
        &mut command,
        FETCH_CONFIG_OPERATION,
        Some(MAX_FETCH_CONFIG_OUTPUT_BYTES),
        MAX_FETCH_CONFIG_ERROR_BYTES,
    )?;
    if output.status.code() == Some(MISSING_CONFIG_EXIT)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(Vec::new());
    }
    if !output.status.success() {
        return Err(Error::Git {
            operation: FETCH_CONFIG_OPERATION,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| Error::Validation { reason: INVALID_FETCH_CONFIG_VALUE.to_owned() })?;
    let value = value
        .strip_suffix('\n')
        .ok_or_else(|| Error::Validation { reason: INVALID_FETCH_CONFIG_VALUE.to_owned() })?;
    Ok(value.split('\n').map(str::to_owned).collect())
}

pub(crate) fn spawn_error(operation: &'static str, error: &std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            Error::Git { operation, detail: GIT_EXECUTABLE_MISSING.to_owned() }
        }
        _ => Error::Git { operation, detail: error.to_string() },
    }
}

pub(crate) fn capture_capped_output(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
) -> Result<Output, Error> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(if stdout_limit.is_some() { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| spawn_error(operation, &error))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| Error::Git { operation, detail: PROCESS_STDERR_UNAVAILABLE.to_owned() })?;
    let stderr_reader = thread::spawn(move || read_capped_output(stderr, stderr_limit));
    let stdout_result = match (child.stdout.take(), stdout_limit) {
        (Some(stdout), Some(limit)) => read_capped_output(stdout, limit),
        (None, Some(_)) => {
            return Err(Error::Git { operation, detail: PROCESS_STDOUT_UNAVAILABLE.to_owned() });
        }
        (_, None) => Ok((Vec::new(), false)),
    };
    let status_result = child.wait();
    let stderr_result = stderr_reader
        .join()
        .map_err(|_| Error::Git { operation, detail: PROCESS_STDERR_READER_FAILED.to_owned() })?;
    let (stdout, stdout_exceeded) =
        stdout_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    let (stderr, stderr_exceeded) =
        stderr_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    let status =
        status_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    if let (true, Some(limit)) = (stdout_exceeded, stdout_limit) {
        return Err(Error::OutputLimitExceeded { operation, limit });
    }
    if stderr_exceeded {
        return Err(Error::OutputLimitExceeded { operation, limit: stderr_limit });
    }
    Ok(Output { status, stdout, stderr })
}

fn remove_repository_location(command: &mut Command) {
    remove_variables(command, &REPOSITORY_LOCATION_VARIABLES);
}

fn apply_environment_policy(command: &mut Command, environment: GitEnvironmentPolicy) {
    match environment {
        GitEnvironmentPolicy::ScrubInherited => {
            remove_variables(command, &COMMAND_CONFIG_VARIABLES);
            remove_variables(command, &COMMIT_IDENTITY_VARIABLES);
        }
        GitEnvironmentPolicy::HonourCaller => {}
    }
}

fn remove_variables(command: &mut Command, names: &[&str]) {
    for name in names {
        command.env_remove(name);
    }
}

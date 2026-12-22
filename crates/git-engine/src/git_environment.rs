use git2::{ErrorCode, Repository};
use shared_errors::Error;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::Duration;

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
const HOOKS_PATH_CONFIG: &str = "core.hooksPath";
const GIT_EXECUTABLE_MISSING: &str = "git executable not found on PATH";
const HOOKS_PATH_OPERATION: &str = "resolve_hooks_path";
const PULL_CONFIG_OPERATION: &str = "read_pull_config";
const FETCH_CONFIG_OPERATION: &str = "read_fetch_config";
const MAX_HOOKS_CONFIG_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_FETCH_CONFIG_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_PULL_CONFIG_OUTPUT_BYTES: usize = 64 * 1024;
const PROCESS_STDOUT_UNAVAILABLE: &str = "Git subprocess stdout pipe is unavailable";
const PROCESS_STDERR_UNAVAILABLE: &str = "Git subprocess stderr pipe is unavailable";
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(10);
const PROCESS_STDOUT_READER_FAILED: &str = "Git subprocess stdout reader failed";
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
    let config = crate::caller_config::load(repository, environment)?;
    let value = optional_config(config.get_path(HOOKS_PATH_CONFIG), HOOKS_PATH_OPERATION)?;
    if environment == GitEnvironmentPolicy::HonourCaller
        && let Some(path) = &value
    {
        config_limit(
            path.as_os_str().as_encoded_bytes().len(),
            MAX_HOOKS_CONFIG_OUTPUT_BYTES,
            HOOKS_PATH_OPERATION,
        )?;
    }
    Ok(value)
}

pub(crate) fn configured_pull_value(
    repository: &Repository,
    key: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let config = crate::caller_config::load(repository, environment)?;
    let value = optional_config(config.get_string(key), PULL_CONFIG_OPERATION)?;
    if environment == GitEnvironmentPolicy::HonourCaller
        && let Some(value) = &value
    {
        config_limit(value.len(), MAX_PULL_CONFIG_OUTPUT_BYTES, PULL_CONFIG_OPERATION)?;
    }
    Ok(value)
}

pub(crate) fn configured_bool_value(
    repository: &Repository,
    key: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<bool>, Error> {
    let config = crate::caller_config::load(repository, environment)?;
    optional_config(config.get_bool(key), PULL_CONFIG_OPERATION)
}

pub(crate) fn caller_fetch_values(
    repository: &Repository,
    key: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let config = crate::caller_config::load(repository, environment)?;
    let Some(mut entries) = optional_config(config.multivar(key, None), FETCH_CONFIG_OPERATION)?
    else {
        return Ok(Vec::new());
    };
    let mut values = Vec::new();
    let mut bytes = 0;
    while let Some(entry) = entries.next() {
        let entry =
            entry.map_err(|error| crate::repository::git_err(FETCH_CONFIG_OPERATION, error))?;
        let value = if entry.has_value() {
            entry
                .value()
                .map_err(|error| crate::repository::git_err(FETCH_CONFIG_OPERATION, error))?
        } else {
            ""
        };
        bytes += value.len() + 1;
        if bytes > MAX_FETCH_CONFIG_OUTPUT_BYTES {
            return Err(Error::OutputLimitExceeded {
                operation: FETCH_CONFIG_OPERATION,
                limit: MAX_FETCH_CONFIG_OUTPUT_BYTES,
            });
        }
        values.push(value.to_owned());
    }
    Ok(values)
}

fn optional_config<T>(
    value: Result<T, git2::Error>,
    operation: &'static str,
) -> Result<Option<T>, Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(crate::repository::git_err(operation, error)),
    }
}

fn config_limit(bytes: usize, limit: usize, operation: &'static str) -> Result<(), Error> {
    if bytes >= limit {
        return Err(Error::OutputLimitExceeded { operation, limit });
    }
    Ok(())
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
    capture_output(command, operation, stdout_limit, stderr_limit, None)
}

pub(crate) fn capture_capped_output_cancellable(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Output, Error> {
    capture_output(command, operation, stdout_limit, stderr_limit, Some(checkpoint))
}

fn capture_output(
    command: &mut Command,
    operation: &'static str,
    stdout_limit: Option<usize>,
    stderr_limit: usize,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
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
    let stdout_reader = match (child.stdout.take(), stdout_limit) {
        (Some(stdout), Some(limit)) => {
            Some(thread::spawn(move || read_capped_output(stdout, limit)))
        }
        (None, Some(_)) => {
            return Err(Error::Git { operation, detail: PROCESS_STDOUT_UNAVAILABLE.to_owned() });
        }
        (_, None) => None,
    };
    let status = match checkpoint {
        Some(checkpoint) => wait_until_cancelled(&mut child, operation, checkpoint),
        None => child.wait().map_err(|error| Error::Git { operation, detail: error.to_string() }),
    }?;
    let stdout_result = match stdout_reader {
        Some(reader) => reader.join().map_err(|_| Error::Git {
            operation,
            detail: PROCESS_STDOUT_READER_FAILED.to_owned(),
        })?,
        None => Ok((Vec::new(), false)),
    };
    let stderr_result = stderr_reader
        .join()
        .map_err(|_| Error::Git { operation, detail: PROCESS_STDERR_READER_FAILED.to_owned() })?;
    let (stdout, stdout_exceeded) =
        stdout_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    let (stderr, stderr_exceeded) =
        stderr_result.map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    if let (true, Some(limit)) = (stdout_exceeded, stdout_limit) {
        return Err(Error::OutputLimitExceeded { operation, limit });
    }
    if stderr_exceeded {
        return Err(Error::OutputLimitExceeded { operation, limit: stderr_limit });
    }
    Ok(Output { status, stdout, stderr })
}

fn wait_until_cancelled(
    child: &mut Child,
    operation: &'static str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<ExitStatus, Error> {
    let git_error = |error: std::io::Error| Error::Git { operation, detail: error.to_string() };
    loop {
        if let Some(status) = child.try_wait().map_err(git_error)? {
            return Ok(status);
        }
        if let Err(cancelled) = checkpoint() {
            let killed = child.kill();
            let reaped = child.wait();
            killed.map_err(git_error)?;
            reaped.map_err(git_error)?;
            return Err(cancelled);
        }
        thread::sleep(CHILD_POLL_INTERVAL);
    }
}

fn remove_repository_location(command: &mut Command) {
    remove_variables(command, &REPOSITORY_LOCATION_VARIABLES);
}

pub(crate) fn inherited_config_variables(
    environment: GitEnvironmentPolicy,
) -> impl Iterator<Item = &'static str> {
    let scrubbed = environment == GitEnvironmentPolicy::ScrubInherited;
    COMMAND_CONFIG_VARIABLES.into_iter().chain(COMMIT_IDENTITY_VARIABLES).filter(move |_| scrubbed)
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
